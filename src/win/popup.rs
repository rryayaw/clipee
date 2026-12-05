//! "Press the new hotkey" window. Reports the result to the main window by message.

use crate::core::hotkey::Hotkey;
use crate::win::util::wide;
use std::cell::RefCell;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, COLOR_WINDOW, DT_CENTER, DT_WORDBREAK, DrawTextW, EndPaint, FillRect,
    GetSysColorBrush, HBRUSH, InvalidateRect, PAINTSTRUCT, SetBkMode, TRANSPARENT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, SetFocus, VK_CONTROL, VK_ESCAPE, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT,
};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCWSTR, w};

thread_local! {
    static STATE: RefCell<PopupState> = RefCell::new(PopupState::default());
}

#[derive(Default)]
struct PopupState {
    owner: Option<HWND>,
    done_msg: u32,
    set_msg: u32,
    text: String,
    closing: bool,
}

const CLASS: PCWSTR = w!("ClipeeHotkeyPopup");

pub fn register_class() {
    unsafe {
        let instance = GetModuleHandleW(None).unwrap_or_default();
        let wc = WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: instance.into(),
            lpszClassName: CLASS,
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            hbrBackground: HBRUSH((COLOR_WINDOW.0 + 1) as isize as *mut _),
            ..Default::default()
        };
        RegisterClassW(&wc);
    }
}

fn prompt(current: &str) -> String {
    format!("Press the new clip hotkey.\n\nCurrent: {current}\nEsc cancels.")
}

/// Open the popup. `set_msg` is posted with `wparam = vk | modifiers << 16` when the user
/// presses a valid combination; `done_msg` is posted when the popup closes either way.
pub fn open(owner: HWND, current: &str, set_msg: u32, done_msg: u32) -> Option<HWND> {
    STATE.with(|s| {
        *s.borrow_mut() = PopupState {
            owner: Some(owner),
            done_msg,
            set_msg,
            text: prompt(current),
            closing: false,
        };
    });
    unsafe {
        let instance = GetModuleHandleW(None).unwrap_or_default();
        let (w, h) = (380, 170);
        let x = (GetSystemMetrics(SM_CXSCREEN) - w) / 2;
        let y = (GetSystemMetrics(SM_CYSCREEN) - h) / 2;
        let title = wide("Clipee \u{2014} change hotkey");
        let hwnd = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
            CLASS,
            PCWSTR(title.as_ptr()),
            WS_POPUP | WS_CAPTION | WS_SYSMENU | WS_VISIBLE,
            x,
            y,
            w,
            h,
            None,
            None,
            Some(instance.into()),
            None,
        )
        .ok()?;
        let _ = SetForegroundWindow(hwnd);
        let _ = SetFocus(Some(hwnd));
        Some(hwnd)
    }
}

/// Destroy the popup once, even if deactivation arrives while it is closing.
fn close(hwnd: HWND) {
    let first = STATE.with(|s| !std::mem::replace(&mut s.borrow_mut().closing, true));
    if first {
        unsafe {
            let _ = DestroyWindow(hwnd);
        }
    }
}

fn is_modifier(vk: u16) -> bool {
    matches!(vk, 0x10 | 0x11 | 0x12 | 0x5B | 0x5C | 0xA0..=0xA5)
}

fn down(vk: u16) -> bool {
    unsafe { GetKeyState(vk as i32) < 0 }
}

extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_KEYDOWN | WM_SYSKEYDOWN => {
                let vk = wparam.0 as u16;
                if is_modifier(vk) {
                    return LRESULT(0);
                }
                let ctrl = down(VK_CONTROL.0);
                let alt = down(VK_MENU.0);
                let shift = down(VK_SHIFT.0);
                let win = down(VK_LWIN.0) || down(VK_RWIN.0);
                if vk == VK_ESCAPE.0 && !(ctrl || alt || shift || win) {
                    close(hwnd);
                    return LRESULT(0);
                }
                match Hotkey::from_parts(ctrl, alt, shift, win, vk) {
                    Ok(hk) => {
                        let (owner, set_msg) = STATE.with(|s| {
                            let s = s.borrow();
                            (s.owner, s.set_msg)
                        });
                        let packed = hk.vk as usize | (hk.modifiers() as usize) << 16;
                        let _ = PostMessageW(owner, set_msg, WPARAM(packed), LPARAM(0));
                        close(hwnd);
                    }
                    Err(e) => {
                        STATE.with(|s| {
                            s.borrow_mut().text =
                                format!("{e}.\n\nTry another combination, or Esc to cancel.")
                        });
                        let _ = InvalidateRect(Some(hwnd), None, true);
                    }
                }
                LRESULT(0)
            }
            // Swallow Alt/F10 menu activation so Alt combos reach WM_SYSKEYDOWN.
            WM_SYSCHAR | WM_SYSKEYUP | WM_CHAR => LRESULT(0),
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let hdc = BeginPaint(hwnd, &mut ps);
                let mut rc = RECT::default();
                let _ = GetClientRect(hwnd, &mut rc);
                FillRect(hdc, &rc, GetSysColorBrush(COLOR_WINDOW));
                SetBkMode(hdc, TRANSPARENT);
                rc.top += 18;
                rc.left += 12;
                rc.right -= 12;
                let mut text: Vec<u16> = STATE.with(|s| s.borrow().text.encode_utf16().collect());
                DrawTextW(hdc, &mut text, &mut rc, DT_CENTER | DT_WORDBREAK);
                let _ = EndPaint(hwnd, &ps);
                LRESULT(0)
            }
            WM_ACTIVATE if (wparam.0 & 0xFFFF) == 0 => {
                // Clicked away: treat as cancel so the old hotkey comes back.
                close(hwnd);
                LRESULT(0)
            }
            WM_CLOSE => {
                close(hwnd);
                LRESULT(0)
            }
            WM_DESTROY => {
                let (owner, done_msg) = STATE.with(|s| {
                    let s = s.borrow();
                    (s.owner, s.done_msg)
                });
                let _ = PostMessageW(owner, done_msg, WPARAM(0), LPARAM(0));
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }
}
