pub mod audio;
pub mod exec;
pub mod input;
pub mod mcp;
pub mod recorder;
pub mod safety;
pub mod screen;
pub mod uia;
pub mod windows_mgr;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

impl Rect {
    pub fn validate(self) -> Result<Self, String> {
        if self.width <= 0 || self.height <= 0 {
            return Err(format!(
                "Invalid region dimensions: {}x{} (must be positive)",
                self.width, self.height
            ));
        }
        Ok(self)
    }
}
