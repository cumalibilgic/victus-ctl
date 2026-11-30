//! Tray icon drawn at runtime: a disc coloured by fan mode with a hub
//! coloured by GPU mode. No resource files needed.

use windows::Win32::Foundation::TRUE;
use windows::Win32::Graphics::Gdi::{
    CreateBitmap, CreateDIBSection, DeleteObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB,
    DIB_RGB_COLORS,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateIconIndirect, GetSystemMetrics, HICON, ICONINFO, SM_CXSMICON,
};

pub type Rgb = (u8, u8, u8);

pub const FAN_AUTO: Rgb = (0x3B, 0x82, 0xF6);
pub const FAN_MAX: Rgb = (0xEF, 0x44, 0x44);
pub const FAN_MANUAL: Rgb = (0xA8, 0x55, 0xF7);
pub const UNKNOWN: Rgb = (0x80, 0x80, 0x80);
pub const HUB_BALANCED: Rgb = (0xFF, 0xFF, 0xFF);
pub const HUB_PERFORMANCE: Rgb = (0xFA, 0xCC, 0x15);

/// Coverage of a pixel centre at distance `d` from a disc of radius `r`.
fn coverage(d: f32, r: f32) -> f32 {
    (r - d + 0.5).clamp(0.0, 1.0)
}

/// BGRA pixels (straight alpha), top-down rows.
pub fn pixels(size: i32, disc: Rgb, hub: Rgb) -> Vec<u32> {
    let s = size as f32;
    let c = s / 2.0;
    let r_out = s / 2.0 - 0.5;
    let r_hub = s * 0.22;
    let mut px = Vec::with_capacity((size * size) as usize);
    for y in 0..size {
        for x in 0..size {
            let d = ((x as f32 + 0.5 - c).powi(2) + (y as f32 + 0.5 - c).powi(2)).sqrt();
            let a_out = coverage(d, r_out);
            let a_hub = coverage(d, r_hub);
            let mix = |o: u8, h: u8| (o as f32 * (1.0 - a_hub) + h as f32 * a_hub).round() as u32;
            let (r, g, b) = (mix(disc.0, hub.0), mix(disc.1, hub.1), mix(disc.2, hub.2));
            let a = (a_out * 255.0).round() as u32;
            px.push((a << 24) | (r << 16) | (g << 8) | b);
        }
    }
    px
}

/// Creates an HICON at the system small-icon size. Caller destroys it.
pub fn make(disc: Rgb, hub: Rgb) -> Option<HICON> {
    unsafe {
        let size = GetSystemMetrics(SM_CXSMICON).max(16);
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: size,
                biHeight: -size, // top-down
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits = std::ptr::null_mut();
        let color = CreateDIBSection(None, &bmi, DIB_RGB_COLORS, &mut bits, None, 0).ok()?;
        let src = pixels(size, disc, hub);
        std::ptr::copy_nonoverlapping(src.as_ptr(), bits as *mut u32, src.len());
        // With a 32-bit colour bitmap the alpha channel wins; the mask only has to exist.
        let mask_bits = vec![0u8; ((size + 15) / 16 * 2 * size) as usize];
        let mask = CreateBitmap(size, size, 1, 1, Some(mask_bits.as_ptr() as _));
        let info = ICONINFO {
            fIcon: TRUE,
            xHotspot: 0,
            yHotspot: 0,
            hbmMask: mask,
            hbmColor: color,
        };
        let icon = CreateIconIndirect(&info).ok();
        let _ = DeleteObject(color.into());
        let _ = DeleteObject(mask.into());
        icon
    }
}
