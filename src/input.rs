use std::mem::size_of;

use windows::Win32::UI::Input::KeyboardAndMouse::{
    SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBDINPUT, KEYEVENTF_KEYUP,
    KEYEVENTF_UNICODE, MOUSEEVENTF_ABSOLUTE, MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP,
    MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP, MOUSEEVENTF_MOVE, MOUSEEVENTF_RIGHTDOWN,
    MOUSEEVENTF_RIGHTUP, MOUSEEVENTF_VIRTUALDESK, MOUSEEVENTF_WHEEL, MOUSEINPUT, VIRTUAL_KEY,
    VK_CONTROL, VK_MENU, VK_RETURN, VK_SHIFT, VK_TAB, VK_ESCAPE, VK_BACK, VK_SPACE, VK_UP,
    VK_DOWN, VK_LEFT, VK_RIGHT, VK_LWIN,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetCursorPos, GetSystemMetrics, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN,
    SM_YVIRTUALSCREEN,
};
use windows::Win32::Foundation::POINT;

use crate::safety::SafetyGuard;

fn to_abs_virtual(x: i32, y: i32) -> (i32, i32) {
    unsafe {
        let vx = GetSystemMetrics(SM_XVIRTUALSCREEN);
        let vy = GetSystemMetrics(SM_YVIRTUALSCREEN);
        let vw = GetSystemMetrics(SM_CXVIRTUALSCREEN).max(1);
        let vh = GetSystemMetrics(SM_CYVIRTUALSCREEN).max(1);
        let nx = (((x - vx) as f64) * 65535.0 / ((vw - 1).max(1) as f64)).round() as i32;
        let ny = (((y - vy) as f64) * 65535.0 / ((vh - 1).max(1) as f64)).round() as i32;
        (nx.clamp(0, 65535), ny.clamp(0, 65535))
    }
}

fn send(inputs: &[INPUT]) -> Result<(), String> {
    let sent = unsafe { SendInput(inputs, size_of::<INPUT>() as i32) };
    if sent as usize != inputs.len() {
        return Err(format!("SendInput sent {sent}/{} events", inputs.len()));
    }
    Ok(())
}

pub fn cursor_position() -> Result<(i32, i32), String> {
    let mut pt = POINT::default();
    unsafe { GetCursorPos(&mut pt) }.map_err(|e| format!("GetCursorPos failed: {e}"))?;
    Ok((pt.x, pt.y))
}

pub fn mouse_move(x: i32, y: i32, guard: &SafetyGuard) -> Result<(i32, i32), String> {
    guard.check_or_trip()?;
    let (ax, ay) = to_abs_virtual(x, y);
    let inp = INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dx: ax,
                dy: ay,
                mouseData: 0,
                dwFlags: MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    };
    send(&[inp])?;
    guard.record_agent_cursor(x, y);
    Ok((x, y))
}

pub fn mouse_click(
    button: &str,
    clicks: u32,
    pos: Option<(i32, i32)>,
    guard: &SafetyGuard,
) -> Result<(i32, i32), String> {
    guard.check_or_trip()?;
    if let Some((x, y)) = pos {
        mouse_move(x, y, guard)?;
    }
    let (down, up) = match button.to_ascii_lowercase().as_str() {
        "left" => (MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP),
        "right" => (MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP),
        "middle" => (MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP),
        other => return Err(format!("Unsupported mouse button: {other}")),
    };
    let mut seq = Vec::with_capacity((clicks.clamp(1, 3) as usize) * 2);
    for _ in 0..clicks.clamp(1, 3) {
        seq.push(INPUT {
            r#type: INPUT_MOUSE,
            Anonymous: INPUT_0 {
                mi: MOUSEINPUT {
                    dwFlags: down,
                    ..Default::default()
                },
            },
        });
        seq.push(INPUT {
            r#type: INPUT_MOUSE,
            Anonymous: INPUT_0 {
                mi: MOUSEINPUT {
                    dwFlags: up,
                    ..Default::default()
                },
            },
        });
    }
    send(&seq)?;
    cursor_position()
}

