use std::io::{self, BufRead, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::input::{cursor_position, hotkey, mouse_click, mouse_move, mouse_scroll, type_unicode};
use crate::recorder::{now_ms, TrajectoryEvent, TrajectoryLogger};
use crate::safety::SafetyGuard;
use crate::screen::{capture_rgba, encode_png, virtual_screen_rect};
use crate::uia::inspect_foreground_uia;
use crate::windows_mgr::{focus_window_by_title, list_windows};
use crate::Rect;

#[derive(Deserialize)]
struct RpcRequest {
    #[serde(default)]
    id: Value,
    method: String,
    #[serde(default)]
    params: Value,
}

#[derive(Serialize)]
struct RpcResponse {
    jsonrpc: &'static str,
    id: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    result: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<Value>,
}

fn tool_list() -> Value {
    json!({
        "tools": [
            {"name": "screen_size", "description": "Return virtual screen origin and dimensions."},
            {"name": "screenshot", "description": "Capture screen/region to PNG via Win32 BitBlt."},
            {"name": "uia_tree", "description": "Inspect focused window UI Automation controls (<10 ms)."},
            {"name": "mouse_move", "description": "Move cursor immediately with hardware override check."},
            {"name": "mouse_click", "description": "Click mouse button at optional (x, y)."},
            {"name": "mouse_scroll", "description": "Scroll mouse wheel by signed notches."},
            {"name": "type_text", "description": "Inject Unicode text via SendInput."},
            {"name": "hotkey", "description": "Press key combination (e.g. [\"ctrl\", \"c\"])."},
            {"name": "windows_list", "description": "List visible desktop windows."},
            {"name": "window_focus", "description": "Focus visible window matching title substring."},
            {"name": "launch_app", "description": "Launch an application or URL by name/path without waiting."},
            {"name": "run_command", "description": "Run a shell command via cmd /C and capture exit code, stdout and stderr (64 KB cap, default 30 s timeout). interactive=true opens a visible console instead."},
            {"name": "control_status", "description": "Return cursor position and safety override status."},
            {"name": "control_reset", "description": "Reset safety override after user confirmation."}
        ]
    })
}

fn find_in_dir_recursive(dir: &Path, needle_low: &str, depth: usize) -> Option<PathBuf> {
    if depth == 0 || !dir.is_dir() {
        return None;
    }
    let mut partial: Option<PathBuf> = None;
    let entries = std::fs::read_dir(dir).ok()?;
    for entry in entries.flatten() {
        let p = entry.path();
        if p.is_dir() {
            if let Some(hit) = find_in_dir_recursive(&p, needle_low, depth - 1) {
                return Some(hit);
            }
            continue;
        }
        let ext = p.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
        if !matches!(ext.as_str(), "lnk" | "url" | "exe" | "bat" | "cmd") {
            continue;
        }
        let stem = p.file_stem().and_then(|s| s.to_str()).unwrap_or("").to_ascii_lowercase();
        if stem == needle_low {
            return Some(p);
        }
        if partial.is_none() && stem.contains(needle_low) {
            partial = Some(p);
        }
    }
    partial
}

fn find_on_path(target: &str) -> Option<PathBuf> {
    let path_var = std::env::var_os("PATH")?;
    let candidates = if target.contains('.') {
        vec![target.to_string()]
    } else {
        vec![format!("{target}.exe"), format!("{target}.cmd"), format!("{target}.bat")]
    };
    for dir in std::env::split_paths(&path_var) {
        for cand in &candidates {
            let full = dir.join(cand);
            if full.is_file() {
                return Some(full);
            }
        }
    }
    None
}

fn find_in_app_paths(needle_low: &str) -> Option<String> {
    use windows::core::PCWSTR;
    use windows::Win32::System::Registry::{
        RegCloseKey, RegEnumKeyExW, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_CURRENT_USER,
        HKEY_LOCAL_MACHINE, KEY_READ, REG_EXPAND_SZ, REG_SZ, REG_VALUE_TYPE,
    };

    let subkey: Vec<u16> = "Software\\Microsoft\\Windows\\CurrentVersion\\App Paths\0"
        .encode_utf16()
        .collect();
    let needle_exe = if needle_low.ends_with(".exe") {
        needle_low.to_string()
    } else {
        format!("{needle_low}.exe")
    };

    for root in [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE] {
        let mut hkey = HKEY::default();
        if unsafe { RegOpenKeyExW(root, PCWSTR(subkey.as_ptr()), 0, KEY_READ, &mut hkey) }.is_err() {
            continue;
        }
        let mut idx = 0u32;
        let mut partial: Option<String> = None;
        loop {
            let mut name_buf = [0u16; 260];
            let mut name_len = name_buf.len() as u32;
            let st = unsafe {
                RegEnumKeyExW(
                    hkey,
                    idx,
                    windows::core::PWSTR(name_buf.as_mut_ptr()),
                    &mut name_len,
                    None,
                    windows::core::PWSTR::null(),
                    None,
                    None,
                )
            };
            if st.is_err() {
                break;
            }
            idx += 1;
            let key_name = String::from_utf16_lossy(&name_buf[..name_len as usize]);
            let key_low = key_name.to_ascii_lowercase();
            let is_exact = key_low == needle_exe || key_low == needle_low;
            let is_partial = key_low.contains(needle_low);
            if !is_exact && (!is_partial || partial.is_some()) {
                continue;
            }

            let mut sub_w: Vec<u16> = key_name.encode_utf16().chain(std::iter::once(0)).collect();
            let mut app_key = HKEY::default();
            if unsafe { RegOpenKeyExW(hkey, PCWSTR(sub_w.as_ptr()), 0, KEY_READ, &mut app_key) }.is_ok() {
                let mut val_type = REG_VALUE_TYPE(0);
                let mut val_buf = vec![0u8; 1024];
                let mut val_len = val_buf.len() as u32;
                if unsafe {
                    RegQueryValueExW(
                        app_key,
                        PCWSTR::null(),
                        None,
                        Some(&mut val_type),
                        Some(val_buf.as_mut_ptr()),
                        Some(&mut val_len),
                    )
                }
                .is_ok()
                    && (val_type == REG_SZ || val_type == REG_EXPAND_SZ)
                    && val_len >= 2
                {
                    let u16_slice = unsafe {
                        std::slice::from_raw_parts(val_buf.as_ptr() as *const u16, (val_len as usize) / 2)
                    };
                    let raw_path = String::from_utf16_lossy(u16_slice)
                        .trim_end_matches('\0')
                        .trim_matches('"')
                        .to_string();
                    if Path::new(&raw_path).is_file() {
                        unsafe {
                            let _ = RegCloseKey(app_key);
                        }
                        if is_exact {
                            unsafe {
                                let _ = RegCloseKey(hkey);
                            }
                            return Some(raw_path);
                        }
                        partial = Some(raw_path);
                    }
                }
                unsafe {
                    let _ = RegCloseKey(app_key);
                }
            }
            let _ = &mut sub_w;
        }
        unsafe {
            let _ = RegCloseKey(hkey);
        }
        if let Some(hit) = partial {
            return Some(hit);
        }
    }
    None
}

fn find_uwp_app(needle_low: &str) -> Option<String> {
    let escaped = needle_low.replace('\'', "''");
    let script = format!(
        "$q = '{escaped}'; $apps = Get-StartApps; \
         $m = $apps | Where-Object {{ $_.Name.ToLowerInvariant() -eq $q }} | Select-Object -First 1; \
         if (-not $m) {{ $m = $apps | Where-Object {{ $_.Name.ToLowerInvariant().Contains($q) }} | Select-Object -First 1 }}; \
         if ($m) {{ Write-Output ('shell:AppsFolder\\' + $m.AppID) }}"
    );
    let out = std::process::Command::new("powershell")
        .args(["-NoProfile", "-WindowStyle", "Hidden", "-Command", &script])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let val = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if val.starts_with("shell:AppsFolder\\") {
        Some(val)
    } else {
        None
    }
}

pub fn resolve_launch_target(target: &str) -> Result<String, String> {
    let trimmed = target.trim();
    if trimmed.is_empty() {
        return Err("target cannot be empty".to_string());
    }
    let low = trimmed.to_ascii_lowercase();
    if low.starts_with("http://")
        || low.starts_with("https://")
        || low.starts_with("ms-")
        || low.starts_with("shell:")
    {
        return Ok(trimmed.to_string());
    }
    let direct = Path::new(trimmed);
    if direct.is_file() {
        return Ok(trimmed.to_string());
    }
    if let Some(on_path) = find_on_path(trimmed) {
        return Ok(on_path.to_string_lossy().into_owned());
    }
    if let Some(reg_hit) = find_in_app_paths(&low) {
        return Ok(reg_hit);
    }
    for env_key in ["APPDATA", "ProgramData"] {
        if let Some(base) = std::env::var_os(env_key) {
            let start_menu = PathBuf::from(base).join(r"Microsoft\Windows\Start Menu\Programs");
            if let Some(found) = find_in_dir_recursive(&start_menu, &low, 4) {
                return Ok(found.to_string_lossy().into_owned());
            }
        }
    }
    for env_key in ["USERPROFILE", "PUBLIC"] {
        if let Some(base) = std::env::var_os(env_key) {
            let desktop = PathBuf::from(base).join("Desktop");
            if let Some(found) = find_in_dir_recursive(&desktop, &low, 2) {
                return Ok(found.to_string_lossy().into_owned());
            }
        }
    }
    for env_key in ["LOCALAPPDATA", "ProgramFiles", "ProgramFiles(x86)"] {
        if let Some(base) = std::env::var_os(env_key) {
            let root = if env_key == "LOCALAPPDATA" {
                PathBuf::from(base).join("Programs")
            } else {
                PathBuf::from(base)
            };
            if let Some(found) = find_in_dir_recursive(&root, &low, 2) {
                return Ok(found.to_string_lossy().into_owned());
            }
        }
    }
    if let Some(uwp) = find_uwp_app(&low) {
        return Ok(uwp);
    }
    Err(format!(
        "Application '{trimmed}' not found in PATH, App Paths, Start Menu, Desktop, Program Files, or AppsFolder"
    ))
}

fn call_tool(name: &str, args: &Value, guard: &SafetyGuard) -> Result<Value, String> {
    match name {
        "screen_size" => {
            let r = virtual_screen_rect();
            Ok(json!({"x": r.x, "y": r.y, "width": r.width, "height": r.height}))
        }
        "screenshot" => {
            let region = args.get("region").and_then(|v| serde_json::from_value::<Rect>(v.clone()).ok());
            let frame = capture_rgba(region)?;
            let path = args.get("path").and_then(|v| v.as_str());
            if let Some(p) = path {
                let png = encode_png(&frame)?;
                std::fs::write(p, &png).map_err(|e| format!("Failed to write {p}: {e}"))?;
                Ok(json!({"path": p, "width": frame.width, "height": frame.height, "bytes": png.len()}))
            } else {
                Ok(json!({"width": frame.width, "height": frame.height, "raw_bytes": frame.rgba.len()}))
            }
        }
        "uia_tree" => {
            let limit = args.get("max_nodes").and_then(|v| v.as_u64()).unwrap_or(120) as usize;
            let nodes = inspect_foreground_uia(limit)?;
            Ok(json!({"count": nodes.len(), "nodes": nodes}))
        }
        "mouse_move" => {
            let x = args.get("x").and_then(|v| v.as_i64()).ok_or("missing x")? as i32;
            let y = args.get("y").and_then(|v| v.as_i64()).ok_or("missing y")? as i32;
            let (nx, ny) = mouse_move(x, y, guard)?;
            Ok(json!({"x": nx, "y": ny}))
        }
        "mouse_click" => {
            let btn = args.get("button").and_then(|v| v.as_str()).unwrap_or("left");
            let clicks = args.get("clicks").and_then(|v| v.as_u64()).unwrap_or(1) as u32;
            let pos = match (args.get("x").and_then(|v| v.as_i64()), args.get("y").and_then(|v| v.as_i64())) {
                (Some(x), Some(y)) => Some((x as i32, y as i32)),
                _ => None,
            };
            let (ax, ay) = mouse_click(btn, clicks, pos, guard)?;
            Ok(json!({"clicked": btn, "clicks": clicks, "at": [ax, ay]}))
        }
        "mouse_scroll" => {
            let delta = args.get("delta").and_then(|v| v.as_i64()).ok_or("missing delta")? as i32;
            mouse_scroll(delta, guard)?;
            Ok(json!({"scrolled": delta}))
        }
        "type_text" => {
            let text = args.get("text").and_then(|v| v.as_str()).ok_or("missing text")?;
            let count = type_unicode(text, guard)?;
            Ok(json!({"typed_chars": count}))
        }
        "hotkey" => {
            let keys: Vec<String> = serde_json::from_value(
                args.get("keys").cloned().unwrap_or(Value::Array(vec![])),
            )
            .map_err(|e| format!("invalid keys array: {e}"))?;
            hotkey(&keys, guard)?;
            Ok(json!({"keys": keys}))
        }
        "windows_list" => {
            let wins = list_windows();
            Ok(json!({"count": wins.len(), "windows": wins}))
        }
        "window_focus" => {
            let title = args.get("title").and_then(|v| v.as_str()).ok_or("missing title")?;
            let w = focus_window_by_title(title)?;
            Ok(json!({"focused": w}))
        }
        "launch_app" => {
            let raw = args
                .get("target")
                .or_else(|| args.get("app"))
                .or_else(|| args.get("command"))
                .and_then(|v| v.as_str())
                .ok_or("missing target")?;
            let resolved = resolve_launch_target(raw)?;
            let child = if resolved.starts_with("shell:AppsFolder\\") {
                std::process::Command::new("explorer.exe")
                    .arg(&resolved)
                    .spawn()
                    .map_err(|e| format!("Failed to launch '{resolved}': {e}"))?
            } else {
                std::process::Command::new("cmd")
                    .args(["/C", "start", "", &resolved])
                    .spawn()
                    .map_err(|e| format!("Failed to launch '{resolved}': {e}"))?
            };
            Ok(json!({"launched": raw, "resolved": resolved, "pid": child.id()}))
        }
        "run_command" => {
            use crate::exec::{run_command, spawn_interactive};
            let command = args
                .get("command")
                .or_else(|| args.get("cmd"))
                .and_then(|v| v.as_str())
                .ok_or("missing command")?;
            if command.trim().is_empty() {
                return Err("missing command".to_string());
            }
            let cwd = args.get("cwd").and_then(|v| v.as_str());
            if args.get("interactive").and_then(|v| v.as_bool()).unwrap_or(false) {
                let pid = spawn_interactive(command, cwd)?;
                Ok(json!({"started": true, "interactive": true, "pid": pid, "command": command}))
            } else {
                let timeout_ms = args.get("timeout_ms").and_then(|v| v.as_u64());
                let r = run_command(command, cwd, timeout_ms)?;
                Ok(json!({
                    "exit_code": r.exit_code,
                    "stdout": r.stdout,
                    "stderr": r.stderr,
                    "timed_out": r.timed_out,
                    "truncated": r.truncated,
                    "duration_ms": r.duration_ms,
                }))
            }
        }
        "control_status" => {
            let pos = cursor_position().ok();
            Ok(json!({"tripped": guard.is_tripped(), "cursor": pos}))
        }
        "control_reset" => {
            guard.reset();
            Ok(json!({"tripped": false}))
        }
        other => Err(format!("Unknown tool: {other}")),
    }
}

/// Serve JSON-RPC MCP over stdio, optionally recording every tool call to a JSONL trajectory log.
pub fn run_stdio_server(guard: &SafetyGuard, logger: Option<&TrajectoryLogger>) -> Result<(), String> {
    let stdin = io::stdin();
    let mut stdout = io::stdout();
    for line in stdin.lock().lines() {
        let line = line.map_err(|e| format!("stdin read error: {e}"))?;
        if line.trim().is_empty() {
            continue;
        }
        let req: RpcRequest = match serde_json::from_str(&line) {
            Ok(r) => r,
            Err(e) => {
                let err = RpcResponse {
                    jsonrpc: "2.0",
                    id: Value::Null,
                    result: None,
                    error: Some(json!({"code": -32700, "message": format!("Parse error: {e}")})),
                };
                writeln!(stdout, "{}", serde_json::to_string(&err).unwrap()).ok();
                stdout.flush().ok();
                continue;
            }
        };

        let resp = match req.method.as_str() {
            "initialize" => RpcResponse {
                jsonrpc: "2.0",
                id: req.id,
                result: Some(json!({
                    "protocolVersion": "2024-11-05",
                    "capabilities": {"tools": {}},
                    "serverInfo": {"name": "handson-rs", "version": env!("CARGO_PKG_VERSION")}
                })),
                error: None,
            },
            "tools/list" => RpcResponse {
                jsonrpc: "2.0",
                id: req.id,
                result: Some(tool_list()),
                error: None,
            },
            "tools/call" => {
                let name = req.params.get("name").and_then(|v| v.as_str()).unwrap_or("");
                let args = req.params.get("arguments").cloned().unwrap_or_else(|| json!({}));
                let outcome = call_tool(name, &args, guard);
                if let Some(log) = logger {
                    let summary = match &outcome {
                        Ok(v) => v.to_string(),
                        Err(e) => e.clone(),
                    };
                    let _ = log.log(&TrajectoryEvent {
                        ts_ms: now_ms(),
                        tool: name.to_string(),
                        args: args.clone(),
                        ok: outcome.is_ok(),
                        result_summary: summary.chars().take(240).collect(),
                        safety_tripped: guard.is_tripped(),
                    });
                }
                match outcome {
                    Ok(val) => RpcResponse {
                        jsonrpc: "2.0",
                        id: req.id,
                        result: Some(json!({
                            "content": [{"type": "text", "text": val.to_string()}]
                        })),
                        error: None,
                    },
                    Err(msg) => RpcResponse {
                        jsonrpc: "2.0",
                        id: req.id,
                        result: Some(json!({
                            "isError": true,
                            "content": [{"type": "text", "text": msg}]
                        })),
                        error: None,
                    },
                }
            }
            other => RpcResponse {
                jsonrpc: "2.0",
                id: req.id,
                result: None,
                error: Some(json!({"code": -32601, "message": format!("Method not found: {other}")})),
            },
        };
        writeln!(stdout, "{}", serde_json::to_string(&resp).unwrap())
            .map_err(|e| format!("stdout write error: {e}"))?;
        stdout.flush().ok();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::resolve_launch_target;

    #[test]
    fn resolves_urls_and_rejects_missing_apps_cleanly() {
        assert_eq!(resolve_launch_target("https://example.com").unwrap(), "https://example.com");
        assert!(resolve_launch_target("nonexistent_app_xyz_99999").is_err());
    }
}
