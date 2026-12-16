use serde::Serialize;
use windows::Win32::Foundation::{BOOL, HWND, LPARAM, RECT};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetForegroundWindow, GetWindowRect, GetWindowTextLengthW, GetWindowTextW,
    IsWindowVisible, SetForegroundWindow, ShowWindow, SW_RESTORE,
};

#[derive(Debug, Clone, Serialize)]
pub struct WindowInfo {
    pub hwnd: isize,
    pub title: String,
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    pub foreground: bool,
}

unsafe extern "system" fn enum_cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
    if !IsWindowVisible(hwnd).as_bool() {
        return BOOL(1);
    }
    let len = GetWindowTextLengthW(hwnd);
    if len <= 0 {
        return BOOL(1);
    }
    let mut buf = vec![0u16; (len + 1) as usize];
    let read = GetWindowTextW(hwnd, &mut buf);
    if read <= 0 {
        return BOOL(1);
    }
    let title = String::from_utf16_lossy(&buf[..read as usize]);
    if title.trim().is_empty() {
        return BOOL(1);
    }
    let mut r = RECT::default();
    if GetWindowRect(hwnd, &mut r).is_err() {
        return BOOL(1);
    }
    let list = &mut *(lparam.0 as *mut Vec<WindowInfo>);
    let fg = GetForegroundWindow();
    list.push(WindowInfo {
        hwnd: hwnd.0 as isize,
        title,
        x: r.left,
        y: r.top,
        width: r.right - r.left,
        height: r.bottom - r.top,
        foreground: hwnd == fg,
    });
    BOOL(1)
}

pub fn list_windows() -> Vec<WindowInfo> {
    let mut list: Vec<WindowInfo> = Vec::new();
    unsafe {
        let _ = EnumWindows(Some(enum_cb), LPARAM(&mut list as *mut Vec<WindowInfo> as isize));
    }
    list
}

pub fn focus_window_by_title(query: &str) -> Result<WindowInfo, String> {
    let q = query.trim().to_ascii_lowercase();
    if q.is_empty() {
        return Err("title query cannot be empty".to_string());
    }
    let wins = list_windows();
    let target = wins
        .into_iter()
        .find(|w| w.title.to_ascii_lowercase().contains(&q))
        .ok_or_else(|| format!("No visible window matching '{query}'"))?;
    unsafe {
        let hwnd = HWND(target.hwnd as *mut _);
        let _ = ShowWindow(hwnd, SW_RESTORE);
        let _ = SetForegroundWindow(hwnd);
    }
    Ok(target)
}
