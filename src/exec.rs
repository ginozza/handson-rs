//! Command execution for handson-rs: `cmd /C` with hidden window, timeout + tree kill,
//! and bounded stdout/stderr capture.

use std::io::Read;
use std::os::windows::process::CommandExt;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const CREATE_NEW_CONSOLE: u32 = 0x0000_0010;
const MAX_CAPTURE_BYTES: usize = 64 * 1024;
pub const DEFAULT_TIMEOUT_MS: u64 = 30_000;
const MAX_TIMEOUT_MS: u64 = 300_000;
const DRAIN_GRACE: Duration = Duration::from_secs(2);

#[derive(Debug, Clone)]
pub struct CommandResult {
    pub exit_code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
    pub timed_out: bool,
    pub truncated: bool,
    pub duration_ms: u64,
}

struct Capture {
    buf: Arc<Mutex<Vec<u8>>>,
    truncated: Arc<AtomicBool>,
    done: mpsc::Receiver<()>,
}

fn spawn_reader<R: Read + Send + 'static>(mut stream: R) -> Capture {
    let buf = Arc::new(Mutex::new(Vec::new()));
    let truncated = Arc::new(AtomicBool::new(false));
    let (tx, rx) = mpsc::channel();
    let buf_t = Arc::clone(&buf);
    let trunc_t = Arc::clone(&truncated);
    std::thread::spawn(move || {
        let mut chunk = [0u8; 8192];
        loop {
            match stream.read(&mut chunk) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    let mut guard = buf_t.lock().unwrap();
                    if guard.len() < MAX_CAPTURE_BYTES {
                        let take = (MAX_CAPTURE_BYTES - guard.len()).min(n);
                        guard.extend_from_slice(&chunk[..take]);
                        if take < n {
                            trunc_t.store(true, Ordering::Relaxed);
                        }
                    } else {
                        trunc_t.store(true, Ordering::Relaxed);
                    }
                }
            }
        }
        let _ = tx.send(());
    });
    Capture { buf, truncated, done: rx }
}

impl Capture {
    fn finish(self) -> (String, bool) {
        // Wait briefly for the reader to drain; whatever was captured by the cap is kept regardless.
        let _ = self.done.recv_timeout(DRAIN_GRACE);
        let truncated = self.truncated.load(Ordering::Relaxed);
        let mut text = String::from_utf8_lossy(&self.buf.lock().unwrap()).into_owned();
        if truncated {
            text.push_str("\n…[truncado]");
        }
        (text, truncated)
    }
}

fn kill_tree(pid: u32) {
    let _ = Command::new("taskkill")
        .args(["/PID", &pid.to_string(), "/T", "/F"])
        .creation_flags(CREATE_NO_WINDOW)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

/// cmd.exe strips the first and last quote when the command starts with a quote;
/// wrap once more so `"C:\path with space\app.exe" args` survives `/C` parsing.
fn quote_for_cmd(command: &str) -> String {
    let trimmed = command.trim();
    if trimmed.starts_with('"') {
        format!("\"{trimmed}\"")
    } else {
        trimmed.to_string()
    }
}

/// Run `command` via `cmd /C` with a hidden window and capture bounded output.
pub fn run_command(
    command: &str,
    cwd: Option<&str>,
    timeout_ms: Option<u64>,
) -> Result<CommandResult, String> {
    let command = command.trim();
    if command.is_empty() {
        return Err("missing command".to_string());
    }
    let timeout = Duration::from_millis(
        timeout_ms
            .unwrap_or(DEFAULT_TIMEOUT_MS)
            .clamp(100, MAX_TIMEOUT_MS),
    );
    let t0 = Instant::now();

    let mut cmd = Command::new("cmd");
    cmd.arg("/C")
        .raw_arg(quote_for_cmd(command))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .creation_flags(CREATE_NO_WINDOW);
    if let Some(dir) = cwd {
        if !dir.trim().is_empty() {
            cmd.current_dir(dir);
        }
    }
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("Failed to spawn command: {e}"))?;
    let pid = child.id();
    let stdout_cap = child.stdout.take().map(spawn_reader);
    let stderr_cap = child.stderr.take().map(spawn_reader);

    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(child.wait());
    });

    let mut timed_out = false;
    let exit_code = match rx.recv_timeout(timeout) {
        Ok(Ok(status)) => status.code(),
        Ok(Err(_)) => None,
        Err(_) => {
            timed_out = true;
            kill_tree(pid);
            match rx.recv_timeout(Duration::from_secs(3)) {
                Ok(Ok(status)) => status.code(),
                _ => None,
            }
        }
    };

    let (stdout, trunc_out) = stdout_cap.map(|c| c.finish()).unwrap_or_default();
    let (stderr, trunc_err) = stderr_cap.map(|c| c.finish()).unwrap_or_default();
    Ok(CommandResult {
        exit_code,
        stdout,
        stderr,
        timed_out,
        truncated: trunc_out || trunc_err,
        duration_ms: t0.elapsed().as_millis() as u64,
    })
}

/// Open a visible console window running the command (detached; returns the starter pid).
pub fn spawn_interactive(command: &str, cwd: Option<&str>) -> Result<u32, String> {
    let command = command.trim();
    if command.is_empty() {
        return Err("missing command".to_string());
    }
    let mut cmd = Command::new("cmd");
    let raw = match cwd.filter(|d| !d.trim().is_empty()) {
        Some(dir) => format!("start \"\" /D \"{dir}\" cmd /K {command}"),
        None => format!("start \"\" cmd /K {command}"),
    };
    let child = cmd
        .arg("/C")
        .raw_arg(raw)
        .creation_flags(CREATE_NEW_CONSOLE)
        .spawn()
        .map_err(|e| format!("Failed to start interactive command: {e}"))?;
    Ok(child.id())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn captures_stdout_and_exit_code() {
        let r = run_command("echo hola", None, Some(5000)).unwrap();
        assert_eq!(r.exit_code, Some(0));
        assert!(r.stdout.contains("hola"), "stdout was {:?}", r.stdout);
        assert!(!r.timed_out);
        assert!(!r.truncated);
    }

    #[test]
    fn reports_nonzero_exit_and_stderr() {
        let r = run_command("echo boom 1>&2 & exit /b 3", None, Some(5000)).unwrap();
        assert_eq!(r.exit_code, Some(3));
        assert!(r.stderr.contains("boom"), "stderr was {:?}", r.stderr);
    }

    #[test]
    fn preserves_quoted_arguments() {
        let r = run_command(r#"echo "hola mundo""#, None, Some(5000)).unwrap();
        assert_eq!(r.exit_code, Some(0));
        assert!(r.stdout.contains("hola mundo"), "stdout was {:?}", r.stdout);
        assert!(!r.stdout.contains('\\'), "stdout was {:?}", r.stdout);
    }

    #[test]
    fn times_out_and_kills_the_tree() {
        let r = run_command("ping -n 10 127.0.0.1 > nul", None, Some(400)).unwrap();
        assert!(r.timed_out);
        assert!(r.duration_ms < 5000, "took {} ms", r.duration_ms);
    }

    #[test]
    fn truncates_output_over_64kb() {
        let r = run_command(
            "for /L %i in (1,1,4000) do @echo 12345678901234567890",
            None,
            Some(15000),
        )
        .unwrap();
        assert!(r.truncated, "stdout len {}", r.stdout.len());
        assert!(r.stdout.len() <= MAX_CAPTURE_BYTES + 64);
    }
}
