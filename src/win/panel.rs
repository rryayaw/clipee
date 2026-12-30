//! The tray panel: a small dark card that opens above the tray icon, drawn with
//! Direct2D and DirectWrite. What goes where comes from `core::panel`; this file only
//! draws it, tracks the mouse, and posts the chosen `Action` back to the main window.

use crate::core::config::MAX_MIC_VOLUME;
use crate::core::panel::{
    Action, Chevron, ClipLenError, Element, Health, Icon, Item, LABEL_W, Layout, PanelModel, Rect,
    TextEdit, UiState, VOLUME_STEP, WIDTH, layout, parse_clip_len, slider_track, slider_value,
    timecode,
};
use crate::log;
use std::cell::{Cell, RefCell};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{
    COLORREF, D2DERR_RECREATE_TARGET, HWND, LPARAM, LRESULT, POINT, WPARAM,
};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D_RECT_F, D2D_SIZE_U, D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_ALPHA_MODE_UNKNOWN, D2D1_COLOR_F,
    D2D1_PIXEL_FORMAT,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, D2D1_BITMAP_PROPERTIES, D2D1_DRAW_TEXT_OPTIONS_CLIP,
    D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_FEATURE_LEVEL_DEFAULT,
    D2D1_HWND_RENDER_TARGET_PROPERTIES, D2D1_PRESENT_OPTIONS_NONE, D2D1_RENDER_TARGET_PROPERTIES,
    D2D1_RENDER_TARGET_TYPE_DEFAULT, D2D1_RENDER_TARGET_USAGE_NONE, D2D1_ROUNDED_RECT,
    D2D1CreateFactory, ID2D1Bitmap, ID2D1Factory, ID2D1HwndRenderTarget, ID2D1SolidColorBrush,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL,
    DWRITE_FONT_WEIGHT, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_WEIGHT_SEMI_BOLD,
    DWRITE_MEASURING_MODE_NATURAL, DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT,
    DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TEXT_ALIGNMENT_TRAILING,
    DWRITE_TEXT_METRICS, DWRITE_TRIMMING, DWRITE_TRIMMING_GRANULARITY_CHARACTER,
    DWRITE_WORD_WRAPPING_NO_WRAP, DWRITE_WORD_WRAPPING_WRAP, DWriteCreateFactory, IDWriteFactory,
    IDWriteFontCollection, IDWriteTextFormat,
};
use windows::Win32::Graphics::Dwm::{
    DWM_WINDOW_CORNER_PREFERENCE, DWMWA_BORDER_COLOR, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND,
    DwmSetWindowAttribute,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_UNKNOWN};
use windows::Win32::Graphics::Gdi::ScreenToClient;
use windows::Win32::Graphics::Gdi::{
    BeginPaint, CreateRoundRectRgn, EndPaint, GetMonitorInfoW, InvalidateRect,
    MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint, PAINTSTRUCT, SetWindowRgn,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    ReleaseCapture, SetCapture, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent, VK_ESCAPE,
};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{BOOL, PCWSTR, w};

const CLASS: PCWSTR = w!("ClipeePanel");
/// Defined in Win32_UI_Controls, which isn't otherwise needed.
const WM_MOUSELEAVE: u32 = 0x02A3;
/// Gap between the panel and the screen edge / taskbar.
const MARGIN: f32 = 12.0;
/// A tray click that lands this soon after the panel closed is the click that closed
/// it, so it shouldn't reopen it.
const REOPEN_GUARD: Duration = Duration::from_millis(300);
const CARET_TIMER: usize = 1;
const CARET_BLINK_MS: u32 = 530;

// ---------------------------------------------------------------------------------------
// Palette

type Rgba = (f32, f32, f32, f32);

const fn hex(rgb: u32, a: f32) -> Rgba {
    (
        ((rgb >> 16) & 0xFF) as f32 / 255.0,
        ((rgb >> 8) & 0xFF) as f32 / 255.0,
        (rgb & 0xFF) as f32 / 255.0,
        a,
    )
}

const BG: Rgba = hex(0x1B1C1E, 1.0);
const BORDER: u32 = 0x38393B;
const HOVER: Rgba = hex(0xFFFFFF, 0.06);
const PRESSED: Rgba = hex(0xFFFFFF, 0.1);
const TRACK: Rgba = hex(0x303134, 1.0);
const SELECTED: Rgba = hex(0x505155, 1.0);
const DIVIDER: Rgba = hex(0xFFFFFF, 0.10);
const TEXT: Rgba = hex(0xFAF9F7, 1.0);
const MUTED: Rgba = hex(0xACAFB4, 1.0);
const FAINT: Rgba = hex(0x74767B, 1.0);
const INK: Rgba = hex(0x171819, 1.0);
const BRAND: Rgba = hex(0xFF6439, 1.0);
const BRAND_HOVER: Rgba = hex(0xFF805A, 1.0);
const BRAND_PRESSED: Rgba = hex(0xED542A, 1.0);
const BRAND_LIGHT: Rgba = hex(0xFF724A, 1.0);
const GREEN: Rgba = hex(0x80D8AC, 1.0);
const AMBER: Rgba = hex(0xFBBF24, 1.0);
const RED: Rgba = hex(0xFF997F, 1.0);

fn with_alpha(c: Rgba, a: f32) -> Rgba {
    (c.0, c.1, c.2, a)
}

fn health_color(h: Health) -> Rgba {
    match h {
        Health::Recording => GREEN,
        Health::Degraded => AMBER,
        Health::Stopped => RED,
    }
}