pub fn mouse_scroll(delta: i32, guard: &SafetyGuard) -> Result<(), String> {
    guard.check_or_trip()?;
    let inp = INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                mouseData: (delta * 120) as u32,
                dwFlags: MOUSEEVENTF_WHEEL,
                ..Default::default()
            },
        },
    };
    send(&[inp])
}

/// Inject arbitrary Unicode text (Spanish accents, punctuation, symbols) directly via SendInput.
pub fn type_unicode(text: &str, guard: &SafetyGuard) -> Result<usize, String> {
    guard.check_or_trip()?;
    let mut seq = Vec::with_capacity(text.len() * 2);
    for unit in text.encode_utf16() {
        seq.push(INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: VIRTUAL_KEY(0),
                    wScan: unit,
                    dwFlags: KEYEVENTF_UNICODE,
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        });
        seq.push(INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: VIRTUAL_KEY(0),
                    wScan: unit,
                    dwFlags: KEYEVENTF_UNICODE | KEYEVENTF_KEYUP,
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        });
    }
    if !seq.is_empty() {
        send(&seq)?;
    }
    Ok(text.chars().count())
}

pub fn parse_vk(name: &str) -> Result<VIRTUAL_KEY, String> {
    let upper = name.trim().to_ascii_uppercase();
    if upper.len() == 1 {
        let b = upper.as_bytes()[0];
        if b.is_ascii_alphanumeric() {
            return Ok(VIRTUAL_KEY(b as u16));
        }
    }
    match upper.as_str() {
        "CTRL" | "CONTROL" => Ok(VK_CONTROL),
        "ALT" => Ok(VK_MENU),
        "SHIFT" => Ok(VK_SHIFT),
        "WIN" | "SUPER" => Ok(VK_LWIN),
        "ENTER" | "RETURN" => Ok(VK_RETURN),
        "TAB" => Ok(VK_TAB),
        "ESC" | "ESCAPE" => Ok(VK_ESCAPE),
        "BACKSPACE" | "BACK" => Ok(VK_BACK),
        "SPACE" => Ok(VK_SPACE),
        "UP" => Ok(VK_UP),
        "DOWN" => Ok(VK_DOWN),
        "LEFT" => Ok(VK_LEFT),
        "RIGHT" => Ok(VK_RIGHT),
        other => Err(format!("Unsupported key name: {other}")),
    }
}

pub fn hotkey(keys: &[String], guard: &SafetyGuard) -> Result<(), String> {
    guard.check_or_trip()?;
    let vks: Vec<VIRTUAL_KEY> = keys.iter().map(|k| parse_vk(k)).collect::<Result<_, _>>()?;
    if vks.is_empty() {
        return Err("hotkey requires at least one key".to_string());
    }
    let mut seq = Vec::with_capacity(vks.len() * 2);
    for &vk in &vks {
        seq.push(INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: vk,
                    ..Default::default()
                },
            },
        });
    }
    for &vk in vks.iter().rev() {
        seq.push(INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: vk,
                    dwFlags: KEYEVENTF_KEYUP,
                    ..Default::default()
                },
            },
        });
    }
    send(&seq)
}

#[cfg(test)]
mod tests {
    use super::parse_vk;
    use windows::Win32::UI::Input::KeyboardAndMouse::{VK_CONTROL, VK_RETURN};

    #[test]
    fn parses_common_virtual_keys() {
        assert_eq!(parse_vk("ctrl").unwrap(), VK_CONTROL);
        assert_eq!(parse_vk("enter").unwrap(), VK_RETURN);
        assert_eq!(parse_vk("a").unwrap().0, b'A' as u16);
        assert!(parse_vk("unknown_key_xyz").is_err());
    }
}
