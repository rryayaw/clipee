//! The tray panel's content and layout, kept free of Windows APIs so it can be tested
//! anywhere. `win::panel` draws the items this produces and reports clicks back as
//! `Action`s.
//!
//! All sizes are in device-independent pixels (1/96 inch).

use crate::core::config::{MAX_CLIP_SECS, MAX_MIC_VOLUME, MIN_CLIP_SECS, Mode, fmt_clip_len};

pub const WIDTH: f32 = 320.0;
const PAD: f32 = 12.0;
const HEADER_H: f32 = 44.0;
const SAVE_H: f32 = 44.0;
const ROW_H: f32 = 36.0;
const OPTION_H: f32 = 32.0;
const FOOTER_H: f32 = 36.0;
const LABEL_W: f32 = 96.0;
/// Longest device list shown; more would push the panel off small screens.
const MAX_OPTIONS: usize = 10;
/// Room on the right of a slider for its "100%" readout.
const SLIDER_READOUT_W: f32 = 48.0;
/// Inset at each end of a slider track so the thumb stays inside the row.
const SLIDER_INSET: f32 = 9.0;
pub const VOLUME_STEP: u32 = 5;
/// Longest text the clip length box accepts ("10:00 min" plus slack).
const MAX_INPUT_CHARS: usize = 12;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub const fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }
    pub fn right(&self) -> f32 {
        self.x + self.w
    }
    pub fn bottom(&self) -> f32 {
        self.y + self.h
    }
    pub fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.x && x < self.right() && y >= self.y && y < self.bottom()
    }
}

/// How the recording pipeline is doing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Health {
    Recording,
    /// Recording, but something is missing (e.g. system sound).
    Degraded,
    Stopped,
}

/// Settings that open a list inside the panel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Section {
    Screen,
    Mic,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Save,
    OpenFolder,
    ChangeHotkey,
    ChangeFolder,
    Quit,
    ClipLen(u32),
    Mode(Mode),
    Monitor(usize),
    MicOff,
    MicDefault,
    MicDevice(usize),
    MicVolume(u32),
    Toggle(Section),
    /// Start typing a clip length (handled inside the panel).
    EditClipLen,
}

impl Action {
    /// Actions that hand off to something else (a dialog, Explorer, quitting) close the
    /// panel; setting changes keep it open so the result is visible.
    pub fn closes_panel(self) -> bool {
        matches!(
            self,
            Action::Save
                | Action::OpenFolder
                | Action::ChangeHotkey
                | Action::ChangeFolder
                | Action::Quit
        )
    }

    /// Pack into a window-message parameter.
    pub fn encode(self) -> usize {
        let (tag, value): (usize, usize) = match self {
            Action::Save => (1, 0),
            Action::OpenFolder => (2, 0),
            Action::ChangeHotkey => (3, 0),
            Action::ChangeFolder => (4, 0),
            Action::Quit => (5, 0),
            Action::ClipLen(s) => (6, s as usize),
            Action::Mode(Mode::Hotkey) => (7, 0),
            Action::Mode(Mode::Continuous) => (7, 1),
            Action::Monitor(i) => (8, i),
            Action::MicOff => (9, 0),
            Action::MicDefault => (10, 0),
            Action::MicDevice(i) => (11, i),
            Action::MicVolume(v) => (12, v as usize),
            Action::Toggle(Section::Screen) => (13, 0),
            Action::Toggle(Section::Mic) => (13, 1),
            Action::EditClipLen => (14, 0),
        };
        (tag << 24) | (value & 0xFF_FFFF)
    }