// Segoe Fluent Icons / Segoe MDL2 Assets code points (same in both fonts).
const GLYPH_SAVE: &str = "\u{E896}";
const GLYPH_CHEVRON_RIGHT: &str = "\u{E76C}";
const GLYPH_CHEVRON_DOWN: &str = "\u{E70D}";
const GLYPH_CHEVRON_UP: &str = "\u{E70E}";
const GLYPH_CHECK: &str = "\u{E73E}";
const GLYPH_EDIT: &str = "\u{E70F}";

fn glyph(icon: Icon) -> &'static str {
    match icon {
        Icon::Mode => "\u{E9E9}",
        Icon::Screen => "\u{E7F4}",
        Icon::Microphone => "\u{E720}",
        Icon::Volume => "\u{E767}",
        Icon::Keyboard => "\u{E92E}",
        Icon::Folder => "\u{E8B7}",
        Icon::OpenFolder => "\u{ED25}",
        Icon::Power => "\u{E7E8}",
    }
}

// ---------------------------------------------------------------------------------------
// State

thread_local! {
    static PANEL: RefCell<Option<Panel>> = const { RefCell::new(None) };
    static CLOSED_AT: Cell<Option<Instant>> = const { Cell::new(None) };
}

#[derive(Clone, Copy)]
enum Edge {
    /// Taskbar at the bottom (or the side): grow upwards from this y.
    Bottom(i32),
    /// Taskbar at the top: grow downwards from this y.
    Top(i32),
}

struct Panel {
    hwnd: HWND,
    owner: HWND,
    action_msg: u32,
    model: PanelModel,
    ui: UiState,
    layout: Layout,
    /// Blink phase of the clip length caret.
    caret_on: bool,
    hover: Option<usize>,
    pressed: Option<usize>,
    tracking: bool,
    dpi: f32,
    available_height: f32,
    x: i32,
    edge: Edge,
    /// Windows 10 has no DWM rounded corners, so the window is clipped to a region.
    use_region: bool,
    gfx: Option<Gfx>,
}

impl Panel {
    fn scale(&self) -> f32 {
        self.dpi / 96.0
    }

    fn relayout(&mut self) {
        self.layout = layout(&self.model, &self.ui);
        self.layout.fit_device_list(self.available_height);
    }

    /// Stop typing in the clip length box. With `strict`, invalid text stays in the box
    /// marked as an error; otherwise it's dropped and the old value comes back. Returns
    /// the setting change to apply, if any.
    fn finish_edit(&mut self, strict: bool) -> Option<Action> {
        let edit = self.ui.clip_edit.take()?;
        let result = match parse_clip_len(&edit.text) {
            Ok(secs) => {
                let changed = secs != self.model.clip_secs;
                self.model.clip_secs = secs;
                changed.then_some(Action::ClipLen(secs))
            }
            Err(ClipLenError::Unreadable | ClipLenError::OutOfRange) if strict => {
                self.ui.clip_edit = Some(TextEdit {
                    error: true,
                    ..edit
                });
                None
            }
            Err(_) => None,
        };
        if self.ui.clip_edit.is_none() {
            unsafe {
                let _ = KillTimer(Some(self.hwnd), CARET_TIMER);
            }
        }
        self.relayout();
        result
    }

    fn start_edit(&mut self) {
        if self.ui.clip_edit.is_none() {
            self.ui.clip_edit = Some(TextEdit::new(&timecode(self.model.clip_secs)));
            self.caret_on = true;
            unsafe {
                SetTimer(Some(self.hwnd), CARET_TIMER, CARET_BLINK_MS, None);
            }
            self.relayout();
        }
    }

    /// Index of the mic volume slider if it's enabled.
    fn slider(&self) -> Option<usize> {
        self.layout
            .items
            .iter()
            .position(|i| matches!(i.element, Element::Slider { enabled: true, .. }))
    }

    fn post(&self, action: Action) {
        unsafe {
            let _ = PostMessageW(
                Some(self.owner),
                self.action_msg,
                WPARAM(action.encode()),
                LPARAM(0),
            );
        }
    }

    fn px(&self, dip: f32) -> i32 {
        (dip * self.scale()).ceil() as i32
    }

    /// Window rectangle (x, y, w, h) in physical pixels for the current layout.
    fn bounds(&self) -> (i32, i32, i32, i32) {
        let (w, h) = (self.px(WIDTH), self.px(self.layout.height));
        let y = match self.edge {
            Edge::Bottom(bottom) => bottom - h,
            Edge::Top(top) => top,
        };
        (self.x, y, w, h)
    }
}

// ---------------------------------------------------------------------------------------
// Public API (main thread only)

pub fn register_class() {
    unsafe {
        let instance = GetModuleHandleW(None).unwrap_or_default();
        let wc = WNDCLASSW {
            style: CS_DROPSHADOW,
            lpfnWndProc: Some(wndproc),
            hInstance: instance.into(),
            lpszClassName: CLASS,
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            ..Default::default()
        };
        RegisterClassW(&wc);
    }
}

pub fn is_open() -> bool {
    PANEL.with(|p| p.try_borrow().map(|p| p.is_some()).unwrap_or(true))
}

/// Open the panel near the cursor, or close it if it's already open. Chosen actions
/// are posted to `owner` as `action_msg` with `wparam = Action::encode()`.
pub fn toggle(owner: HWND, action_msg: u32, model: PanelModel) {
    if is_open() {
        close();
        return;
    }
    if CLOSED_AT
        .with(|c| c.get())
        .is_some_and(|t| t.elapsed() < REOPEN_GUARD)
    {
        return;
    }
    if let Err(e) = open(owner, action_msg, model) {
        log::error(&format!("opening the tray panel: {e}"));
        close();
    }
}

