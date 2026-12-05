//! Main thread: hidden window, tray menu, global hotkey, and the worker threads.

use crate::core::config::{CLIP_PRESETS, Config, MIC_VOLUME_PRESETS, Mode};
use crate::core::export::export_clip;
use crate::core::hotkey::Hotkey;
use crate::core::recorder::{ClipJob, Recorder};
use crate::core::segment::Sample;
use crate::log;
use crate::win::audio::{self, MicSettings};
use crate::win::util::{self, fmt_clip_len, fmt_duration, wide, wide_path};
use crate::win::{devices, popup, tray, video};
use anyhow::{Context, Result};
use std::cell::RefCell;
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use windows::Win32::Foundation::{
    ERROR_ALREADY_EXISTS, GetLastError, HWND, LPARAM, LRESULT, POINT, WPARAM,
};
use windows::Win32::Media::MediaFoundation::{MF_VERSION, MFSTARTUP_FULL, MFShutdown, MFStartup};
use windows::Win32::Media::{timeBeginPeriod, timeEndPeriod};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    HOT_KEY_MODIFIERS, MOD_NOREPEAT, RegisterHotKey, UnregisterHotKey,
};
use windows::Win32::UI::Shell::{
    FOS_FORCEFILESYSTEM, FOS_PICKFOLDERS, FileOpenDialog, IFileOpenDialog, IShellItem,
    SHCreateItemFromParsingName, SIGDN_FILESYSPATH, ShellExecuteW,
};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCWSTR, w};

pub const WM_TRAY: u32 = WM_APP + 1;
const WM_NOTES: u32 = WM_APP + 2;
const WM_SET_HOTKEY: u32 = WM_APP + 3;
const WM_POPUP_CLOSED: u32 = WM_APP + 4;
const HOTKEY_ID: i32 = 1;
const NIN_SELECT: u32 = WM_USER;
const NIN_KEYSELECT: u32 = WM_USER + 1;
const NIN_BALLOONUSERCLICK: u32 = WM_USER + 5;

const CMD_SAVE: u32 = 1;
const CMD_OPEN_FOLDER: u32 = 2;
const CMD_HOTKEY: u32 = 3;
const CMD_FOLDER: u32 = 4;
const CMD_QUIT: u32 = 5;
const CMD_CLIP_LEN: u32 = 100;
const CMD_MODE_HOTKEY: u32 = 200;
const CMD_MODE_CONTINUOUS: u32 = 201;
const CMD_MONITOR: u32 = 300;
const CMD_MIC_OFF: u32 = 400;
const CMD_MIC_DEFAULT: u32 = 401;
const CMD_MIC_DEVICE: u32 = 402;
const CMD_MIC_VOLUME: u32 = 500;

/// Messages for the recorder thread.
pub enum RecMsg {
    Sample(Sample),
    StreamStart { width: u32, height: u32 },
    Clip,
    SetClipSecs(u32),
    SetMode(Mode),
    SetSaveDir(PathBuf),
    Quit,
}

// ---------------------------------------------------------------------------------------
// Notifications from worker threads to the tray.

static MAIN_HWND: AtomicIsize = AtomicIsize::new(0);
static NOTES: Mutex<VecDeque<Note>> = Mutex::new(VecDeque::new());

struct Note {
    title: String,
    text: String,
    error: bool,
}

fn main_hwnd() -> Option<HWND> {
    match MAIN_HWND.load(Ordering::Relaxed) {
        0 => None,
        h => Some(HWND(h as *mut _)),
    }
}

/// Show a tray balloon (safe to call from any thread).
pub fn notify(title: &str, text: &str, error: bool) {
    if let Ok(mut q) = NOTES.lock() {
        q.push_back(Note {
            title: title.into(),
            text: text.into(),
            error,
        });
    }
    if let Some(hwnd) = main_hwnd() {
        unsafe {
            let _ = PostMessageW(Some(hwnd), WM_NOTES, WPARAM(0), LPARAM(0));
        }
    }
}

