use crate::core::indicator::{HEIGHT, Label, Renderer, WIDTH};
use anyhow::{Result, ensure};
use std::time::Instant;
use windows::Win32::Foundation::{COLORREF, HWND, POINT, SIZE};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{BOOL, w};

pub const TIMER: usize = 1;

pub struct Indicator {
    owner: HWND,
    window: HWND,
    surface: Surface,
    renderer: Renderer,
    start: Instant,
    animate: bool,
}

impl Indicator {
    pub fn show(owner: HWND, origin: POINT) -> Result<Self> {
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let mut dpi = 96;
        let mut vertical_dpi = 96;
        let mut animate = BOOL(1);
        unsafe {
            let monitor = MonitorFromPoint(origin, MONITOR_DEFAULTTOPRIMARY);
            GetMonitorInfoW(monitor, &mut info).ok()?;
            GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi, &mut vertical_dpi)?;
            let _ = SystemParametersInfoW(
                SPI_GETCLIENTAREAANIMATION,
                0,
                Some((&raw mut animate).cast()),
                SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS::default(),
            );
        }
        let scale = dpi as f32 / 96.0;
        let width = (WIDTH as f32 * scale).round() as i32;
        let height = (HEIGHT as f32 * scale).round() as i32;
        let mut surface = Surface::new(width, height)?;
        let label = surface.label(scale)?;
        let renderer = Renderer::new(width as usize, height as usize, scale, label);
        let window = unsafe {
            CreateWindowExW(
                WS_EX_LAYERED
                    | WS_EX_TOPMOST
                    | WS_EX_NOACTIVATE
                    | WS_EX_TOOLWINDOW
                    | WS_EX_TRANSPARENT,
                w!("STATIC"),
                w!(""),
                WS_POPUP,
                info.rcWork.right - width,
                info.rcWork.bottom - height,
                width,
                height,
                None,
                None,
                None,
                None,
            )?
        };
        let mut indicator = Self {
            owner,
            window,
            surface,
            renderer,
            start: Instant::now(),
            animate: animate.as_bool(),
        };
        indicator.tick()?;
        unsafe {
            let _ = SetWindowDisplayAffinity(window, WDA_EXCLUDEFROMCAPTURE);
            let _ = ShowWindow(window, SW_SHOWNOACTIVATE);
        }
        Ok(indicator)
    }

    pub fn tick(&mut self) -> Result<bool> {
        let elapsed = self.start.elapsed().as_millis() as u32;
        let Some(delay) = self
            .renderer
            .paint(self.surface.pixels(), elapsed, self.animate)
        else {
            return Ok(false);
        };
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: 255,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        unsafe {
            UpdateLayeredWindow(
                self.window,
                None,
                None,
                Some(&self.surface.size),
                Some(self.surface.dc),
                Some(&POINT::default()),
                COLORREF(0),
                Some(&blend),
                ULW_ALPHA,
            )?;
            ensure!(
                SetTimer(Some(self.owner), TIMER, delay, None) != 0,
                "could not schedule animation"
            );
        }
        Ok(true)
    }
}

impl Drop for Indicator {
    fn drop(&mut self) {
        unsafe {
            let _ = KillTimer(Some(self.owner), TIMER);
            let _ = DestroyWindow(self.window);
        }
    }
}

struct Surface {
    size: SIZE,
    dc: HDC,
    bitmap: HBITMAP,
    previous: HGDIOBJ,
    bits: *mut u32,
}

impl Surface {
    fn new(width: i32, height: i32) -> Result<Self> {
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                biHeight: -height,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        unsafe {
            let mut bits = std::ptr::null_mut();
            let bitmap = CreateDIBSection(None, &info, DIB_RGB_COLORS, &mut bits, None, 0)?;
            let dc = CreateCompatibleDC(None);
            if dc.is_invalid() {
                let _ = DeleteObject(bitmap.into());
                anyhow::bail!("could not create indicator drawing context");
            }
            let previous = SelectObject(dc, bitmap.into());
            let surface = Self {
                size: SIZE {
                    cx: width,
                    cy: height,
                },
                dc,
                bitmap,
                previous,
                bits: bits.cast(),
            };
            ensure!(!previous.is_invalid(), "could not select indicator bitmap");
            Ok(surface)
        }
    }

    fn pixels(&mut self) -> &mut [u32] {
        unsafe { std::slice::from_raw_parts_mut(self.bits, (self.size.cx * self.size.cy) as usize) }
    }

    fn label(&mut self, scale: f32) -> Result<Label> {
        let text: Vec<_> = "Clip saved".encode_utf16().collect();
        let mut extent = SIZE::default();
        self.pixels().fill(0);
        unsafe {
            let font = CreateFontW(
                -(14.0 * scale).round() as i32,
                0,
                0,
                0,
                FW_SEMIBOLD.0 as i32,
                0,
                0,
                0,
                DEFAULT_CHARSET,
                OUT_DEFAULT_PRECIS,
                CLIP_DEFAULT_PRECIS,
                ANTIALIASED_QUALITY,
                0,
                w!("Segoe UI"),
            );
            ensure!(!font.is_invalid(), "could not create indicator font");
            let old = SelectObject(self.dc, font.into());
            SetBkColor(self.dc, COLORREF(0));
            SetTextColor(self.dc, COLORREF(0xffffff));
            let drawn = !old.is_invalid()
                && GetTextExtentPoint32W(self.dc, &text, &mut extent).as_bool()
                && TextOutW(self.dc, 0, 0, &text).as_bool()
                && GdiFlush().as_bool();
            SelectObject(self.dc, old);
            let _ = DeleteObject(font.into());
            ensure!(drawn, "could not render indicator label");
        }
        ensure!(
            (1..=self.size.cx).contains(&extent.cx) && (1..=self.size.cy).contains(&extent.cy),
            "invalid indicator label size"
        );
        let stride = self.size.cx as usize;
        let width = extent.cx as usize;
        let alpha = self
            .pixels()
            .chunks_exact(stride)
            .take(extent.cy as usize)
            .flat_map(|row| row[..width].iter().map(|pixel| *pixel as u8))
            .collect();
        Ok(Label { width, alpha })
    }
}

impl Drop for Surface {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.previous);
            let _ = DeleteObject(self.bitmap.into());
            let _ = DeleteDC(self.dc);
        }
    }
}