/// Show fresh settings if the panel is open.
pub fn update(model: PanelModel) {
    let changed = PANEL.with(|p| {
        let Ok(mut guard) = p.try_borrow_mut() else {
            return None;
        };
        let panel = guard.as_mut()?;
        panel.model = model;
        panel.relayout();
        panel.hover = None;
        panel.pressed = None;
        Some(panel.hwnd)
    });
    if let Some(hwnd) = changed {
        resize(hwnd);
    }
}

pub fn close() {
    let hwnd = PANEL.with(|p| p.try_borrow().ok().and_then(|p| p.as_ref().map(|p| p.hwnd)));
    if let Some(hwnd) = hwnd {
        unsafe {
            let _ = DestroyWindow(hwnd);
        }
    }
}

fn open(owner: HWND, action_msg: u32, model: PanelModel) -> windows::core::Result<()> {
    let mut cursor = POINT::default();
    unsafe {
        let _ = GetCursorPos(&mut cursor);
    }
    let monitor = unsafe { MonitorFromPoint(cursor, MONITOR_DEFAULTTONEAREST) };
    let mut info = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    unsafe {
        let _ = GetMonitorInfoW(monitor, &mut info);
    }
    let (mut dpi_x, mut dpi_y) = (96u32, 96u32);
    unsafe {
        let _ = GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y);
    }
    let dpi = dpi_x.max(96) as f32;
    let scale = dpi / 96.0;
    let margin = (MARGIN * scale).round() as i32;
    let work = info.rcWork;
    let mon = info.rcMonitor;

    let w = (WIDTH * scale).ceil() as i32;
    let x = (cursor.x - w / 2).clamp(work.left + margin, (work.right - w - margin).max(work.left));
    let taskbar_on_top = work.top > mon.top && cursor.y < work.top + (work.bottom - work.top) / 2;
    let edge = if taskbar_on_top {
        Edge::Top(work.top + margin)
    } else {
        Edge::Bottom(work.bottom - margin)
    };

    let ui = UiState::default();
    let lay = layout(&model, &ui);
    let mut panel = Panel {
        hwnd: HWND::default(),
        owner,
        action_msg,
        model,
        ui,
        layout: lay,
        caret_on: false,
        hover: None,
        pressed: None,
        tracking: false,
        dpi,
        available_height: (work.bottom - work.top - 2 * margin) as f32 / scale,
        x,
        edge,
        use_region: false,
        gfx: None,
    };
    let (x, y, w, h) = panel.bounds();

    let hwnd = unsafe {
        let instance = GetModuleHandleW(None)?;
        CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
            CLASS,
            w!("Clipee"),
            WS_POPUP,
            x,
            y,
            w,
            h,
            None,
            None,
            Some(instance.into()),
            None,
        )?
    };
    panel.hwnd = hwnd;
    unsafe {
        let round = DWMWCP_ROUND;
        panel.use_region = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            &round as *const DWM_WINDOW_CORNER_PREFERENCE as *const _,
            std::mem::size_of::<DWM_WINDOW_CORNER_PREFERENCE>() as u32,
        )
        .is_err();
        // COLORREF is 0x00BBGGRR.
        let border =
            COLORREF(((BORDER & 0xFF) << 16) | (BORDER & 0xFF00) | ((BORDER >> 16) & 0xFF));
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_BORDER_COLOR,
            &border as *const COLORREF as *const _,
            std::mem::size_of::<COLORREF>() as u32,
        );
    }
    if panel.use_region {
        apply_region(hwnd, w, h, scale);
    }
    match Gfx::new(hwnd, dpi, w as u32, h as u32) {
        Ok(gfx) => panel.gfx = Some(gfx),
        Err(e) => {
            unsafe {
                let _ = DestroyWindow(hwnd);
            }
            return Err(e);
        }
    }
    PANEL.with(|p| *p.borrow_mut() = Some(panel));
    unsafe {
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
    }
    Ok(())
}

fn apply_region(hwnd: HWND, w: i32, h: i32, scale: f32) {
    let r = (16.0 * scale).round() as i32;
    unsafe {
        let rgn = CreateRoundRectRgn(0, 0, w + 1, h + 1, r, r);
        // The window owns the region after this call.
        SetWindowRgn(hwnd, Some(rgn), true);
    }
}

/// Fit the window to the current layout, keeping it pinned to the taskbar side.
fn resize(hwnd: HWND) {
    let Some((x, y, w, h, scale, region)) = PANEL.with(|p| {
        let guard = p.try_borrow().ok()?;
        let panel = guard.as_ref()?;
        let (x, y, w, h) = panel.bounds();
        Some((x, y, w, h, panel.scale(), panel.use_region))
    }) else {
        return;
    };
    unsafe {
        let _ = SetWindowPos(hwnd, None, x, y, w, h, SWP_NOZORDER | SWP_NOACTIVATE);
    }
    if region {
        apply_region(hwnd, w, h, scale);
    }
    PANEL.with(|p| {
        if let Ok(mut guard) = p.try_borrow_mut()
            && let Some(gfx) = guard.as_mut().and_then(|p| p.gfx.as_mut())
        {
            let _ = unsafe {
                gfx.target.Resize(&D2D_SIZE_U {
                    width: w as u32,
                    height: h as u32,
                })
            };
        }
    });
    unsafe {
        let _ = InvalidateRect(Some(hwnd), None, false);
    }
}

// ---------------------------------------------------------------------------------------
// Drawing

struct Fonts {
    clock: IDWriteTextFormat,
    body: IDWriteTextFormat,
    body_strong: IDWriteTextFormat,
    value: IDWriteTextFormat,
    small: IDWriteTextFormat,
    small_strong: IDWriteTextFormat,
    segment: IDWriteTextFormat,
    segment_strong: IDWriteTextFormat,
    notice: IDWriteTextFormat,
    glyph: IDWriteTextFormat,
    glyph_small: IDWriteTextFormat,
}