/// Pipeline health, shown in the tray tooltip and menu.
#[derive(Default)]
pub struct Status {
    inner: Mutex<StatusInner>,
}

#[derive(Default)]
struct StatusInner {
    video_error: Option<String>,
    audio_error: Option<String>,
    encoder: String,
}

impl Status {
    pub fn set_video_error(&self, err: Option<String>) {
        let mut s = self.inner.lock().unwrap();
        let newly_failed = s.video_error.is_none() && err.is_some();
        let recovered = s.video_error.is_some() && err.is_none();
        s.video_error = err.clone();
        drop(s);
        if newly_failed {
            notify(
                "Clipee can't record the screen",
                &err.unwrap_or_default(),
                true,
            );
        } else if recovered {
            notify("Clipee is recording again", "", false);
        }
    }

    pub fn set_audio_error(&self, err: Option<String>) {
        self.inner.lock().unwrap().audio_error = err;
    }

    pub fn set_encoder(&self, name: &str) {
        self.inner.lock().unwrap().encoder = name.to_string();
    }

    fn line(&self) -> String {
        let s = self.inner.lock().unwrap();
        match (&s.video_error, &s.audio_error) {
            (Some(e), _) => format!("Not recording: {e}"),
            (None, Some(_)) => "Recording (no system sound)".into(),
            (None, None) => "Recording".into(),
        }
    }
}

// ---------------------------------------------------------------------------------------
// Recorder thread: owns the rolling buffer and starts clip exports.

fn recorder_thread(rx: Receiver<RecMsg>, mut rec: Recorder, mut save_dir: PathBuf) {
    let mut exports: Vec<JoinHandle<()>> = Vec::new();
    let mut write_error_shown = false;
    for msg in rx {
        let job = match msg {
            RecMsg::Sample(s) => match rec.push(s) {
                Ok(job) => {
                    write_error_shown = false;
                    job.map(|j| (j, true))
                }
                Err(e) => {
                    if !write_error_shown {
                        write_error_shown = true;
                        log::error(&format!("buffer write failed: {e}"));
                        notify(
                            "Clipee can't write its buffer",
                            &format!("{e} (is the disk full?)"),
                            true,
                        );
                    }
                    None
                }
            },
            RecMsg::StreamStart { width, height } => {
                rec.start_stream(width, height).map(|j| (j, true))
            }
            RecMsg::Clip => match rec.clip_last() {
                Some(job) => Some((job, false)),
                None => {
                    notify(
                        "Nothing to save yet",
                        "Clipee is still starting to record.",
                        false,
                    );
                    None
                }
            },
            RecMsg::SetClipSecs(secs) => {
                rec.set_clip_secs(secs);
                None
            }
            RecMsg::SetMode(mode) => rec.set_mode(mode).map(|j| (j, true)),
            RecMsg::SetSaveDir(dir) => {
                save_dir = dir;
                None
            }
            RecMsg::Quit => {
                if let Some(job) = rec.finish() {
                    exports.push(spawn_export(job, &save_dir, true));
                }
                break;
            }
        };
        if let Some((job, automatic)) = job {
            exports.push(spawn_export(job, &save_dir, automatic));
        }
        exports.retain(|h| !h.is_finished());
    }
    for h in exports {
        let _ = h.join();
    }
    drop(rec);
}

fn spawn_export(job: ClipJob, dir: &Path, automatic: bool) -> JoinHandle<()> {
    let path = util::clip_path(dir);
    log::info(&format!(
        "saving {:.1} s clip to {}",
        job.duration_secs(),
        path.display()
    ));
    std::thread::spawn(move || {
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        match export_clip(&job, &path) {
            Ok(stats) => {
                log::info(&format!(
                    "saved {} ({} video, {} audio frames, {:.1} s)",
                    path.display(),
                    stats.video_frames,
                    stats.audio_frames,
                    stats.secs
                ));
                if !automatic {
                    notify(
                        &format!("Clip saved ({})", fmt_duration(stats.secs)),
                        &name,
                        false,
                    );
                }
            }
            Err(e) => {
                log::error(&format!("saving {} failed: {e:#}", path.display()));
                notify("Couldn't save the clip", &format!("{e:#}"), true);
            }
        }
    })
}