    pub fn decode(raw: usize) -> Option<Action> {
        let value = raw & 0xFF_FFFF;
        Some(match raw >> 24 {
            1 => Action::Save,
            2 => Action::OpenFolder,
            3 => Action::ChangeHotkey,
            4 => Action::ChangeFolder,
            5 => Action::Quit,
            6 => Action::ClipLen(value as u32),
            7 if value == 0 => Action::Mode(Mode::Hotkey),
            7 if value == 1 => Action::Mode(Mode::Continuous),
            8 => Action::Monitor(value),
            9 => Action::MicOff,
            10 => Action::MicDefault,
            11 => Action::MicDevice(value),
            12 => Action::MicVolume(value as u32),
            13 if value == 0 => Action::Toggle(Section::Screen),
            13 if value == 1 => Action::Toggle(Section::Mic),
            14 => Action::EditClipLen,
            _ => return None,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Mic {
    Off,
    Default,
    Device(usize),
    /// The chosen device isn't plugged in.
    Missing,
}

/// Everything the panel shows, snapshotted from the app's state.
#[derive(Clone, Debug)]
pub struct PanelModel {
    pub health: Health,
    /// Plain-language explanation when `health` isn't `Recording`.
    pub detail: Option<String>,
    pub clip_secs: u32,
    pub mode: Mode,
    pub hotkey: String,
    pub monitors: Vec<String>,
    pub monitor: usize,
    pub mic: Mic,
    pub mics: Vec<String>,
    pub mic_volume: u32,
    pub save_dir: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Chevron {
    /// Opens something else (a dialog).
    Right,
    /// Expands a list in place.
    Down,
    Up,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Icon {
    Folder,
    Power,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Element {
    Header {
        subtitle: String,
        health: Health,
    },
    Notice {
        text: String,
        health: Health,
    },
    SaveButton {
        label: String,
        hint: Option<String>,
    },
    Divider,
    Label(String),
    /// Background of a segmented control; its `Segment`s follow it.
    Track,
    Segment {
        text: String,
        selected: bool,
    },
    /// A text box. `hint` shows on the right while editing.
    Input {
        text: String,
        editing: bool,
        all_selected: bool,
        error: bool,
        hint: String,
    },
    /// A 0..=`max` slider with a "N%" readout on its right.
    Slider {
        value: u32,
        max: u32,
        enabled: bool,
    },
    Row {
        label: String,
        value: String,
        chevron: Chevron,
    },
    Choice {
        text: String,
        selected: bool,
    },
    FooterButton {
        text: String,
        icon: Icon,
        danger: bool,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub rect: Rect,
    pub element: Element,
    pub action: Option<Action>,
}

#[derive(Clone, Debug)]
pub struct Layout {
    pub items: Vec<Item>,
    pub height: f32,
}

impl Layout {
    /// Index of the clickable item under a point.
    pub fn hit(&self, x: f32, y: f32) -> Option<usize> {
        self.items.iter().position(|item| {
            item.action.is_some()
                && item.rect.contains(x, y)
                && !matches!(item.element, Element::Slider { enabled: false, .. })
        })
    }
}

/// Left and right ends of a slider's track inside its item rect.
pub fn slider_track(r: Rect) -> (f32, f32) {
    (
        r.x + SLIDER_INSET,
        r.right() - SLIDER_READOUT_W - SLIDER_INSET,
    )
}

/// Slider value under `x`, snapped to `step` and clamped to `0..=max`.
pub fn slider_value(r: Rect, x: f32, max: u32, step: u32) -> u32 {
    let (x0, x1) = slider_track(r);
    let t = ((x - x0) / (x1 - x0)).clamp(0.0, 1.0);
    let raw = t * max as f32;
    ((raw / step as f32).round() as u32 * step).min(max)
}

/// Transient panel state that isn't a saved setting.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct UiState {
    pub expanded: Option<Section>,
    /// The clip length box while it's being typed in.
    pub clip_edit: Option<TextEdit>,
    /// Mic volume while the slider is being dragged.
    pub volume: Option<u32>,
}

/// A one-line text box with the caret always at the end.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TextEdit {
    pub text: String,
    /// Everything is selected, so the next character replaces it.
    pub all_selected: bool,
    /// The last Enter found the text invalid.
    pub error: bool,
}

impl TextEdit {
    pub fn new(text: &str) -> Self {
        Self {
            text: text.into(),
            all_selected: true,
            error: false,
        }
    }

    pub fn type_char(&mut self, c: char) {
        if c.is_control() {
            return;
        }
        if self.all_selected {
            self.text.clear();
            self.all_selected = false;
        }
        if self.text.chars().count() < MAX_INPUT_CHARS {
            self.text.push(c);
        }
        self.error = false;
    }

    pub fn backspace(&mut self) {
        if self.all_selected {
            self.text.clear();
            self.all_selected = false;
        } else {
            self.text.pop();
        }
        self.error = false;
    }

    pub fn select_all(&mut self) {
        self.all_selected = true;
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClipLenError {
    /// Not something we can read as a length.
    Unreadable,
    OutOfRange,
}

/// Read a typed clip length. Accepts "90s", "90 sec", "2m", "2.5 min", "1:30",
/// "1:30 min", or a bare number. A bare number can only mean one thing inside the
/// 30 s – 10 min range: up to 10 is minutes, 30 and up is seconds.
pub fn parse_clip_len(input: &str) -> Result<u32, ClipLenError> {
    let s: String = input
        .to_ascii_lowercase()
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect();
    if s.is_empty() {
        return Err(ClipLenError::Unreadable);
    }
    let digits = |t: &str| !t.is_empty() && t.bytes().all(|c| c.is_ascii_digit());
    let secs: f64 = if let Some((m, rest)) = s.split_once(':') {
        let ss = ["mins", "min", "m"]
            .iter()
            .find_map(|unit| rest.strip_suffix(unit))
            .unwrap_or(rest);
        if !digits(m) || !digits(ss) || ss.len() != 2 {
            return Err(ClipLenError::Unreadable);
        }
        let (m, ss): (u32, u32) = (
            m.parse().map_err(|_| ClipLenError::Unreadable)?,
            ss.parse().map_err(|_| ClipLenError::Unreadable)?,
        );
        if ss >= 60 {
            return Err(ClipLenError::Unreadable);
        }
        (m as f64) * 60.0 + ss as f64
    } else {
        let split = s
            .find(|c: char| !(c.is_ascii_digit() || c == '.'))
            .unwrap_or(s.len());
        let (num, unit) = s.split_at(split);
        let n: f64 = num.parse().map_err(|_| ClipLenError::Unreadable)?;
        match unit {
            "s" | "sec" | "secs" | "second" | "seconds" => n,
            "m" | "min" | "mins" | "minute" | "minutes" => n * 60.0,
            "" if n <= (MAX_CLIP_SECS / 60) as f64 => n * 60.0,
            "" => n,
            _ => return Err(ClipLenError::Unreadable),
        }
    };
    let secs = secs.round();
    if !(MIN_CLIP_SECS as f64..=MAX_CLIP_SECS as f64).contains(&secs) {
        return Err(ClipLenError::OutOfRange);
    }
    Ok(secs as u32)
}

/// The last two parts of a folder path ("Videos\Clipee"), which is what people recognise.
pub fn folder_label(path: &str) -> String {
    let parts: Vec<&str> = path.split(['\\', '/']).filter(|p| !p.is_empty()).collect();
    match parts.len() {
        0 => path.to_string(),
        1 => parts[0].to_string(),
        n => format!("{}\\{}", parts[n - 2], parts[n - 1]),
    }
}

/// Turn a pipeline error into something a person can act on. The raw text still goes
/// to the log.
pub fn friendly_video_error(raw: &str) -> String {
    let r = raw.to_ascii_lowercase();
    if r.contains("h.264 encoder") || r.contains("hardware video encoder") {
        "No hardware video encoder found. Updating your graphics driver usually fixes this.".into()
    } else if r.contains("direct3d") || r.contains("video processor") {
        "Your graphics card or driver can't capture the screen. Try updating the driver.".into()
    } else if r.contains("no monitor") {
        "No screen found to record.".into()
    } else if r.contains("desktop duplication") {
        "Windows isn't allowing screen capture right now. Retrying\u{2026}".into()
    } else {
        "Screen recording stopped. Retrying\u{2026}".into()
    }
}

fn mic_value(m: &PanelModel) -> String {
    match &m.mic {
        Mic::Off => "Off".into(),
        Mic::Default => "Windows default".into(),
        Mic::Device(i) => m
            .mics
            .get(*i)
            .cloned()
            .unwrap_or_else(|| "Unplugged".into()),
        Mic::Missing => "Unplugged".into(),
    }
}

struct Builder {
    items: Vec<Item>,
    y: f32,
}

impl Builder {
    fn push(&mut self, rect: Rect, element: Element, action: Option<Action>) {
        self.items.push(Item {
            rect,
            element,
            action,
        });
    }

    /// A label on the left and a segmented control filling the rest of the row.
    fn label(&mut self, label: &str) {
        self.push(
            Rect::new(PAD + 4.0, self.y, LABEL_W - 4.0, ROW_H),
            Element::Label(label.into()),
            None,
        );
    }

    /// The control area to the right of a row's label.
    fn control_rect(&self) -> Rect {
        Rect::new(
            PAD + LABEL_W,
            self.y + 4.0,
            WIDTH - 2.0 * PAD - LABEL_W,
            ROW_H - 8.0,
        )
    }

    /// A label on the left and a segmented control filling the rest of the row.
    fn segmented(&mut self, label: &str, options: Vec<(String, bool, Action)>) {
        self.label(label);
        let track = self.control_rect();
        self.push(track, Element::Track, None);
        let inner = 2.0;
        let seg_w = (track.w - 2.0 * inner) / options.len() as f32;
        for (i, (text, selected, action)) in options.into_iter().enumerate() {
            self.push(
                Rect::new(
                    track.x + inner + seg_w * i as f32,
                    track.y + inner,
                    seg_w,
                    track.h - 2.0 * inner,
                ),
                Element::Segment { text, selected },
                Some(action),
            );
        }
        self.y += ROW_H;
    }

    fn row(&mut self, label: &str, value: String, chevron: Chevron, action: Action) {
        self.push(
            Rect::new(PAD, self.y, WIDTH - 2.0 * PAD, ROW_H),
            Element::Row {
                label: label.into(),
                value,
                chevron,
            },
            Some(action),
        );
        self.y += ROW_H;
    }

    fn choice(&mut self, text: String, selected: bool, action: Action) {
        self.push(
            Rect::new(PAD, self.y, WIDTH - 2.0 * PAD, OPTION_H),
            Element::Choice { text, selected },
            Some(action),
        );
        self.y += OPTION_H;
    }

    fn divider(&mut self) {
        self.push(
            Rect::new(PAD + 4.0, self.y, WIDTH - 2.0 * PAD - 8.0, 1.0),
            Element::Divider,
            None,
        );
    }
}

pub fn layout(m: &PanelModel, ui: &UiState) -> Layout {
    let expanded = ui.expanded;
    let mut b = Builder {
        items: Vec::new(),
        y: PAD,
    };
    let full = WIDTH - 2.0 * PAD;
    let len = fmt_clip_len(m.clip_secs);

    let subtitle = match m.mode {
        Mode::Hotkey => format!("Keeping the last {len}"),
        Mode::Continuous => format!("Saving every {len}"),
    };
    b.push(
        Rect::new(PAD, b.y, full, HEADER_H),
        Element::Header {
            subtitle,
            health: m.health,
        },
        None,
    );
    b.y += HEADER_H;

    if let (Some(text), false) = (&m.detail, m.health == Health::Recording) {
        b.y += 6.0;
        b.push(
            Rect::new(PAD, b.y, full, 48.0),
            Element::Notice {
                text: text.clone(),
                health: m.health,
            },
            None,
        );
        b.y += 48.0;
    }

    b.y += 10.0;
    b.push(
        Rect::new(PAD, b.y, full, SAVE_H),
        Element::SaveButton {
            label: format!("Save last {len}"),
            hint: (m.mode == Mode::Hotkey).then(|| m.hotkey.clone()),
        },
        Some(Action::Save),
    );
    b.y += SAVE_H + 10.0;
    b.divider();
    b.y += 7.0;

    b.label("Clip length");
    let input = match &ui.clip_edit {
        Some(edit) => Element::Input {
            text: edit.text.clone(),
            editing: true,
            all_selected: edit.all_selected,
            error: edit.error,
            hint: "30 s \u{2013} 10 min".into(),
        },
        None => Element::Input {
            text: len.clone(),
            editing: false,
            all_selected: false,
            error: false,
            hint: String::new(),
        },
    };
    b.push(b.control_rect(), input, Some(Action::EditClipLen));
    b.y += ROW_H;
    b.segmented(
        "Mode",
        vec![
            (
                "Hotkey".into(),
                m.mode == Mode::Hotkey,
                Action::Mode(Mode::Hotkey),
            ),
            (
                "Auto-save".into(),
                m.mode == Mode::Continuous,
                Action::Mode(Mode::Continuous),
            ),
        ],
    );

    let open = |s| expanded == Some(s);
    let chevron = |s| if open(s) { Chevron::Up } else { Chevron::Down };

    let screen = m
        .monitors
        .get(m.monitor.min(m.monitors.len().saturating_sub(1)))
        .cloned()
        .unwrap_or_else(|| "None found".into());
    b.row(
        "Screen",
        screen,
        chevron(Section::Screen),
        Action::Toggle(Section::Screen),
    );
    if open(Section::Screen) {
        let current = m.monitor.min(m.monitors.len().saturating_sub(1));
        for (i, name) in m.monitors.iter().take(MAX_OPTIONS).enumerate() {
            b.choice(name.clone(), i == current, Action::Monitor(i));
        }
        b.y += 4.0;
    }

    b.row(
        "Microphone",
        mic_value(m),
        chevron(Section::Mic),
        Action::Toggle(Section::Mic),
    );
    if open(Section::Mic) {
        b.choice("Off".into(), m.mic == Mic::Off, Action::MicOff);
        b.choice(
            "Windows default".into(),
            m.mic == Mic::Default,
            Action::MicDefault,
        );
        for (i, name) in m.mics.iter().take(MAX_OPTIONS).enumerate() {
            b.choice(name.clone(), m.mic == Mic::Device(i), Action::MicDevice(i));
        }
        b.label("Mic volume");
        let volume = ui.volume.unwrap_or(m.mic_volume).min(MAX_MIC_VOLUME);
        b.push(
            b.control_rect(),
            Element::Slider {
                value: volume,
                max: MAX_MIC_VOLUME,
                enabled: m.mic != Mic::Off,
            },
            Some(Action::MicVolume(volume)),
        );
        b.y += ROW_H + 4.0;
    }

    b.row(
        "Hotkey",
        m.hotkey.clone(),
        Chevron::Right,
        Action::ChangeHotkey,
    );
    b.row(
        "Save clips to",
        folder_label(&m.save_dir),
        Chevron::Right,
        Action::ChangeFolder,
    );

    b.y += 6.0;
    b.divider();
    b.y += 7.0;
    let half = (full - 8.0) / 2.0;
    b.push(
        Rect::new(PAD, b.y, half, FOOTER_H),
        Element::FooterButton {
            text: "Open clips".into(),
            icon: Icon::Folder,
            danger: false,
        },
        Some(Action::OpenFolder),
    );
    b.push(
        Rect::new(PAD + half + 8.0, b.y, half, FOOTER_H),
        Element::FooterButton {
            text: "Quit Clipee".into(),
            icon: Icon::Power,
            danger: true,
        },
        Some(Action::Quit),
    );
    b.y += FOOTER_H + PAD;

    Layout {
        height: b.y,
        items: b.items,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn model() -> PanelModel {
        PanelModel {
            health: Health::Recording,
            detail: None,
            clip_secs: 120,
            mode: Mode::Hotkey,
            hotkey: "Alt+F10".into(),
            monitors: vec!["Screen 1 (1920×1080, main)".into(), "Screen 2".into()],
            monitor: 0,
            mic: Mic::Default,
            mics: vec!["Headset".into(), "USB mic".into()],
            mic_volume: 100,
            save_dir: r"C:\Users\someone\Videos\Clipee".into(),
        }
    }

    fn open(section: Section) -> UiState {
        UiState {
            expanded: Some(section),
            ..Default::default()
        }
    }

    fn input(l: &Layout) -> Element {
        l.items
            .iter()
            .find(|i| matches!(i.element, Element::Input { .. }))
            .unwrap()
            .element
            .clone()
    }

    fn actions(l: &Layout) -> Vec<Action> {
        l.items.iter().filter_map(|i| i.action).collect()
    }

    #[test]
    fn every_item_fits_inside_the_panel_and_clickables_do_not_overlap() {
        let m = model();
        for expanded in [None, Some(Section::Screen), Some(Section::Mic)] {
            let ui = UiState {
                expanded,
                ..Default::default()
            };
            let l = layout(&m, &ui);
            for item in &l.items {
                let r = item.rect;
                assert!(r.x >= 0.0 && r.right() <= WIDTH, "{item:?}");
                assert!(r.y >= 0.0 && r.bottom() <= l.height, "{item:?}");
            }
            let clickable: Vec<&Item> = l.items.iter().filter(|i| i.action.is_some()).collect();
            for (i, a) in clickable.iter().enumerate() {
                for b in &clickable[i + 1..] {
                    // Neighbouring segments share an edge; allow for float rounding.
                    const EPS: f32 = 0.01;
                    let overlap = a.rect.x + EPS < b.rect.right()
                        && b.rect.x + EPS < a.rect.right()
                        && a.rect.y + EPS < b.rect.bottom()
                        && b.rect.y + EPS < a.rect.bottom();
                    assert!(!overlap, "{a:?} overlaps {b:?}");
                }
            }
        }
    }

    #[test]
    fn panel_width_is_fixed_regardless_of_long_text() {
        let mut m = model();
        m.save_dir = format!(r"C:\{}\Clipee", "very long folder name ".repeat(20));
        m.health = Health::Stopped;
        m.detail = Some("x".repeat(500));
        let l = layout(&m, &UiState::default());
        assert!(l.items.iter().all(|i| i.rect.right() <= WIDTH));
        assert!(l.height < 480.0, "height {}", l.height);
    }

    #[test]
    fn hit_testing_finds_the_save_button_and_skips_labels() {
        let l = layout(&model(), &UiState::default());
        let save = l
            .items
            .iter()
            .find(|i| matches!(i.element, Element::SaveButton { .. }))
            .unwrap();
        let idx = l.hit(save.rect.x + 5.0, save.rect.y + 5.0).unwrap();
        assert_eq!(l.items[idx].action, Some(Action::Save));
        let label = l
            .items
            .iter()
            .find(|i| matches!(i.element, Element::Label(_)))
            .unwrap();
        assert_eq!(l.hit(label.rect.x + 2.0, label.rect.y + 2.0), None);
        assert_eq!(l.hit(-1.0, -1.0), None);
    }

    #[test]
    fn current_settings_are_marked_selected() {
        let l = layout(&model(), &UiState::default());
        let selected: Vec<&str> = l
            .items
            .iter()
            .filter_map(|i| match &i.element {
                Element::Segment {
                    text,
                    selected: true,
                } => Some(text.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(selected, ["Hotkey"]);
        assert!(
            matches!(input(&l), Element::Input { text, editing: false, .. } if text == "2 min")
        );
    }

    #[test]
    fn expanding_shows_choices_only_for_that_section() {
        let m = model();
        let closed = actions(&layout(&m, &UiState::default()));
        assert!(!closed.contains(&Action::Monitor(1)));
        assert!(!closed.contains(&Action::MicDevice(0)));

        let screen = actions(&layout(&m, &open(Section::Screen)));
        assert!(screen.contains(&Action::Monitor(0)) && screen.contains(&Action::Monitor(1)));
        assert!(!screen.contains(&Action::MicDevice(0)));

        let mic = actions(&layout(&m, &open(Section::Mic)));
        for a in [
            Action::MicOff,
            Action::MicDefault,
            Action::MicDevice(0),
            Action::MicDevice(1),
            Action::MicVolume(100),
        ] {
            assert!(mic.contains(&a), "{a:?}");
        }
        assert!(!mic.contains(&Action::Monitor(1)));
    }

    #[test]
    fn mic_volume_is_disabled_when_the_mic_is_off() {
        let mut m = model();
        m.mic = Mic::Off;
        let l = layout(&m, &open(Section::Mic));
        let vol = l
            .items
            .iter()
            .position(|i| i.action == Some(Action::MicVolume(100)))
            .unwrap();
        let r = l.items[vol].rect;
        assert_eq!(l.hit(r.x + 2.0, r.y + 2.0), None);
    }

    #[test]
    fn notice_only_appears_when_something_is_wrong() {
        let mut m = model();
        m.detail = Some("stale".into());
        let has_notice = |l: &Layout| {
            l.items
                .iter()
                .any(|i| matches!(i.element, Element::Notice { .. }))
        };
        assert!(!has_notice(&layout(&m, &UiState::default())));
        m.health = Health::Stopped;
        assert!(has_notice(&layout(&m, &UiState::default())));
    }

    #[test]
    fn continuous_mode_hides_the_hotkey_hint() {
        let mut m = model();
        m.mode = Mode::Continuous;
        let l = layout(&m, &UiState::default());
        let hint = l.items.iter().find_map(|i| match &i.element {
            Element::SaveButton { hint, .. } => Some(hint.clone()),
            _ => None,
        });
        assert_eq!(hint, Some(None));
    }

    #[test]
    fn actions_survive_a_round_trip_through_a_message_parameter() {
        let all = [
            Action::Save,
            Action::OpenFolder,
            Action::ChangeHotkey,
            Action::ChangeFolder,
            Action::Quit,
            Action::ClipLen(600),
            Action::Mode(Mode::Hotkey),
            Action::Mode(Mode::Continuous),
            Action::Monitor(3),
            Action::MicOff,
            Action::MicDefault,
            Action::MicDevice(7),
            Action::MicVolume(150),
            Action::Toggle(Section::Screen),
            Action::Toggle(Section::Mic),
            Action::EditClipLen,
        ];
        for a in all {
            assert_eq!(Action::decode(a.encode()), Some(a));
        }
        assert_eq!(Action::decode(0), None);
        assert_eq!(Action::decode(99 << 24), None);
    }

    #[test]
    fn folder_label_keeps_the_recognisable_end() {
        assert_eq!(folder_label(r"C:\Users\a\Videos\Clipee"), r"Videos\Clipee");
        assert_eq!(folder_label(r"D:\"), "D:");
        assert_eq!(folder_label(r"\\server\share\clips\"), r"share\clips");
    }

    #[test]
    fn known_errors_get_plain_explanations() {
        assert!(
            friendly_video_error(
                "creating Direct3D 11 device: The specified device interface or feature level is not supported on this system. (0x887A0004)"
            )
            .starts_with("Your graphics card")
        );
        assert!(
            friendly_video_error(
                "no hardware H.264 encoder found (is the graphics driver installed?)"
            )
            .starts_with("No hardware video encoder")
        );
        assert!(friendly_video_error("something odd").starts_with("Screen recording stopped"));
    }

    #[test]
    fn clip_length_accepts_the_ways_people_write_it() {
        let ok = [
            ("90s", 90),
            ("90 sec", 90),
            ("45 seconds", 45),
            ("2m", 120),
            ("2 min", 120),
            ("2.5 minutes", 150),
            ("1:30", 90),
            ("1:30 min", 90),
            ("10:00", 600),
            ("0:30", 30),
            ("5", 300),
            ("10", 600),
            ("45", 45),
            ("600", 600),
            (" 3 MIN ", 180),
        ];
        for (text, secs) in ok {
            assert_eq!(parse_clip_len(text), Ok(secs), "{text:?}");
        }
    }

    #[test]
    fn clip_length_rejects_nonsense_and_out_of_range_values() {
        for text in [
            "", "abc", "1:3", "1:75", ":30", "2 hours", "1..5m", "-5", "1:30s",
        ] {
            assert_eq!(
                parse_clip_len(text),
                Err(ClipLenError::Unreadable),
                "{text:?}"
            );
        }
        for text in ["29s", "11m", "15", "0", "10:01", "0:10", "1000"] {
            assert_eq!(
                parse_clip_len(text),
                Err(ClipLenError::OutOfRange),
                "{text:?}"
            );
        }
    }

    #[test]
    fn formatted_lengths_parse_back_to_themselves() {
        for secs in [30, 45, 60, 90, 120, 150, 599, 600] {
            assert_eq!(parse_clip_len(&fmt_clip_len(secs)), Ok(secs), "{secs}");
        }
    }

    #[test]
    fn typing_replaces_the_selection_then_appends() {
        let mut e = TextEdit::new("2 min");
        assert!(e.all_selected);
        e.type_char('9');
        e.type_char('0');
        e.type_char('s');
        assert_eq!(e.text, "90s");
        e.backspace();
        assert_eq!(e.text, "90");
        e.type_char('\u{8}');
        assert_eq!(e.text, "90");
        e.select_all();
        e.backspace();
        assert_eq!(e.text, "");
        for _ in 0..40 {
            e.type_char('1');
        }
        assert_eq!(e.text.len(), MAX_INPUT_CHARS);
        e.error = true;
        e.type_char('x');
        assert!(!e.error);
    }

    #[test]
    fn editing_shows_the_typed_text_and_range_hint() {
        let ui = UiState {
            clip_edit: Some(TextEdit {
                text: "45".into(),
                all_selected: false,
                error: true,
            }),
            ..Default::default()
        };
        match input(&layout(&model(), &ui)) {
            Element::Input {
                text,
                editing,
                error,
                hint,
                ..
            } => {
                assert_eq!(text, "45");
                assert!(editing && error);
                assert!(hint.contains("30 s"));
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn slider_maps_position_to_snapped_values() {
        let r = Rect::new(100.0, 0.0, 200.0, 28.0);
        let (x0, x1) = slider_track(r);
        assert!(x0 > r.x && x1 < r.right() - 40.0);
        assert_eq!(slider_value(r, x0, 200, 5), 0);
        assert_eq!(slider_value(r, x1, 200, 5), 200);
        assert_eq!(slider_value(r, (x0 + x1) / 2.0, 200, 5), 100);
        assert_eq!(slider_value(r, -50.0, 200, 5), 0);
        assert_eq!(slider_value(r, 999.0, 200, 5), 200);
        assert_eq!(slider_value(r, x0 + (x1 - x0) * 0.26, 200, 5) % 5, 0);
    }

    #[test]
    fn dragging_the_slider_shows_the_live_value() {
        let ui = UiState {
            expanded: Some(Section::Mic),
            volume: Some(135),
            ..Default::default()
        };
        let l = layout(&model(), &ui);
        assert!(l.items.iter().any(|i| matches!(
            i.element,
            Element::Slider {
                value: 135,
                enabled: true,
                ..
            }
        )));
    }
}