struct Gfx {
    _factory: ID2D1Factory,
    target: ID2D1HwndRenderTarget,
    brush: ID2D1SolidColorBrush,
    dwrite: IDWriteFactory,
    fonts: Fonts,
    logo: ID2D1Bitmap,
}

fn has_family(collection: &IDWriteFontCollection, name: PCWSTR) -> bool {
    let (mut index, mut exists) = (0u32, BOOL(0));
    unsafe { collection.FindFamilyName(name, &mut index, &mut exists) }.is_ok() && exists.as_bool()
}

fn text_format(
    dwrite: &IDWriteFactory,
    family: PCWSTR,
    size: f32,
    weight: DWRITE_FONT_WEIGHT,
    align: DWRITE_TEXT_ALIGNMENT,
    wrap: bool,
) -> windows::core::Result<IDWriteTextFormat> {
    unsafe {
        let f = dwrite.CreateTextFormat(
            family,
            None,
            weight,
            DWRITE_FONT_STYLE_NORMAL,
            DWRITE_FONT_STRETCH_NORMAL,
            size,
            w!("en-us"),
        )?;
        f.SetTextAlignment(align)?;
        f.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
        if wrap {
            f.SetWordWrapping(DWRITE_WORD_WRAPPING_WRAP)?;
        } else {
            f.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
            let sign = dwrite.CreateEllipsisTrimmingSign(&f)?;
            let trimming = DWRITE_TRIMMING {
                granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                delimiter: 0,
                delimiterCount: 0,
            };
            f.SetTrimming(&trimming, &sign)?;
        }
        Ok(f)
    }
}

impl Gfx {
    fn new(hwnd: HWND, dpi: f32, w: u32, h: u32) -> windows::core::Result<Gfx> {
        unsafe {
            let factory: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let target = factory.CreateHwndRenderTarget(
                &D2D1_RENDER_TARGET_PROPERTIES {
                    r#type: D2D1_RENDER_TARGET_TYPE_DEFAULT,
                    pixelFormat: D2D1_PIXEL_FORMAT {
                        format: DXGI_FORMAT_UNKNOWN,
                        alphaMode: D2D1_ALPHA_MODE_UNKNOWN,
                    },
                    dpiX: dpi,
                    dpiY: dpi,
                    usage: D2D1_RENDER_TARGET_USAGE_NONE,
                    minLevel: D2D1_FEATURE_LEVEL_DEFAULT,
                },
                &D2D1_HWND_RENDER_TARGET_PROPERTIES {
                    hwnd,
                    pixelSize: D2D_SIZE_U {
                        width: w,
                        height: h,
                    },
                    presentOptions: D2D1_PRESENT_OPTIONS_NONE,
                },
            )?;
            let brush = target.CreateSolidColorBrush(&color(TEXT), None)?;
            let dwrite: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;

            let mut collection = None;
            dwrite.GetSystemFontCollection(&mut collection, false)?;
            let (text_family, icon_family) = match &collection {
                Some(c) => (
                    if has_family(c, w!("Segoe UI Variable Text")) {
                        w!("Segoe UI Variable Text")
                    } else {
                        w!("Segoe UI")
                    },
                    if has_family(c, w!("Segoe Fluent Icons")) {
                        w!("Segoe Fluent Icons")
                    } else {
                        w!("Segoe MDL2 Assets")
                    },
                ),
                None => (w!("Segoe UI"), w!("Segoe MDL2 Assets")),
            };
            let tf = |size, weight, align, wrap| {
                text_format(&dwrite, text_family, size, weight, align, wrap)
            };
            let (n, sb) = (DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_WEIGHT_SEMI_BOLD);
            let (lead, center, trail) = (
                DWRITE_TEXT_ALIGNMENT_LEADING,
                DWRITE_TEXT_ALIGNMENT_CENTER,
                DWRITE_TEXT_ALIGNMENT_TRAILING,
            );
            let fonts = Fonts {
                clock: tf(29.0, sb, lead, false)?,
                body: tf(13.0, n, lead, false)?,
                body_strong: tf(14.0, sb, lead, false)?,
                value: tf(12.5, n, trail, false)?,
                small: tf(12.0, n, lead, false)?,
                small_strong: tf(11.5, sb, lead, false)?,
                segment: tf(12.0, n, center, false)?,
                segment_strong: tf(12.0, sb, center, false)?,
                notice: tf(12.0, n, lead, true)?,
                glyph: text_format(&dwrite, icon_family, 15.0, n, center, false)?,
                glyph_small: text_format(&dwrite, icon_family, 10.0, n, center, false)?,
            };

            let pixels: &[u8; 276 * 72 * 4] =
                include_bytes!(concat!(env!("OUT_DIR"), "/header.bgra"));
            let logo = target.CreateBitmap(
                D2D_SIZE_U {
                    width: 276,
                    height: 72,
                },
                Some(pixels.as_ptr() as *const _),
                276 * 4,
                &D2D1_BITMAP_PROPERTIES {
                    pixelFormat: D2D1_PIXEL_FORMAT {
                        format: DXGI_FORMAT_B8G8R8A8_UNORM,
                        alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                    },
                    dpiX: dpi,
                    dpiY: dpi,
                },
            )?;

            Ok(Gfx {
                _factory: factory,
                target,
                brush,
                dwrite,
                fonts,
                logo,
            })
        }
    }