// ---------------------------------------------------------------------------------------
// App state, owned by the main thread.

struct Worker {
    stop: Arc<AtomicBool>,
    handle: JoinHandle<()>,
}

impl Worker {
    fn stop(self) {
        self.stop.store(true, Ordering::Relaxed);
        let _ = self.handle.join();
    }
}

struct App {
    hwnd: HWND,
    cfg: Config,
    cfg_path: PathBuf,
    rec_tx: Sender<RecMsg>,
    rec_thread: Option<JoinHandle<()>>,
    video: Option<Worker>,
    audio: Option<Worker>,
    mic: Arc<MicSettings>,
    status: Arc<Status>,
    icon: HICON,
    hotkey_registered: bool,
    popup_open: bool,
    taskbar_created: u32,
    /// Filled when the menu opens, so menu ids map back to devices.
    menu_mics: Vec<devices::Mic>,
}

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
}

/// Run `f` on the app state. Returns `None` if the state is busy (re-entrant message
/// during a modal loop) or gone.
fn with_app<R>(f: impl FnOnce(&mut App) -> R) -> Option<R> {
    APP.with(|cell| {
        let mut guard = cell.try_borrow_mut().ok()?;
        guard.as_mut().map(f)
    })
}

impl App {
    fn save_config(&self) {
        if let Err(e) = self.cfg.save(&self.cfg_path) {
            log::error(&format!("saving settings failed: {e}"));
            notify("Couldn't save settings", &e.to_string(), true);
        }
    }

    fn tooltip(&self) -> String {
        let what = match self.cfg.mode {
            Mode::Hotkey => format!(
                "{} saves last {}",
                self.cfg.hotkey,
                fmt_clip_len(self.cfg.clip_secs)
            ),
            Mode::Continuous => format!("saving every {}", fmt_clip_len(self.cfg.clip_secs)),
        };
        format!("Clipee \u{2014} {}\n{what}", self.status.line())
    }

    fn refresh_tip(&self) {
        tray::set_tip(self.hwnd, &self.tooltip());
    }

    fn start_video(&mut self) {
        if let Some(w) = self.video.take() {
            w.stop();
        }
        let stop = Arc::new(AtomicBool::new(false));
        let settings = video::VideoSettings::from_config(&self.cfg);
        let (s, tx, st) = (stop.clone(), self.rec_tx.clone(), self.status.clone());
        let handle = std::thread::Builder::new()
            .name("video".into())
            .spawn(move || video::run(settings, s, tx, st))
            .expect("spawn video thread");
        self.video = Some(Worker { stop, handle });
    }

    fn start_audio(&mut self) {
        let stop = Arc::new(AtomicBool::new(false));
        let (s, tx, st, mic) = (
            stop.clone(),
            self.rec_tx.clone(),
            self.status.clone(),
            self.mic.clone(),
        );
        let handle = std::thread::Builder::new()
            .name("audio".into())
            .spawn(move || audio::run(mic, s, tx, st))
            .expect("spawn audio thread");
        self.audio = Some(Worker { stop, handle });
    }

    fn register_hotkey(&mut self) -> bool {
        let hk = self.cfg.hotkey();
        self.hotkey_registered = try_register(self.hwnd, &hk);
        if !self.hotkey_registered {
            notify(
                "Clip hotkey unavailable",
                &format!("{hk} is used by another app. Pick another from the tray menu."),
                true,
            );
        }
        self.hotkey_registered
    }

    fn unregister_hotkey(&mut self) {
        if self.hotkey_registered {
            unsafe {
                let _ = UnregisterHotKey(Some(self.hwnd), HOTKEY_ID);
            }
            self.hotkey_registered = false;
        }
    }

