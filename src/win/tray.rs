//! Tray icon: the app's only permanent UI. Draws its own icon (no resource files).

use crate::win::util::fill_wide;
use anyhow::{Result, anyhow};
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateBitmap, CreateDIBSection, DIB_RGB_COLORS,
    DeleteObject,
};
use windows::Win32::UI::Shell::{
    NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP, NIIF_ERROR, NIIF_INFO, NIM_ADD,
    NIM_DELETE, NIM_MODIFY, NIM_SETVERSION, NOTIFYICON_VERSION_4, NOTIFYICONDATAW,
    Shell_NotifyIconW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateIconIndirect, GetSystemMetrics, HICON, ICONINFO, SM_CXSMICON,
};

const ICON_ID: u32 = 1;

fn base(hwnd: HWND) -> NOTIFYICONDATAW {
    NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: ICON_ID,
        ..Default::default()
    }
}

pub fn add(hwnd: HWND, callback_msg: u32, icon: HICON, tip: &str) -> bool {
    let mut nid = base(hwnd);
    nid.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP | NIF_SHOWTIP;
    nid.uCallbackMessage = callback_msg;
    nid.hIcon = icon;
    fill_wide(&mut nid.szTip, tip);
    unsafe {
        let ok = Shell_NotifyIconW(NIM_ADD, &nid).as_bool();
        nid.Anonymous.uVersion = NOTIFYICON_VERSION_4;
        let _ = Shell_NotifyIconW(NIM_SETVERSION, &nid);
        ok
    }
}

pub fn set_tip(hwnd: HWND, tip: &str) {
    let mut nid = base(hwnd);
    nid.uFlags = NIF_TIP | NIF_SHOWTIP;
    fill_wide(&mut nid.szTip, tip);
    unsafe {
        let _ = Shell_NotifyIconW(NIM_MODIFY, &nid);
    }
}

pub fn balloon(hwnd: HWND, title: &str, text: &str, error: bool) {
    let mut nid = base(hwnd);
    nid.uFlags = NIF_INFO;
    nid.dwInfoFlags = if error { NIIF_ERROR } else { NIIF_INFO };
    fill_wide(&mut nid.szInfoTitle, title);
    fill_wide(&mut nid.szInfo, text);
    unsafe {
        let _ = Shell_NotifyIconW(NIM_MODIFY, &nid);
    }
}

pub fn remove(hwnd: HWND) {
    let nid = base(hwnd);
    unsafe {
        let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
    }
}

/// Coverage (0–1) of the icon's two shapes at point (x, y) in unit coordinates:
/// a rounded square and, inside it, a "C".
fn shapes(x: f32, y: f32) -> (bool, bool) {
    let r = 14.0 / 64.0;
    let cx = x.clamp(r, 1.0 - r);
    let cy = y.clamp(r, 1.0 - r);
    let in_square = (x - cx).powi(2) + (y - cy).powi(2) <= r * r;
    let (dx, dy) = (x - 0.5, y - 0.5);
    let dist = (dx * dx + dy * dy).sqrt();
    let angle = dy.atan2(dx).to_degrees();
    let in_c = (0.17..=0.31).contains(&dist) && angle.abs() > 45.0;
    (in_square, in_c)
}

/// Brand icon (indigo rounded square, white C), anti-aliased at the tray's icon size.
pub fn make_icon() -> Result<HICON> {
    let size = unsafe { GetSystemMetrics(SM_CXSMICON) }.clamp(16, 64);
    const SS: i32 = 4;
    let mut pixels = vec![0u32; (size * size) as usize];
    for py in 0..size {
        for px in 0..size {
            let (mut sq, mut c) = (0, 0);
            for sy in 0..SS {
                for sx in 0..SS {
                    let x = (px as f32 + (sx as f32 + 0.5) / SS as f32) / size as f32;
                    let y = (py as f32 + (sy as f32 + 0.5) / SS as f32) / size as f32;
                    let (in_sq, in_c) = shapes(x, y);
                    sq += in_sq as i32;
                    c += (in_sq && in_c) as i32;
                }
            }
            let n = (SS * SS) as f32;
            let alpha = sq as f32 / n;
            if alpha == 0.0 {
                continue;
            }
            let white = c as f32 / sq as f32;
            let mix = |bg: f32| (bg * (1.0 - white) + 255.0 * white).round() as u32;
            let (r, g, b) = (mix(0x4F as f32), mix(0x46 as f32), mix(0xE5 as f32));
            let a = (alpha * 255.0).round() as u32;
            pixels[(py * size + px) as usize] = (a << 24) | (r << 16) | (g << 8) | b;
        }
    }
    unsafe {
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: size,
                biHeight: -size,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits = std::ptr::null_mut();
        let color = CreateDIBSection(None, &info, DIB_RGB_COLORS, &mut bits, None, 0)?;
        std::ptr::copy_nonoverlapping(pixels.as_ptr(), bits as *mut u32, pixels.len());
        let mask = CreateBitmap(size, size, 1, 1, None);
        let icon_info = ICONINFO {
            fIcon: true.into(),
            xHotspot: 0,
            yHotspot: 0,
            hbmMask: mask,
            hbmColor: color,
        };
        let icon = CreateIconIndirect(&icon_info);
        let _ = DeleteObject(color.into());
        let _ = DeleteObject(mask.into());
        icon.map_err(|e| anyhow!("creating tray icon: {e}"))
    }
}