    fn fill(&self, r: Rect, radius: f32, c: Rgba) {
        unsafe {
            self.brush.SetColor(&color(c));
            self.target.FillRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: d2d(r),
                    radiusX: radius,
                    radiusY: radius,
                },
                &self.brush,
            );
        }
    }

    fn text(&self, s: &str, format: &IDWriteTextFormat, r: Rect, c: Rgba) {
        let wide: Vec<u16> = s.encode_utf16().collect();
        unsafe {
            self.brush.SetColor(&color(c));
            self.target.DrawText(
                &wide,
                format,
                &d2d(r),
                &self.brush,
                D2D1_DRAW_TEXT_OPTIONS_CLIP,
                DWRITE_MEASURING_MODE_NATURAL,
            );
        }
    }

    fn text_width(&self, s: &str, format: &IDWriteTextFormat) -> f32 {
        let wide: Vec<u16> = s.encode_utf16().collect();
        unsafe {
            let Ok(l) = self.dwrite.CreateTextLayout(&wide, format, 1000.0, 100.0) else {
                return 0.0;
            };
            let mut m = DWRITE_TEXT_METRICS::default();
            if l.GetMetrics(&mut m).is_err() {
                return 0.0;
            }
            m.widthIncludingTrailingWhitespace
        }
    }

    fn draw(&self, panel: &Panel) {
        unsafe {
            self.target.Clear(Some(&color(BG)));
        }
        let dragging = panel.ui.volume.is_some();
        for (i, item) in panel.layout.items.iter().enumerate() {
            let hover = panel.hover == Some(i)
                || (dragging && matches!(item.element, Element::Slider { .. }));
            self.draw_item(item, hover, panel.pressed == Some(i), panel.caret_on);
        }
    }

    fn draw_logo(&self, rect: Rect) {
        unsafe {
            self.target.DrawBitmap(
                &self.logo,
                Some(&d2d(rect)),
                1.0,
                D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                None,
            );
        }
    }

    fn draw_label(&self, rect: Rect, icon: Icon, label: &str) {
        self.text(
            glyph(icon),
            &self.fonts.glyph,
            Rect::new(rect.x, rect.y, 16.0, rect.h),
            MUTED,
        );
        self.text(
            label,
            &self.fonts.body,
            Rect::new(rect.x + 25.0, rect.y, LABEL_W - 29.0, rect.h),
            TEXT,
        );
    }

    fn draw_ruler(&self, rect: Rect, active: bool) {
        let right = rect.right() - 4.0;
        let center = rect.y + rect.h / 2.0 + 3.0;
        let accent = if active { BRAND_LIGHT } else { FAINT };
        for tick in 0..=40 {
            let height = if tick == 40 {
                36.0
            } else if tick % 5 == 0 {
                26.0
            } else {
                13.0
            };
            let left = right - (40 - tick) as f32 * 4.25;
            let shade = with_alpha(accent, 0.14 + tick as f32 * 0.0215);
            self.fill(
                Rect::new(left - 0.75, center - height / 2.0, 1.5, height),
                0.0,
                shade,
            );
        }
        for step in 0..4 {
            let half = 4.0 - step as f32;
            self.fill(
                Rect::new(right - half, center - 19.0 + step as f32, half * 2.0, 1.0),
                0.0,
                accent,
            );
        }
    }

    fn draw_keys(&self, rect: Rect, hint: &str, color: Rgba) {
        let mut right = rect.right() - 12.0;
        let keys = hint.split('+').map(str::trim);
        let font = &self.fonts.small_strong;
        let available = rect.w - 128.0;
        let width = keys
            .clone()
            .map(|key| self.text_width(key, font) + 14.0)
            .sum::<f32>();
        if width > available {
            self.text(
                hint,
                &self.fonts.value,
                Rect::new(right - available, rect.y, available, rect.h),
                color,
            );
            return;
        }
        for key in keys.rev() {
            let width = self.text_width(key, font).ceil() + 10.0;
            let chip = Rect::new(right - width, rect.y + 12.0, width, 21.0);
            self.fill(chip, 4.0, with_alpha(INK, 0.13));
            self.text(
                key,
                font,
                Rect::new(chip.x + 5.0, chip.y, width - 8.0, chip.h),
                color,
            );
            right = chip.x - 3.0;
        }
    }

    fn draw_item(&self, item: &Item, hover: bool, pressed: bool, caret_on: bool) {
        let r = item.rect;
        let f = &self.fonts;
        match &item.element {
            Element::Header { status, health } => {
                self.draw_logo(Rect::new(r.x - 1.0, r.y + 15.0, 87.4, 22.8));
                let width = self.text_width(status, &f.value).ceil().min(r.w - 112.0);
                self.fill(
                    Rect::new(r.right() - width - 14.0, r.y + 23.5, 7.0, 7.0),
                    3.5,
                    health_color(*health),
                );
                self.text(
                    status,
                    &f.value,
                    Rect::new(r.right() - width - 1.0, r.y, width + 1.0, r.h),
                    TEXT,
                );
            }
            Element::Notice { text, health } => {
                let c = health_color(*health);
                self.fill(r, 8.0, with_alpha(c, 0.10));
                self.fill(Rect::new(r.x, r.y + 8.0, 3.0, r.h - 16.0), 1.5, c);
                self.text(
                    text,
                    &f.notice,
                    Rect::new(r.x + 12.0, r.y + 4.0, r.w - 20.0, r.h - 8.0),
                    TEXT,
                );
            }
            Element::SaveButton { label, hint } => {
                let enabled = item.action.is_some();
                let bg = if !enabled {
                    TRACK
                } else if pressed {
                    BRAND_PRESSED
                } else if hover {
                    BRAND_HOVER
                } else {
                    BRAND
                };
                let fg = if enabled { INK } else { MUTED };
                self.fill(r, 8.0, bg);
                self.text(
                    GLYPH_SAVE,
                    &f.glyph,
                    Rect::new(r.x + 10.0, r.y, 22.0, r.h),
                    fg,
                );
                self.text(
                    label,
                    &f.body_strong,
                    Rect::new(r.x + 39.0, r.y, 75.0, r.h),
                    fg,
                );
                if let Some(hint) = hint {
                    self.draw_keys(r, hint, fg);
                }
            }
            Element::Divider => self.fill(r, 0.0, DIVIDER),
            Element::Label { icon, text } => self.draw_label(r, *icon, text),
            Element::Track => self.fill(r, 7.0, TRACK),
            Element::Segment { text, selected } => {
                let (font, fg) = if *selected {
                    self.fill(r, 5.0, SELECTED);
                    (&f.segment_strong, TEXT)
                } else {
                    if hover {
                        self.fill(r, 5.0, if pressed { PRESSED } else { HOVER });
                    }
                    (&f.segment, if hover { TEXT } else { MUTED })
                };
                self.text(text, font, r, fg);
            }
            Element::Input {
                text,
                stopped,
                editing,
                all_selected,
                error,
                hint,
            } => {
                self.text(
                    "Clip length",
                    &f.small,
                    Rect::new(r.x, r.y + 10.0, r.w, 17.0),
                    MUTED,
                );
                if !editing {
                    let width = self.text_width(text, &f.clock);
                    self.text(text, &f.clock, Rect::new(r.x, r.y + 24.0, 90.0, 40.0), TEXT);
                    self.text(
                        GLYPH_EDIT,
                        &f.glyph_small,
                        Rect::new(r.x + width + 6.0, r.y + 28.0, 16.0, 36.0),
                        if hover { BRAND_LIGHT } else { MUTED },
                    );
                    self.draw_ruler(r, !stopped);
                    return;
                }
                let field = Rect::new(r.x, r.y + 30.0, r.w, 34.0);
                let ring = if *error { RED } else { BRAND_LIGHT };
                self.fill(field, 7.0, ring);
                self.fill(
                    Rect::new(field.x + 1.5, field.y + 1.5, field.w - 3.0, field.h - 3.0),
                    5.5,
                    TRACK,
                );
                let text_x = field.x + 10.0;
                let width = field.w - 115.0;
                let tw = self.text_width(text, &f.body).min(width);
                if *all_selected && !text.is_empty() {
                    self.fill(
                        Rect::new(text_x - 1.0, field.y + 6.0, tw + 2.0, 22.0),
                        3.0,
                        with_alpha(BRAND, 0.36),
                    );
                }
                self.text(
                    text,
                    &f.body,
                    Rect::new(text_x, field.y, width, field.h),
                    TEXT,
                );
                if !*all_selected && caret_on {
                    self.fill(
                        Rect::new(text_x + tw + 1.0, field.y + 7.0, 1.5, 20.0),
                        0.0,
                        TEXT,
                    );
                }
                self.text(
                    hint,
                    &f.value,
                    Rect::new(field.right() - 98.0, field.y, 88.0, field.h),
                    if *error { RED } else { MUTED },
                );
            }
            Element::Slider {
                value,
                max,
                enabled,
            } => {
                let (x0, x1) = slider_track(r);
                let cy = r.y + r.h / 2.0;
                let at = |v: u32| x0 + (x1 - x0) * v as f32 / (*max).max(1) as f32;
                let tx = at(*value);
                let accent = if *enabled { BRAND_LIGHT } else { FAINT };
                self.fill(Rect::new(x0, cy - 2.0, x1 - x0, 4.0), 2.0, TRACK);
                self.fill(Rect::new(x0, cy - 2.0, tx - x0, 4.0), 2.0, accent);
                let radius = if *enabled && hover { 7.0 } else { 6.0 };
                self.fill(Rect::new(tx - 8.0, cy - 8.0, 16.0, 16.0), 8.0, BG);
                self.fill(
                    Rect::new(tx - radius, cy - radius, radius * 2.0, radius * 2.0),
                    radius,
                    accent,
                );
                self.text(
                    &format!("{value}%"),
                    &f.value,
                    Rect::new(x1 + 9.0, r.y, r.right() - x1 - 9.0, r.h),
                    if *enabled { MUTED } else { FAINT },
                );
            }
            Element::Row {
                icon,
                label,
                value,
                chevron,
            } => {
                if hover {
                    self.fill(
                        Rect::new(r.x - 7.0, r.y, r.w + 14.0, r.h),
                        8.0,
                        if pressed { PRESSED } else { HOVER },
                    );
                }
                self.draw_label(r, *icon, label);
                self.text(
                    value,
                    &f.value,
                    Rect::new(r.x + LABEL_W, r.y, r.w - LABEL_W - 21.0, r.h),
                    MUTED,
                );
                let arrow = match chevron {
                    Chevron::Right => GLYPH_CHEVRON_RIGHT,
                    Chevron::Down => GLYPH_CHEVRON_DOWN,
                    Chevron::Up => GLYPH_CHEVRON_UP,
                };
                self.text(
                    arrow,
                    &f.glyph_small,
                    Rect::new(r.right() - 14.0, r.y, 14.0, r.h),
                    MUTED,
                );
            }
            Element::Choice { text, selected } => {
                if hover {
                    self.fill(r, 8.0, if pressed { PRESSED } else { HOVER });
                }
                if *selected {
                    self.text(
                        GLYPH_CHECK,
                        &f.glyph_small,
                        Rect::new(r.x + 8.0, r.y, 20.0, r.h),
                        BRAND_LIGHT,
                    );
                }
                self.text(
                    text,
                    &f.body,
                    Rect::new(r.x + 32.0, r.y, r.w - 40.0, r.h),
                    if *selected { TEXT } else { MUTED },
                );
            }
            Element::FooterButton { text, icon, danger } => {
                if hover {
                    let bg = if *danger {
                        with_alpha(RED, if pressed { 0.2 } else { 0.12 })
                    } else if pressed {
                        PRESSED
                    } else {
                        HOVER
                    };
                    self.fill(r, 8.0, bg);
                }
                let fg = if hover && *danger {
                    RED
                } else if *danger {
                    MUTED
                } else {
                    TEXT
                };
                let font = if *danger { &f.small } else { &f.small_strong };
                let width = self.text_width(text, font).ceil();
                let left = if *danger {
                    r.right() - width - 24.0
                } else {
                    r.x
                };
                self.text(glyph(*icon), &f.glyph, Rect::new(left, r.y, 16.0, r.h), fg);
                self.text(
                    text,
                    font,
                    Rect::new(left + 24.0, r.y, width + 2.0, r.h),
                    fg,
                );
            }
        }
    }
}

