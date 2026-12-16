use std::fs::{create_dir_all, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TrajectoryEvent {
    pub ts_ms: u128,
    pub tool: String,
    pub args: Value,
    pub ok: bool,
    pub result_summary: String,
    pub safety_tripped: Option<String>,
}

pub fn now_ms() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0)
}

pub struct TrajectoryLogger {
    path: PathBuf,
}

impl TrajectoryLogger {
    pub fn new(path: PathBuf) -> Result<Self, String> {
        if let Some(parent) = path.parent() {
            create_dir_all(parent).map_err(|e| format!("Failed to create log dir: {e}"))?;
        }
        Ok(Self { path })
    }

    pub fn log(&self, event: &TrajectoryEvent) -> Result<(), String> {
        let mut f = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)
            .map_err(|e| format!("Failed to open trajectory log: {e}"))?;
        let line = serde_json::to_string(event).map_err(|e| format!("Serialize error: {e}"))?;
        writeln!(f, "{line}").map_err(|e| format!("Write error: {e}"))?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{now_ms, TrajectoryEvent, TrajectoryLogger};
    use serde_json::json;

    #[test]
    fn writes_jsonl_trajectory_event() {
        let dir = std::env::temp_dir().join("handson-rs-test-traj");
        let file = dir.join("traj.jsonl");
        let _ = std::fs::remove_file(&file);
        let logger = TrajectoryLogger::new(file.clone()).unwrap();
        logger
            .log(&TrajectoryEvent {
                ts_ms: now_ms(),
                tool: "mouse_click".to_string(),
                args: json!({"x": 100, "y": 200}),
                ok: true,
                result_summary: "clicked left".to_string(),
                safety_tripped: None,
            })
            .unwrap();
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(text.contains("\"mouse_click\""));
        let _ = std::fs::remove_file(&file);
    }
}