    fn update_mic(&self) {
        self.mic.update(
            self.cfg.mic_enabled,
            self.cfg.mic_volume,
            self.cfg.mic_device.clone(),
        );
    }

    fn shutdown(&mut self) {
        self.unregister_hotkey();
        if let Some(w) = self.video.take() {
            w.stop();
        }
        if let Some(w) = self.audio.take() {
            w.stop();
        }
        let _ = self.rec_tx.send(RecMsg::Quit);
        if let Some(h) = self.rec_thread.take() {
            let _ = h.join();
        }
        tray::remove(self.hwnd);
        unsafe {
            let _ = DestroyIcon(self.icon);
        }
        let _ = std::fs::remove_dir_all(util::buffer_dir());
    }
}

fn try_register(hwnd: HWND, hk: &Hotkey) -> bool {
    unsafe {
        RegisterHotKey(
            Some(hwnd),
            HOTKEY_ID,
            HOT_KEY_MODIFIERS(hk.modifiers()) | MOD_NOREPEAT,
            hk.vk as u32,
        )
        .is_ok()
    }
}

// ---------------------------------------------------------------------------------------
// Menu

fn append(menu: HMENU, id: u32, text: &str, checked: bool, enabled: bool) {
    let mut flags = MF_STRING;
    if checked {
        flags |= MF_CHECKED;
    }
    if !enabled {
        flags |= MF_GRAYED;
    }
    let t = wide(text);
    unsafe {
        let _ = AppendMenuW(menu, flags, id as usize, PCWSTR(t.as_ptr()));
    }
}

fn append_sub(menu: HMENU, sub: HMENU, text: &str) {
    let t = wide(text);
    unsafe {
        let _ = AppendMenuW(menu, MF_POPUP, sub.0 as usize, PCWSTR(t.as_ptr()));
    }
}

fn separator(menu: HMENU) {
    unsafe {
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
    }
}