fn color(c: Rgba) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: c.0,
        g: c.1,
        b: c.2,
        a: c.3,
    }
}

fn d2d(r: Rect) -> D2D_RECT_F {
    D2D_RECT_F {
        left: r.x,
        top: r.y,
        right: r.right(),
        bottom: r.bottom(),
    }
}

// ---------------------------------------------------------------------------------------
// Window procedure

fn paint(hwnd: HWND) {
    let mut ps = PAINTSTRUCT::default();
    unsafe {
        BeginPaint(hwnd, &mut ps);
    }
    let lost = PANEL.with(|p| {
        let Ok(mut guard) = p.try_borrow_mut() else {
            return false;
        };
        let Some(panel) = guard.as_mut() else {
            return false;
        };
        if panel.gfx.is_none() {
            let (_, _, w, h) = panel.bounds();
            panel.gfx = Gfx::new(hwnd, panel.dpi, w as u32, h as u32).ok();
        }
        let Some(gfx) = &panel.gfx else {
            return false;
        };
        unsafe {
            gfx.target.BeginDraw();
            gfx.draw(panel);
            match gfx.target.EndDraw(None, None) {
                Err(e) if e.code() == D2DERR_RECREATE_TARGET => {
                    panel.gfx = None;
                    true
                }
                _ => false,
            }
        }
    });
    unsafe {
        let _ = EndPaint(hwnd, &ps);
        if lost {
            let _ = InvalidateRect(Some(hwnd), None, false);
        }
    }
}

