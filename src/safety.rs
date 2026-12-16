use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::POINT;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_ESCAPE};
use windows::Win32::UI::WindowsAndMessaging::GetCursorPos;

/// Tracks hardware override signals: physical mouse movement away from the last
/// agent-commanded position or a double-tap of the Escape key.
pub struct SafetyGuard {
    tripped: AtomicBool,
    reason: Mutex<Option<String>>,
    last_agent_pos: Mutex<Option<(i32, i32)>>,
    last_esc: Mutex<Option<Instant>>,
    esc_was_down: AtomicBool,
    move_threshold_px: i32,
}

impl Default for SafetyGuard {
    fn default() -> Self {
        Self::new(24)
    }
}

impl SafetyGuard {
    pub fn new(move_threshold_px: i32) -> Self {
        Self {
            tripped: AtomicBool::new(false),
            reason: Mutex::new(None),
            last_agent_pos: Mutex::new(None),
            last_esc: Mutex::new(None),
            esc_was_down: AtomicBool::new(false),
            move_threshold_px: move_threshold_px.max(4),
        }
    }

    pub fn record_agent_cursor(&self, x: i32, y: i32) {
        if let Ok(mut pos) = self.last_agent_pos.lock() {
            *pos = Some((x, y));
        }
    }

    pub fn reset(&self) {
        self.tripped.store(false, Ordering::SeqCst);
        if let Ok(mut r) = self.reason.lock() {
            *r = None;
        }
        if let Ok(mut p) = self.last_agent_pos.lock() {
            *p = None;
        }
        if let Ok(mut t) = self.last_esc.lock() {
            *t = None;
        }
    }

    pub fn is_tripped(&self) -> Option<String> {
        if self.tripped.load(Ordering::SeqCst) {
            return self
                .reason
                .lock()
                .ok()
                .and_then(|g| g.clone())
                .or_else(|| Some("safety override active".to_string()));
        }
        None
    }

    /// Poll hardware state before executing any automated action.
    pub fn check_or_trip(&self) -> Result<(), String> {
        if let Some(why) = self.is_tripped() {
            return Err(why);
        }

        // 1. Check Escape double-tap (within 450 ms)
        let esc_down = unsafe { (GetAsyncKeyState(VK_ESCAPE.0 as i32) as u16 & 0x8000) != 0 };
        let prev = self.esc_was_down.swap(esc_down, Ordering::SeqCst);
        if esc_down && !prev {
            let now = Instant::now();
            if let Ok(mut last) = self.last_esc.lock() {
                if let Some(prev_t) = *last {
                    if now.duration_since(prev_t) <= Duration::from_millis(450) {
                        return self.trip("Aborted: double-Escape safety override");
                    }
                }
                *last = Some(now);
            }
        }

        // 2. Check physical mouse movement away from last agent cursor
        if let Ok(last_pos) = self.last_agent_pos.lock() {
            if let Some((ax, ay)) = *last_pos {
                let mut pt = POINT::default();
                if unsafe { GetCursorPos(&mut pt).is_ok() } {
                    let dx = (pt.x - ax).abs();
                    let dy = (pt.y - ay).abs();
                    if dx > self.move_threshold_px || dy > self.move_threshold_px {
                        return self.trip(&format!(
                            "Yielded control: physical mouse moved to ({}, {}) from ({}, {})",
                            pt.x, pt.y, ax, ay
                        ));
                    }
                }
            }
        }
        Ok(())
    }

    fn trip(&self, msg: &str) -> Result<(), String> {
        self.tripped.store(true, Ordering::SeqCst);
        if let Ok(mut r) = self.reason.lock() {
            *r = Some(msg.to_string());
        }
        Err(msg.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::SafetyGuard;

    #[test]
    fn guard_trips_and_resets_cleanly() {
        let g = SafetyGuard::new(20);
        assert!(g.is_tripped().is_none());
        let err = g.trip("manual stop").unwrap_err();
        assert!(err.contains("manual stop"));
        assert_eq!(g.is_tripped().as_deref(), Some("manual stop"));
        g.reset();
        assert!(g.is_tripped().is_none());
    }
}