fn build_menu(app: &mut App) -> Result<HMENU> {
    let cfg = &app.cfg;
    unsafe {
        let menu = CreatePopupMenu()?;
        append(menu, 0, &app.status.line(), false, false);
        separator(menu);
        let save_label = match cfg.mode {
            Mode::Hotkey => format!(
                "Save last {} now\t{}",
                fmt_clip_len(cfg.clip_secs),
                cfg.hotkey
            ),
            Mode::Continuous => format!("Save last {} now", fmt_clip_len(cfg.clip_secs)),
        };
        append(menu, CMD_SAVE, &save_label, false, true);
        append(menu, CMD_OPEN_FOLDER, "Open clips folder", false, true);
        separator(menu);

        let len = CreatePopupMenu()?;
        for (i, secs) in CLIP_PRESETS.iter().enumerate() {
            append(
                len,
                CMD_CLIP_LEN + i as u32,
                &fmt_clip_len(*secs),
                cfg.clip_secs == *secs,
                true,
            );
        }
        if !CLIP_PRESETS.contains(&cfg.clip_secs) {
            append(
                len,
                0,
                &format!("{} (custom)", fmt_clip_len(cfg.clip_secs)),
                true,
                false,
            );
        }
        append_sub(
            menu,
            len,
            &format!("Clip length: {}", fmt_clip_len(cfg.clip_secs)),
        );

        let mode = CreatePopupMenu()?;
        append(
            mode,
            CMD_MODE_HOTKEY,
            "Save when I press the hotkey",
            cfg.mode == Mode::Hotkey,
            true,
        );
        append(
            mode,
            CMD_MODE_CONTINUOUS,
            &format!("Save automatically every {}", fmt_clip_len(cfg.clip_secs)),
            cfg.mode == Mode::Continuous,
            true,
        );
        append_sub(menu, mode, "Mode");

        let mons = CreatePopupMenu()?;
        match devices::monitors() {
            Ok(list) if !list.is_empty() => {
                for (i, m) in list.iter().enumerate() {
                    let current = (cfg.monitor as usize).min(list.len() - 1) == i;
                    append(mons, CMD_MONITOR + i as u32, &m.label(i), current, true);
                }
            }
            _ => append(mons, 0, "No monitors found", false, false),
        }
        append_sub(menu, mons, "Screen");

        let mic = CreatePopupMenu()?;
        append(mic, CMD_MIC_OFF, "Off", !cfg.mic_enabled, true);
        append(
            mic,
            CMD_MIC_DEFAULT,
            "Windows default",
            cfg.mic_enabled && cfg.mic_device.is_none(),
            true,
        );
        app.menu_mics = devices::mics().unwrap_or_default();
        for (i, m) in app.menu_mics.iter().enumerate() {
            let checked = cfg.mic_enabled && cfg.mic_device.as_deref() == Some(m.id.as_str());
            append(mic, CMD_MIC_DEVICE + i as u32, &m.name, checked, true);
        }
        if let Some(id) = &cfg.mic_device
            && !app.menu_mics.iter().any(|m| &m.id == id)
        {
            append(mic, 0, "Chosen mic is unplugged", cfg.mic_enabled, false);
        }
        append_sub(menu, mic, "Microphone");

        let vol = CreatePopupMenu()?;
        for (i, v) in MIC_VOLUME_PRESETS.iter().enumerate() {
            append(
                vol,
                CMD_MIC_VOLUME + i as u32,
                &format!("{v}%"),
                cfg.mic_volume == *v,
                cfg.mic_enabled,
            );
        }
        append_sub(menu, vol, &format!("Mic volume: {}%", cfg.mic_volume));

        separator(menu);
        append(
            menu,
            CMD_HOTKEY,
            &format!("Change hotkey ({})\u{2026}", cfg.hotkey),
            false,
            true,
        );
        let folder = cfg.save_dir.display().to_string();
        append(
            menu,
            CMD_FOLDER,
            &format!("Save clips to: {}\u{2026}", shorten(&folder, 40)),
            false,
            true,
        );
        separator(menu);
        append(menu, CMD_QUIT, "Quit Clipee", false, true);
        Ok(menu)
    }
}

fn shorten(s: &str, max: usize) -> String {
    let chars: Vec<char> = s.chars().collect();
    if chars.len() <= max {
        return s.to_string();
    }
    let tail: String = chars[chars.len() - (max - 1)..].iter().collect();
    format!("\u{2026}{tail}")
}

fn show_menu(hwnd: HWND) {
    let Some(menu) = with_app(|app| build_menu(app).ok()).flatten() else {
        return;
    };
    let cmd = unsafe {
        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        let _ = SetForegroundWindow(hwnd);
        let cmd = TrackPopupMenu(
            menu,
            TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_NONOTIFY,
            pt.x,
            pt.y,
            None,
            hwnd,
            None,
        );
        let _ = PostMessageW(Some(hwnd), WM_NULL, WPARAM(0), LPARAM(0));
        let _ = DestroyMenu(menu);
        cmd.0 as u32
    };
    if cmd != 0 {
        handle_command(hwnd, cmd);
    }
}

fn open_folder(dir: &Path) {
    let _ = std::fs::create_dir_all(dir);
    let p = wide_path(dir);
    unsafe {
        ShellExecuteW(
            None,
            w!("open"),
            PCWSTR(p.as_ptr()),
            None,
            None,
            SW_SHOWNORMAL,
        );
    }
}

fn pick_folder(hwnd: HWND, current: &Path) -> Option<PathBuf> {
    unsafe {
        let dialog: IFileOpenDialog =
            CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        let opts = dialog.GetOptions().ok()?;
        dialog
            .SetOptions(opts | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM)
            .ok()?;
        let _ = dialog.SetTitle(w!("Choose where Clipee saves clips"));
        let _ = std::fs::create_dir_all(current);
        let cur = wide_path(current);
        if let Ok(item) =
            SHCreateItemFromParsingName::<_, _, IShellItem>(PCWSTR(cur.as_ptr()), None)
        {
            let _ = dialog.SetFolder(&item);
        }
        dialog.Show(Some(hwnd)).ok()?;
        let item = dialog.GetResult().ok()?;
        let name = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let path = name.to_string().ok();
        CoTaskMemFree(Some(name.0 as *const _));
        path.map(PathBuf::from)
    }
}