/// Mouse position in DIPs from a mouse message.
fn mouse_dip(lparam: LPARAM, scale: f32) -> (f32, f32) {
    let x = (lparam.0 & 0xFFFF) as i16 as f32;
    let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
    (x / scale, y / scale)
}

fn invalidate(hwnd: HWND) {
    unsafe {
        let _ = InvalidateRect(Some(hwnd), None, false);
    }
}

/// Run `f` on the open panel. `None` if it's closed or busy (a re-entrant message).
fn with_panel<R>(f: impl FnOnce(&mut Panel) -> R) -> Option<R> {
    PANEL.with(|p| {
        let mut guard = p.try_borrow_mut().ok()?;
        guard.as_mut().map(f)
    })
}

fn on_mouse_move(hwnd: HWND, lparam: LPARAM) {
    let Some((changed, start_tracking)) = with_panel(|panel| {
        let (x, y) = mouse_dip(lparam, panel.scale());
        if panel.ui.volume.is_some() {
            if let Some(i) = panel.slider() {
                let r = panel.layout.items[i].rect;
                panel.ui.volume = Some(slider_value(r, x, MAX_MIC_VOLUME, VOLUME_STEP));
                panel.relayout();
            }
            return (true, false);
        }
        let hover = panel.layout.hit(x, y);
        let changed = hover != panel.hover;
        panel.hover = hover;
        let start = !panel.tracking;
        panel.tracking = true;
        (changed, start)
    }) else {
        return;
    };
    if start_tracking {
        let mut tme = TRACKMOUSEEVENT {
            cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
            dwFlags: TME_LEAVE,
            hwndTrack: hwnd,
            dwHoverTime: 0,
        };
        unsafe {
            let _ = TrackMouseEvent(&mut tme);
        }
    }
    if changed {
        invalidate(hwnd);
    }
}

fn on_mouse_down(hwnd: HWND, lparam: LPARAM) {
    let drag = with_panel(|panel| {
        let (x, y) = mouse_dip(lparam, panel.scale());
        let mut hit = panel.layout.hit(x, y);
        let on_input =
            hit.is_some_and(|i| matches!(panel.layout.items[i].element, Element::Input { .. }));
        // Clicking anywhere but the box finishes typing, keeping a valid value.
        if panel.ui.clip_edit.is_some() && !on_input {
            if let Some(action) = panel.finish_edit(false) {
                panel.post(action);
            }
            hit = panel.layout.hit(x, y);
        }
        if let Some(i) = hit
            && let Element::Slider { enabled: true, .. } = panel.layout.items[i].element
        {
            let r = panel.layout.items[i].rect;
            panel.ui.volume = Some(slider_value(r, x, MAX_MIC_VOLUME, VOLUME_STEP));
            panel.relayout();
            panel.pressed = None;
            return true;
        }
        panel.pressed = hit;
        false
    });
    if drag == Some(true) {
        unsafe {
            SetCapture(hwnd);
        }
    }
    invalidate(hwnd);
}

/// Finish a slider drag and apply the value.
fn end_drag() {
    with_panel(|panel| {
        let Some(volume) = panel.ui.volume.take() else {
            return;
        };
        let changed = volume != panel.model.mic_volume;
        panel.model.mic_volume = volume;
        panel.relayout();
        if changed {
            panel.post(Action::MicVolume(volume));
        }
        invalidate(panel.hwnd);
    });
}

