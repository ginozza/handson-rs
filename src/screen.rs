use std::io::Cursor;
use std::mem::size_of;

use image::{ImageFormat, RgbaImage};
use serde::Serialize;
use windows::Win32::Graphics::Gdi::{
    BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject, GetDC, GetDIBits,
    ReleaseDC, SelectObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, SRCCOPY,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetSystemMetrics, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN,
};

use crate::Rect;

#[derive(Debug, Clone)]
pub struct RawFrame {
    pub width: i32,
    pub height: i32,
    /// Top-down RGBA pixels (4 bytes/pixel).
    pub rgba: Vec<u8>,
}

#[derive(Debug, Clone, Serialize)]
pub struct FrameDiff {
    pub width: i32,
    pub height: i32,
    pub changed_pixels: usize,
    pub change_ratio: f64,
    pub changed_bbox: Option<Rect>,
}

pub fn virtual_screen_rect() -> Rect {
    unsafe {
        Rect {
            x: GetSystemMetrics(SM_XVIRTUALSCREEN),
            y: GetSystemMetrics(SM_YVIRTUALSCREEN),
            width: GetSystemMetrics(SM_CXVIRTUALSCREEN).max(1),
            height: GetSystemMetrics(SM_CYVIRTUALSCREEN).max(1),
        }
    }
}

/// Capture the virtual desktop (or a region) into top-down RGBA bytes using Win32 BitBlt + GetDIBits.
pub fn capture_rgba(region: Option<Rect>) -> Result<RawFrame, String> {
    let target = match region {
        Some(r) => r.validate()?,
        None => virtual_screen_rect(),
    };

    unsafe {
        let hdc_screen = GetDC(None);
        if hdc_screen.is_invalid() {
            return Err("GetDC(NULL) failed".to_string());
        }
        let hdc_mem = CreateCompatibleDC(hdc_screen);
        if hdc_mem.is_invalid() {
            ReleaseDC(None, hdc_screen);
            return Err("CreateCompatibleDC failed".to_string());
        }
        let hbm = CreateCompatibleBitmap(hdc_screen, target.width, target.height);
        if hbm.is_invalid() {
            let _ = DeleteDC(hdc_mem);
            ReleaseDC(None, hdc_screen);
            return Err("CreateCompatibleBitmap failed".to_string());
        }

        let old = SelectObject(hdc_mem, hbm);
        let blt_ok = BitBlt(
            hdc_mem,
            0,
            0,
            target.width,
            target.height,
            hdc_screen,
            target.x,
            target.y,
            SRCCOPY,
        );

        let mut bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: target.width,
                biHeight: -target.height, // top-down DIB
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };

        let mut buf = vec![0u8; (target.width as usize) * (target.height as usize) * 4];
        let scanlines = if blt_ok.is_ok() {
            GetDIBits(
                hdc_mem,
                hbm,
                0,
                target.height as u32,
                Some(buf.as_mut_ptr() as *mut _),
                &mut bmi,
                DIB_RGB_COLORS,
            )
        } else {
            0
        };

        SelectObject(hdc_mem, old);
        let _ = DeleteObject(hbm);
        let _ = DeleteDC(hdc_mem);
        ReleaseDC(None, hdc_screen);

        if blt_ok.is_err() || scanlines == 0 {
            return Err("BitBlt / GetDIBits screen capture failed".to_string());
        }

        // Convert BGRA -> RGBA in place and force opaque alpha
        for px in buf.chunks_exact_mut(4) {
            px.swap(0, 2);
            px[3] = 255;
        }

        Ok(RawFrame {
            width: target.width,
            height: target.height,
            rgba: buf,
        })
    }
}

pub fn encode_png(frame: &RawFrame) -> Result<Vec<u8>, String> {
    let img = RgbaImage::from_raw(frame.width as u32, frame.height as u32, frame.rgba.clone())
        .ok_or_else(|| "Invalid RGBA buffer dimensions".to_string())?;
    let mut out = Cursor::new(Vec::new());
    img.write_to(&mut out, ImageFormat::Png)
        .map_err(|e| format!("PNG encode failed: {e}"))?;
    Ok(out.into_inner())
}

/// Compare two same-sized RGBA frames and compute changed pixel count + minimal bounding box.
pub fn diff_frames(prev: &RawFrame, curr: &RawFrame, channel_tol: u8) -> Result<FrameDiff, String> {
    if prev.width != curr.width || prev.height != curr.height {
        return Err("Cannot diff frames of different dimensions".to_string());
    }
    let w = curr.width as usize;
    let h = curr.height as usize;
    let tol = channel_tol as i16;
    let mut changed = 0usize;
    let mut min_x = w;
    let mut min_y = h;
    let mut max_x = 0usize;
    let mut max_y = 0usize;

    for y in 0..h {
        let row_off = y * w * 4;
        for x in 0..w {
            let idx = row_off + x * 4;
            let dr = (prev.rgba[idx] as i16 - curr.rgba[idx] as i16).abs();
            let dg = (prev.rgba[idx + 1] as i16 - curr.rgba[idx + 1] as i16).abs();
            let db = (prev.rgba[idx + 2] as i16 - curr.rgba[idx + 2] as i16).abs();
            if dr > tol || dg > tol || db > tol {
                changed += 1;
                if x < min_x {
                    min_x = x;
                }
                if y < min_y {
                    min_y = y;
                }
                if x > max_x {
                    max_x = x;
                }
                if y > max_y {
                    max_y = y;
                }
            }
        }
    }

    let total = (w * h).max(1);
    let bbox = if changed > 0 {
        Some(Rect {
            x: min_x as i32,
            y: min_y as i32,
            width: (max_x - min_x + 1) as i32,
            height: (max_y - min_y + 1) as i32,
        })
    } else {
        None
    };

    Ok(FrameDiff {
        width: curr.width,
        height: curr.height,
        changed_pixels: changed,
        change_ratio: changed as f64 / total as f64,
        changed_bbox: bbox,
    })
}

#[cfg(test)]
mod tests {
    use super::{diff_frames, RawFrame};

    #[test]
    fn diff_frames_locates_changed_region() {
        let prev = RawFrame {
            width: 4,
            height: 4,
            rgba: vec![10; 4 * 4 * 4],
        };
        let mut curr_buf = vec![10; 4 * 4 * 4];
        // Change pixel (2, 1)
        let idx = (1 * 4 + 2) * 4;
        curr_buf[idx] = 200;
        let curr = RawFrame {
            width: 4,
            height: 4,
            rgba: curr_buf,
        };
        let d = diff_frames(&prev, &curr, 5).unwrap();
        assert_eq!(d.changed_pixels, 1);
        let box_ = d.changed_bbox.unwrap();
        assert_eq!((box_.x, box_.y, box_.width, box_.height), (2, 1, 1, 1));
    }
}