fn check_writable(dir: &Path) -> Result<()> {
    std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    let probe = dir.join(".clipee-write-test");
    std::fs::write(&probe, b"ok").with_context(|| format!("writing to {}", dir.display()))?;
    let _ = std::fs::remove_file(probe);
    Ok(())
}

fn handle_command(hwnd: HWND, cmd: u32) {
    match cmd {
        CMD_SAVE => {
            with_app(|app| {
                let _ = app.rec_tx.send(RecMsg::Clip);
            });
        }
        CMD_OPEN_FOLDER => {
            if let Some(dir) = with_app(|app| app.cfg.save_dir.clone()) {
                open_folder(&dir);
            }
        }
        CMD_QUIT => quit(hwnd),
        CMD_HOTKEY => {
            let current = with_app(|app| {
                if app.popup_open {
                    return None;
                }
                app.popup_open = true;
                app.unregister_hotkey();
                Some(app.cfg.hotkey.clone())
            })
            .flatten();
            if let Some(current) = current
                && popup::open(hwnd, &current, WM_SET_HOTKEY, WM_POPUP_CLOSED).is_none()
            {
                with_app(|app| {
                    app.popup_open = false;
                    app.register_hotkey();
                });
            }
        }
        CMD_FOLDER => {
            let Some(current) = with_app(|app| app.cfg.save_dir.clone()) else {
                return;
            };
            if let Some(dir) = pick_folder(hwnd, &current) {
                match check_writable(&dir) {
                    Ok(()) => {
                        with_app(|app| {
                            app.cfg.save_dir = dir.clone();
                            app.save_config();
                            let _ = app.rec_tx.send(RecMsg::SetSaveDir(dir));
                        });
                    }
                    Err(e) => notify("Can't save clips there", &format!("{e:#}"), true),
                }
            }
        }
        c if (CMD_CLIP_LEN..CMD_CLIP_LEN + CLIP_PRESETS.len() as u32).contains(&c) => {
            let secs = CLIP_PRESETS[(c - CMD_CLIP_LEN) as usize];
            with_app(|app| {
                app.cfg.clip_secs = secs;
                app.save_config();
                let _ = app.rec_tx.send(RecMsg::SetClipSecs(secs));
                app.refresh_tip();
            });
        }
        CMD_MODE_HOTKEY | CMD_MODE_CONTINUOUS => {
            let mode = if cmd == CMD_MODE_HOTKEY {
                Mode::Hotkey
            } else {
                Mode::Continuous
            };
            with_app(|app| {
                app.cfg.mode = mode;
                app.save_config();
                let _ = app.rec_tx.send(RecMsg::SetMode(mode));
                app.refresh_tip();
            });
        }
        c if (CMD_MONITOR..CMD_MONITOR + 32).contains(&c) => {
            let index = c - CMD_MONITOR;
            with_app(|app| {
                if app.cfg.monitor != index {
                    app.cfg.monitor = index;
                    app.save_config();
                    app.start_video();
                }
            });
        }
        CMD_MIC_OFF | CMD_MIC_DEFAULT => {
            with_app(|app| {
                app.cfg.mic_enabled = cmd == CMD_MIC_DEFAULT;
                if cmd == CMD_MIC_DEFAULT {
                    app.cfg.mic_device = None;
                }
                app.save_config();
                app.update_mic();
            });
        }
        c if (CMD_MIC_DEVICE..CMD_MIC_VOLUME).contains(&c) => {
            with_app(|app| {
                if let Some(m) = app.menu_mics.get((c - CMD_MIC_DEVICE) as usize) {
                    app.cfg.mic_enabled = true;
                    app.cfg.mic_device = Some(m.id.clone());
                    app.save_config();
                    app.update_mic();
                }
            });
        }
        c if (CMD_MIC_VOLUME..CMD_MIC_VOLUME + MIC_VOLUME_PRESETS.len() as u32).contains(&c) => {
            with_app(|app| {
                app.cfg.mic_volume = MIC_VOLUME_PRESETS[(c - CMD_MIC_VOLUME) as usize];
                app.save_config();
                app.update_mic();
            });
        }
        _ => {}
    }
}