fn on_mouse_up(hwnd: HWND, lparam: LPARAM) {
    if with_panel(|panel| panel.ui.volume.is_some()) == Some(true) {
        end_drag();
        unsafe {
            let _ = ReleaseCapture();
        }
        return;
    }
    on_click(hwnd, lparam);
}

fn on_click(hwnd: HWND, lparam: LPARAM) {
    let picked = with_panel(|panel| {
        let (x, y) = mouse_dip(lparam, panel.scale());
        let hit = panel.layout.hit(x, y);
        let pressed = panel.pressed.take();
        if hit.is_none() || hit != pressed {
            return None;
        }
        let action = panel.layout.items[hit?].action?;
        match action {
            Action::Toggle(section) => {
                panel.ui.expanded = if panel.ui.expanded == Some(section) {
                    None
                } else {
                    Some(section)
                };
                panel.relayout();
                panel.hover = panel.layout.hit(x, y);
            }
            Action::EditClipLen => panel.start_edit(),
            _ => {}
        }
        Some(action)
    })
    .flatten();
    invalidate(hwnd);
    match picked {
        Some(Action::Toggle(_)) => resize(hwnd),
        Some(Action::EditClipLen) | None => {}
        Some(action) => {
            let closes = action.closes_panel();
            with_panel(|panel| panel.post(action));
            if closes {
                close();
            }
        }
    }
}

/// Typing in the clip length box. Returns false if the key wasn't for the box.
fn on_char(hwnd: HWND, c: u32) -> bool {
    let handled = with_panel(|panel| {
        let edit = panel.ui.clip_edit.as_mut()?;
        match c {
            0x0D => {
                // Enter
                if let Some(action) = panel.finish_edit(true) {
                    panel.post(action);
                }
                return Some(());
            }
            0x08 => edit.backspace(),
            0x01 => edit.select_all(), // Ctrl+A
            0x7F => {
                // Ctrl+Backspace clears the box.
                edit.select_all();
                edit.backspace();
            }
            0x1B => {} // Esc is handled on key down.
            c => edit.type_char(char::from_u32(c)?),
        }
        panel.caret_on = true;
        panel.relayout();
        Some(())
    })
    .flatten()
    .is_some();
    if handled {
        invalidate(hwnd);
    }
    handled
}

fn on_escape() {
    let was_editing = with_panel(|panel| {
        if panel.ui.clip_edit.take().is_some() {
            unsafe {
                let _ = KillTimer(Some(panel.hwnd), CARET_TIMER);
            }
            panel.relayout();
            invalidate(panel.hwnd);
            true
        } else {
            false
        }
    });
    if was_editing != Some(true) {
        close();
    }
}

fn on_wheel(hwnd: HWND, wparam: WPARAM, lparam: LPARAM) {
    let mut pt = POINT {
        x: (lparam.0 & 0xFFFF) as i16 as i32,
        y: ((lparam.0 >> 16) & 0xFFFF) as i16 as i32,
    };
    unsafe {
        let _ = ScreenToClient(hwnd, &mut pt);
    }
    let notches = ((wparam.0 >> 16) & 0xFFFF) as i16 as i32 / WHEEL_DELTA as i32;
    if notches == 0 {
        return;
    }
    with_panel(|panel| {
        let i = panel.slider()?;
        let scale = panel.scale();
        if !panel.layout.items[i]
            .rect
            .contains(pt.x as f32 / scale, pt.y as f32 / scale)
        {
            return None;
        }
        let v = (panel.model.mic_volume as i32 + notches * VOLUME_STEP as i32)
            .clamp(0, MAX_MIC_VOLUME as i32) as u32;
        if v != panel.model.mic_volume {
            panel.model.mic_volume = v;
            panel.relayout();
            panel.post(Action::MicVolume(v));
            invalidate(hwnd);
        }
        Some(())
    });
}

extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_PAINT => {
            paint(hwnd);
            LRESULT(0)
        }
        WM_ERASEBKGND => LRESULT(1),
        WM_MOUSEMOVE => {
            on_mouse_move(hwnd, lparam);
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            with_panel(|panel| {
                panel.tracking = false;
                panel.hover = None;
                panel.pressed = None;
            });
            invalidate(hwnd);
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            on_mouse_down(hwnd, lparam);
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            on_mouse_up(hwnd, lparam);
            LRESULT(0)
        }
        WM_CAPTURECHANGED => {
            end_drag();
            LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            on_wheel(hwnd, wparam, lparam);
            LRESULT(0)
        }
        WM_CHAR if on_char(hwnd, wparam.0 as u32) => LRESULT(0),
        WM_KEYDOWN if wparam.0 == VK_ESCAPE.0 as usize => {
            on_escape();
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == CARET_TIMER => {
            with_panel(|panel| panel.caret_on = !panel.caret_on);
            invalidate(hwnd);
            LRESULT(0)
        }
        WM_ACTIVATE if (wparam.0 & 0xFFFF) as u32 == WA_INACTIVE => {
            // Clicking anywhere else closes the panel, like any flyout. A valid clip
            // length that was being typed still counts.
            with_panel(|panel| {
                if let Some(action) = panel.finish_edit(false) {
                    panel.post(action);
                }
            });
            unsafe {
                let _ = PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
            }
            LRESULT(0)
        }
        WM_CLOSE => {
            unsafe {
                let _ = DestroyWindow(hwnd);
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            unsafe {
                let _ = KillTimer(Some(hwnd), CARET_TIMER);
            }
            PANEL.with(|p| {
                if let Ok(mut guard) = p.try_borrow_mut()
                    && guard.as_ref().is_some_and(|panel| panel.hwnd == hwnd)
                {
                    *guard = None;
                }
            });
            CLOSED_AT.with(|c| c.set(Some(Instant::now())));
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}
