use std::io::{self, BufRead, Write};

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
            {"name": "control_status", "description": "Return cursor position and safety override status."},
            {"name": "control_reset", "description": "Reset safety override after user confirmation."}
        ]
    })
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
            let target = args
                .get("target")
                .or_else(|| args.get("app"))
                .or_else(|| args.get("command"))
                .and_then(|v| v.as_str())
                .ok_or("missing target")?
                .trim();
            if target.is_empty() {
                return Err("target cannot be empty".to_string());
            }
            let child = std::process::Command::new("cmd")
                .args(["/C", "start", "", target])
                .spawn()
                .map_err(|e| format!("Failed to launch '{target}': {e}"))?;
            Ok(json!({"launched": target, "pid": child.id()}))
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