fn quit(hwnd: HWND) {
    with_app(|app| app.shutdown());
    unsafe {
        let _ = DestroyWindow(hwnd);
    }
}

// ---------------------------------------------------------------------------------------
// Window procedure

extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_TRAY => {
            let event = (lparam.0 & 0xFFFF) as u32;
            match event {
                WM_CONTEXTMENU | WM_RBUTTONUP => show_menu(hwnd),
                NIN_SELECT | NIN_KEYSELECT => show_menu(hwnd),
                WM_LBUTTONDBLCLK | NIN_BALLOONUSERCLICK => {
                    if let Some(dir) = with_app(|app| app.cfg.save_dir.clone()) {
                        open_folder(&dir);
                    }
                }
                _ => {}
            }
            LRESULT(0)
        }
        WM_HOTKEY => {
            if wparam.0 as i32 == HOTKEY_ID {
                with_app(|app| {
                    let _ = app.rec_tx.send(RecMsg::Clip);
                });
            }
            LRESULT(0)
        }
        WM_NOTES => {
            let notes: Vec<Note> = NOTES
                .lock()
                .map(|mut q| q.drain(..).collect())
                .unwrap_or_default();
            // Only the latest balloon is visible anyway.
            if let Some(n) = notes.last() {
                tray::balloon(hwnd, &n.title, &n.text, n.error);
            }
            with_app(|app| app.refresh_tip());
            LRESULT(0)
        }
        WM_SET_HOTKEY => {
            let vk = (wparam.0 & 0xFFFF) as u16;
            let mods = (wparam.0 >> 16) as u32;
            let hk = Hotkey {
                alt: mods & crate::core::hotkey::MOD_ALT != 0,
                ctrl: mods & crate::core::hotkey::MOD_CONTROL != 0,
                shift: mods & crate::core::hotkey::MOD_SHIFT != 0,
                win: mods & crate::core::hotkey::MOD_WIN != 0,
                vk,
            };
            with_app(|app| {
                if try_register(hwnd, &hk) {
                    app.hotkey_registered = true;
                    app.cfg.hotkey = hk.to_string();
                    app.save_config();
                    app.refresh_tip();
                    notify(
                        "Hotkey changed",
                        &format!("Press {hk} to save a clip."),
                        false,
                    );
                } else {
                    notify(
                        "Hotkey unavailable",
                        &format!("{hk} is used by another app. Keeping {}.", app.cfg.hotkey),
                        true,
                    );
                }
            });
            LRESULT(0)
        }
        WM_POPUP_CLOSED => {
            with_app(|app| {
                app.popup_open = false;
                if !app.hotkey_registered {
                    app.register_hotkey();
                }
            });
            LRESULT(0)
        }
        WM_QUERYENDSESSION => LRESULT(1),
        WM_ENDSESSION => {
            if wparam.0 != 0 {
                with_app(|app| app.shutdown());
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            unsafe { PostQuitMessage(0) };
            LRESULT(0)
        }
        _ => {
            let readd =
                with_app(|app| (msg == app.taskbar_created).then(|| (app.icon, app.tooltip())))
                    .flatten();
            if let Some((icon, tip)) = readd {
                // Explorer restarted: put the icon back.
                tray::add(hwnd, WM_TRAY, icon, &tip);
                return LRESULT(0);
            }
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
    }
}

// ---------------------------------------------------------------------------------------

pub fn run() -> Result<()> {
    let _ = std::fs::create_dir_all(util::local_dir());
    log::init(&util::log_path());
    std::panic::set_hook(Box::new(|info| log::error(&format!("panic: {info}"))));
    log::info(&format!("Clipee {} starting", env!("CARGO_PKG_VERSION")));

    unsafe {
        // Held (never closed) for the life of the process.
        let _instance_lock = CreateMutexW(None, true, w!("Local\\ClipeeRecorder"))?;
        if GetLastError() == ERROR_ALREADY_EXISTS {
            MessageBoxW(
                None,
                w!("Clipee is already running. Look for its icon in the tray."),
                w!("Clipee"),
                MB_OK | MB_ICONINFORMATION,
            );
            return Ok(());
        }
        let _ = windows::Win32::UI::HiDpi::SetProcessDpiAwarenessContext(
            windows::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
        );
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        MFStartup(MF_VERSION, MFSTARTUP_FULL).context("starting Media Foundation")?;
        timeBeginPeriod(1);
    }
    util::init_clock();

    let cfg_path = util::config_path();
    let first_run = !cfg_path.exists();
    let (mut cfg, err) = Config::load(&cfg_path);
    if let Some(e) = err {
        log::error(&format!("settings file unreadable, using defaults: {e}"));
    }
    for fix in cfg.normalize() {
        log::warn(&format!("settings: {fix}"));
    }
    let _ = cfg.save(&cfg_path);

    let recorder = Recorder::new(&util::buffer_dir(), cfg.clip_secs, cfg.mode)
        .context("creating the recording buffer")?;
    let (rec_tx, rec_rx) = channel();
    let save_dir = cfg.save_dir.clone();
    let rec_thread = std::thread::Builder::new()
        .name("recorder".into())
        .spawn(move || recorder_thread(rec_rx, recorder, save_dir))?;

    let hwnd = unsafe {
        let instance = GetModuleHandleW(None)?;
        let class = w!("ClipeeMain");
        let wc = WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: instance.into(),
            lpszClassName: class,
            ..Default::default()
        };
        RegisterClassW(&wc);
        popup::register_class();
        CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            class,
            w!("Clipee"),
            WS_OVERLAPPED,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(instance.into()),
            None,
        )?
    };
    MAIN_HWND.store(hwnd.0 as isize, Ordering::Relaxed);

    let icon = tray::make_icon()?;
    let taskbar_created = unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) };
    let mic = Arc::new(MicSettings::new(
        cfg.mic_enabled,
        cfg.mic_volume,
        cfg.mic_device.clone(),
    ));
    let mut app = App {
        hwnd,
        cfg,
        cfg_path,
        rec_tx,
        rec_thread: Some(rec_thread),
        video: None,
        audio: None,
        mic,
        status: Arc::new(Status::default()),
        icon,
        hotkey_registered: false,
        popup_open: false,
        taskbar_created,
        menu_mics: Vec::new(),
    };
    tray::add(hwnd, WM_TRAY, icon, &app.tooltip());
    app.register_hotkey();
    app.start_video();
    app.start_audio();
    if first_run {
        let msg = format!(
            "Recording in the background. Press {} to save the last {}. Right-click this icon for settings.",
            app.cfg.hotkey,
            fmt_clip_len(app.cfg.clip_secs)
        );
        notify("Clipee is running", &msg, false);
    }
    APP.with(|cell| *cell.borrow_mut() = Some(app));

    unsafe {
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        // Normally done by Quit; covers WM_ENDSESSION and odd exits.
        APP.with(|cell| {
            if let Ok(mut guard) = cell.try_borrow_mut()
                && let Some(mut app) = guard.take()
                && app.rec_thread.is_some()
            {
                app.shutdown();
            }
        });
        timeEndPeriod(1);
        let _ = MFShutdown();
    }
    log::info("Clipee stopped");
    Ok(())
}
