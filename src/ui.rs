//! Nyades Liquid Glass UI shell, spring animator, shared Apple-HIG controls,
//! floating sidebar rail (no side accent bars), and free-floating header bar.

pub mod overlays;
pub mod pages;

use crate::canvas::{Accessibility, Canvas, Font, GlassCorner, GlassKind, Rect};
use crate::config::{OverrideMode, Settings, UI_SCALE_STOPS};
use crate::native::{InputState, Key};
use crate::runtime::AppSnapshot;
use crate::theme::{self, Theme};
use std::cell::RefCell;
use std::time::{Duration, Instant};

pub const RAIL_W: f32 = 216.0;
pub const HEADER_H: f32 = 62.0;

// ── 2nd-Order Underdamped Harmonic Spring Animator (0% idle CPU when settled) ──

struct AnimBank {
    dt: f32,
    still: bool,
    active: bool,
    frame: u64,
    entries: Vec<(u64, f32, u64)>,
    springs: Vec<(u64, f32, f32, u64)>,
}

impl AnimBank {
    const fn new() -> Self {
        Self {
            dt: 0.016,
            still: false,
            active: false,
            frame: 0,
            entries: Vec::new(),
            springs: Vec::new(),
        }
    }
}

thread_local! {
    static ANIM: RefCell<AnimBank> = const { RefCell::new(AnimBank::new()) };
}

fn anim_begin(dt: f32, still: bool) {
    ANIM.with(|b| {
        let mut bank = b.borrow_mut();
        bank.dt = dt.clamp(0.001, 0.032);
        bank.still = still;
        bank.active = false;
        bank.frame = bank.frame.wrapping_add(1);
    });
}

fn anim_end() -> bool {
    ANIM.with(|b| {
        let mut bank = b.borrow_mut();
        let cur = bank.frame;
        bank.entries.retain(|e| cur.wrapping_sub(e.2) <= 2);
        bank.springs.retain(|s| cur.wrapping_sub(s.3) <= 2);
        bank.active
    })
}

#[allow(clippy::too_many_arguments)]
pub fn integrate_spring(
    pos: &mut f32,
    vel: &mut f32,
    target: f32,
    dt: f32,
    stiffness: f32,
    damping: f32,
    eps: f32,
    still: bool,
) -> bool {
    let vel_eps = eps * 8.0;
    if still || ((*pos - target).abs() <= eps && vel.abs() <= vel_eps) {
        *pos = target;
        *vel = 0.0;
        return false;
    }
    let h = dt.clamp(0.001, 0.032) * 0.5;
    for _ in 0..2 {
        let acc = stiffness * (target - *pos) - damping * *vel;
        *vel += acc * h;
        *pos += *vel * h;
    }
    if (*pos - target).abs() <= eps && vel.abs() <= vel_eps {
        *pos = target;
        *vel = 0.0;
        false
    } else {
        true
    }
}

pub fn spring_peek(key: u64) -> Option<f32> {
    ANIM.with(|b| b.borrow().springs.iter().find(|s| s.0 == key).map(|s| s.1))
}

pub fn anim_peek(key: u64) -> Option<f32> {
    ANIM.with(|b| b.borrow().entries.iter().find(|e| e.0 == key).map(|e| e.1))
}

fn spring_step_inner(
    key: u64,
    target: f32,
    stiffness: f32,
    damping: f32,
    eps: f32,
    snap_now: bool,
) -> (f32, f32) {
    ANIM.with(|b| {
        let mut bank = b.borrow_mut();
        let cur_frame = bank.frame;
        let still = bank.still;
        let dt = bank.dt;
        let mut active = false;
        let out = if let Some(entry) = bank.springs.iter_mut().find(|s| s.0 == key) {
            entry.3 = cur_frame;
            if snap_now {
                entry.1 = target;
                entry.2 = 0.0;
            } else {
                active = integrate_spring(
                    &mut entry.1,
                    &mut entry.2,
                    target,
                    dt,
                    stiffness,
                    damping,
                    eps,
                    still,
                );
            }
            (entry.1, entry.2)
        } else {
            bank.springs.push((key, target, 0.0, cur_frame));
            (target, 0.0)
        };
        if active {
            bank.active = true;
        }
        out
    })
}

pub fn spring_step(key: u64, target: f32, stiffness: f32, damping: f32) -> (f32, f32) {
    spring_step_inner(key, target, stiffness, damping, 0.002, false)
}

pub fn spring_step_snap(
    key: u64,
    target: f32,
    stiffness: f32,
    damping: f32,
    snap_now: bool,
) -> (f32, f32) {
    spring_step_inner(key, target, stiffness, damping, 0.002, snap_now)
}

pub fn spring_step_px(
    key: u64,
    target: f32,
    stiffness: f32,
    damping: f32,
    snap_now: bool,
) -> (f32, f32) {
    spring_step_inner(key, target, stiffness, damping, 0.15, snap_now)
}

pub fn anim_step(key: u64, target: f32, rate: f32) -> f32 {
    ANIM.with(|b| {
        let mut bank = b.borrow_mut();
        let cur_frame = bank.frame;
        let still = bank.still;
        let dt = bank.dt;
        let mut active = false;
        let out = if let Some(entry) = bank.entries.iter_mut().find(|e| e.0 == key) {
            entry.2 = cur_frame;
            if still || (entry.1 - target).abs() < 0.003 {
                entry.1 = target;
            } else {
                entry.1 += (target - entry.1) * (1.0 - (-rate * dt).exp());
                if (entry.1 - target).abs() < 0.003 {
                    entry.1 = target;
                } else {
                    active = true;
                }
            }
            entry.1
        } else {
            bank.entries.push((key, target, cur_frame));
            target
        };
        if active {
            bank.active = true;
        }
        out
    })
}

pub fn anim_step_from(key: u64, init: f32, target: f32, rate: f32) -> f32 {
    ANIM.with(|b| {
        let mut bank = b.borrow_mut();
        let cur_frame = bank.frame;
        let still = bank.still;
        let dt = bank.dt;
        let mut active = false;
        let out = if let Some(entry) = bank.entries.iter_mut().find(|e| e.0 == key) {
            entry.2 = cur_frame;
            if still || (entry.1 - target).abs() < 0.003 {
                entry.1 = target;
            } else {
                entry.1 += (target - entry.1) * (1.0 - (-rate * dt).exp());
                if (entry.1 - target).abs() < 0.003 {
                    entry.1 = target;
                } else {
                    active = true;
                }
            }
            entry.1
        } else {
            let start = if still { target } else { init };
            bank.entries.push((key, start, cur_frame));
            if !still && (start - target).abs() >= 0.003 {
                active = true;
            }
            start
        };
        if active {
            bank.active = true;
        }
        out
    })
}

pub fn anim_key(salt: u64, r: Rect) -> u64 {
    let x = (r.x.round() as i32 as u64) & 0xFFFF;
    let y = (r.y.round() as i32 as u64) & 0xFFFF;
    let w = (r.w.round() as i32 as u64) & 0xFFFF;
    (salt << 32) ^ (x << 16) ^ y ^ (w << 8)
}

pub fn scale_stop_labels() -> Vec<String> {
    UI_SCALE_STOPS.iter().map(|s| format!("{s}%")).collect()
}

// ── Navigation, Overlays, Actions & Paint Tokens ──

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Page {
    Overview = 0,
    Audio = 1,
    Sensor = 2,
    Log = 3,
    Startup = 4,
}

impl Page {
    pub const ALL: [Page; 5] = [
        Page::Overview,
        Page::Audio,
        Page::Sensor,
        Page::Log,
        Page::Startup,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Page::Overview => "Overview",
            Page::Audio => "Audio Routing",
            Page::Sensor => "Proximity Sensor",
            Page::Log => "Activity Log",
            Page::Startup => "Startup & App",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Page::Overview => "Bigscreen Beyond Audio",
            Page::Audio => "Audio Routing",
            Page::Sensor => "Proximity Sensor",
            Page::Log => "Activity Log",
            Page::Startup => "Startup & App",
        }
    }

    pub fn nav_y(self) -> f32 {
        match self {
            Page::Overview => 108.0,
            Page::Audio => 148.0,
            Page::Sensor => 188.0,
            Page::Log => 228.0,
            Page::Startup => 294.0,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Overlay {
    None = 0,
    Appearance = 1,
    Options = 2,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EditField {
    CustomHex,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Startup {
    Checking,
    Enabled(bool),
    Unavailable,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UiAction {
    None,
    Hide,
    Minimize,
    DragWindow,
    Quit,
    ToggleWindowsStartup,
    ToggleSteamVrStartup,
    CalibrateOffHead,
    ResetFactoryThreshold,
    RestoreAudioNow,
    RefreshAudio,
    ClearLogs,
    CopyDiagnostics,
    CopyScreenshot,
    OpenSettingsFolder,
    CopyExePath,
}

#[derive(Clone, Copy, Debug)]
pub struct Paint {
    pub bg: u32,
    pub panel: u32,
    pub sidebar: u32,
    pub raised: u32,
    pub fg: u32,
    pub muted: u32,
    pub line: u32,
    pub edge: u32,
    pub accent: u32,
    pub family: u32,
    pub custom_border: bool,
    pub ok: u32,
    pub warn: u32,
    pub err: u32,
    pub dark: bool,
    pub solid: bool,
    pub still: bool,
}

impl Paint {
    pub fn from_theme(theme: Theme, acc: Accessibility, layered: bool) -> Self {
        let [bg, panel, fg, accent, sidebar, raised, edge, family] = theme.resolved_colors();
        let dark = theme::is_dark(bg);
        let solid = theme.reduce_transparency || acc.solid || acc.high_contrast || !layered;
        let still = theme.reduce_motion || acc.still || acc.high_contrast;
        let custom_border = theme.has_custom_border();
        let muted = theme::blend(fg, panel, if dark { 0.32 } else { 0.40 });
        let line = if custom_border {
            theme::blend(panel, edge, 0.56)
        } else {
            theme::blend(panel, fg, if dark { 0.16 } else { 0.14 })
        };
        // Fixed semantic tokens (NEVER affected by Accent Hue Shift!)
        let ok = if dark { 0x34_d399 } else { 0x0f_9d58 };
        let warn = if dark { 0xfb_bf24 } else { 0xb4_5309 };
        let err = if dark { 0xf8_7171 } else { 0xdc_2626 };
        Self {
            bg,
            panel,
            sidebar,
            raised,
            fg,
            muted,
            line,
            edge,
            accent,
            family,
            custom_border,
            ok,
            warn,
            err,
            dark,
            solid,
            still,
        }
    }
}

pub struct ActiveEdit {
    pub field: EditField,
    pub text: String,
    pub original: String,
    pub cursor: usize,
    pub anchor: usize,
    pub drag_selecting: bool,
    pub caret_blink_at: Instant,
}

impl ActiveEdit {
    pub fn selection(&self) -> (usize, usize) {
        let a = self.anchor.min(self.text.len());
        let c = self.cursor.min(self.text.len());
        (a.min(c), a.max(c))
    }

    pub fn delete_selection(&mut self) -> bool {
        let (lo, hi) = self.selection();
        if lo < hi {
            self.text.drain(lo..hi);
            self.cursor = lo;
            self.anchor = lo;
            true
        } else {
            false
        }
    }
}

pub struct UiState {
    pub settings: Settings,
    pub page: Page,
    pub overlay: Overlay,
    pub win_startup: Startup,
    pub steamvr_startup: Startup,
    pub active_edit: Option<ActiveEdit>,
    pub drag_slider: Option<&'static str>,
    pub color_slot: usize,
    pub color_popup: Option<usize>,
    pub color_popup_backdrop_pressed: bool,
    pub picker_hsv: Option<(usize, f32, f32, f32)>,
    pub notice: String,
    pub notice_until: Option<Instant>,
    pub confirm_quit_until: Option<Instant>,
    pub lens_y: f32,
    pub lens_vel: f32,
    pub lens_at: Instant,
    pub animating: bool,
    pub focus_idx: Option<usize>,
    pub by_keyboard: bool,
    pub header_controls: Vec<Rect>,
    pub modal_rect: Option<Rect>,
    pub modal_offset: (f32, f32),
    pub modal_drag_anchor: Option<(f32, f32, f32, f32)>,
    pub modal_backdrop_pressed: bool,
    pub last_hover_ibeam: bool,
    pub last_hover_hand: bool,
    pub hover_input_this_frame: bool,
    pub input_hit_this_frame: bool,
    pub caret_blink_visible: bool,
    pub log_scroll: f32,
    pub out_list_scroll: f32,
    pub in_list_scroll: f32,
    pub scroll_drag: Option<(&'static str, f32, f32)>,
    pub offset_secs: i64,
}

impl UiState {
    pub fn new(settings: Settings, offset_secs: i64) -> Self {
        Self {
            settings,
            page: Page::Overview,
            overlay: Overlay::None,
            win_startup: Startup::Checking,
            steamvr_startup: Startup::Checking,
            active_edit: None,
            drag_slider: None,
            color_slot: 3,
            color_popup: None,
            color_popup_backdrop_pressed: false,
            picker_hsv: None,
            notice: String::new(),
            notice_until: None,
            confirm_quit_until: None,
            lens_y: Page::Overview.nav_y(),
            lens_vel: 0.0,
            lens_at: Instant::now(),
            animating: false,
            focus_idx: None,
            by_keyboard: false,
            header_controls: Vec::new(),
            modal_rect: None,
            modal_offset: (0.0, 0.0),
            modal_drag_anchor: None,
            modal_backdrop_pressed: false,
            last_hover_ibeam: false,
            last_hover_hand: false,
            hover_input_this_frame: false,
            input_hit_this_frame: false,
            caret_blink_visible: true,
            log_scroll: 0.0,
            out_list_scroll: 0.0,
            in_list_scroll: 0.0,
            scroll_drag: None,
            offset_secs,
        }
    }

    pub fn set_notice(&mut self, msg: impl Into<String>, now: Instant) {
        self.notice = msg.into();
        self.notice_until = Some(now + Duration::from_secs(4));
    }

    pub fn tick(&mut self, now: Instant) -> bool {
        let mut changed = false;
        if self.notice_until.is_some_and(|t| now >= t) {
            self.notice.clear();
            self.notice_until = None;
            changed = true;
        }
        if self.confirm_quit_until.is_some_and(|t| now >= t) {
            self.confirm_quit_until = None;
            changed = true;
        }
        if let Some(ed) = &self.active_edit {
            let phase = self.settings.theme.reduce_motion
                || ed.drag_selecting
                || ((now.saturating_duration_since(ed.caret_blink_at).as_millis() / 530) % 2) == 0;
            if phase != self.caret_blink_visible {
                self.caret_blink_visible = phase;
                changed = true;
            }
        }
        changed
    }

    pub fn wants_animation(&self) -> bool {
        (self.lens_y - self.page.nav_y()).abs() > 0.15
            || self.lens_vel.abs() > 1.2
            || self.animating
            || self.drag_slider.is_some()
            || self.modal_drag_anchor.is_some()
            || self.scroll_drag.is_some()
    }

    pub fn go(&mut self, page: Page) {
        if self.page != page {
            self.commit_edit();
            self.page = page;
            self.focus_idx = None;
            self.log_scroll = 0.0;
        }
    }

    pub fn step_scale(&mut self, delta: i32, now: Instant) -> bool {
        let next = crate::config::step_ui_scale(self.settings.ui_scale, delta);
        if next != self.settings.ui_scale {
            self.settings.ui_scale = next;
            self.set_notice(format!("UI scale {next}%"), now);
            true
        } else {
            false
        }
    }

    pub fn begin_edit(&mut self, field: EditField, initial: String, now: Instant) {
        let len = initial.len();
        self.caret_blink_visible = true;
        self.active_edit = Some(ActiveEdit {
            field,
            original: initial.clone(),
            text: initial,
            cursor: len,
            anchor: 0,
            drag_selecting: false,
            caret_blink_at: now,
        });
    }

    pub fn commit_edit(&mut self) {
        let Some(ed) = self.active_edit.take() else {
            return;
        };
        if ed.field == EditField::CustomHex {
            let hex = ed.text.trim().trim_start_matches('#');
            if hex.len() == 6
                && let Ok(val) = u32::from_str_radix(hex, 16)
            {
                let slot = self.color_slot.min(theme::COLOR_SLOT_COUNT - 1);
                self.settings.theme.set_color_slot(slot, val);
                let (h, s, v) = theme::rgb_to_hsv(val);
                self.picker_hsv = Some((slot, h, s, v));
            }
        }
    }

    fn apply_live_hex(&mut self) {
        let Some(ed) = &self.active_edit else { return };
        if ed.field == EditField::CustomHex {
            let hex = ed.text.trim().trim_start_matches('#');
            if hex.len() == 6
                && let Ok(val) = u32::from_str_radix(hex, 16)
            {
                let slot = self.color_slot.min(theme::COLOR_SLOT_COUNT - 1);
                self.settings.theme.set_color_slot(slot, val);
                let (h, s, v) = theme::rgb_to_hsv(val);
                self.picker_hsv = Some((slot, h, s, v));
            }
        }
    }

    pub fn on_char(&mut self, ch: char, now: Instant) {
        if let Some(ed) = &mut self.active_edit {
            if !(ch.is_ascii_hexdigit() || ch == '#') {
                return;
            }
            ed.delete_selection();
            if ed.text.len() < 7 {
                let pos = ed.cursor.min(ed.text.len());
                ed.text.insert(pos, ch);
                ed.cursor = pos + ch.len_utf8();
                ed.anchor = ed.cursor;
                ed.caret_blink_at = now;
                self.caret_blink_visible = true;
                self.apply_live_hex();
            }
        }
    }

    pub fn on_key(&mut self, key: Key, clipboard: Option<&str>, now: Instant) -> UiAction {
        if let Some(ed) = &mut self.active_edit {
            self.caret_blink_visible = true;
            match key {
                Key::Escape => {
                    let prev = self.active_edit.take();
                    if let Some(ed) = prev {
                        let hex = ed.original.trim().trim_start_matches('#');
                        if hex.len() == 6
                            && let Ok(val) = u32::from_str_radix(hex, 16)
                        {
                            let slot = self.color_slot.min(theme::COLOR_SLOT_COUNT - 1);
                            self.settings.theme.set_color_slot(slot, val);
                        }
                    }
                    return UiAction::None;
                }
                Key::Enter => {
                    self.commit_edit();
                    return UiAction::None;
                }
                Key::Backspace => {
                    if !ed.delete_selection() && ed.cursor > 0 {
                        ed.cursor -= 1;
                        ed.text.remove(ed.cursor);
                        ed.anchor = ed.cursor;
                    }
                    ed.caret_blink_at = now;
                    self.apply_live_hex();
                    return UiAction::None;
                }
                Key::Delete => {
                    if !ed.delete_selection() && ed.cursor < ed.text.len() {
                        ed.text.remove(ed.cursor);
                        ed.anchor = ed.cursor;
                    }
                    ed.caret_blink_at = now;
                    self.apply_live_hex();
                    return UiAction::None;
                }
                Key::SelectAll => {
                    ed.anchor = 0;
                    ed.cursor = ed.text.len();
                    return UiAction::None;
                }
                Key::Paste => {
                    if let Some(clip) = clipboard {
                        ed.delete_selection();
                        for ch in clip.chars().filter(|c| c.is_ascii_hexdigit() || *c == '#').take(7) {
                            if ed.text.len() < 7 {
                                ed.text.push(ch);
                            }
                        }
                        ed.cursor = ed.text.len();
                        ed.anchor = ed.cursor;
                        self.apply_live_hex();
                    }
                    return UiAction::None;
                }
                _ => return UiAction::None,
            }
        }

        match key {
            Key::Escape => {
                if self.color_popup.is_some() {
                    self.color_popup = None;
                    UiAction::None
                } else if self.overlay != Overlay::None {
                    self.overlay = Overlay::None;
                    self.focus_idx = None;
                    UiAction::None
                } else {
                    UiAction::Hide
                }
            }
            Key::NextPage if self.overlay == Overlay::None => {
                let idx = Page::ALL.iter().position(|&p| p == self.page).unwrap_or(0);
                self.by_keyboard = true;
                self.go(Page::ALL[(idx + 1) % Page::ALL.len()]);
                UiAction::None
            }
            Key::PreviousPage if self.overlay == Overlay::None => {
                let idx = Page::ALL.iter().position(|&p| p == self.page).unwrap_or(0);
                self.by_keyboard = true;
                self.go(Page::ALL[(idx + Page::ALL.len() - 1) % Page::ALL.len()]);
                UiAction::None
            }
            Key::ScaleUp => {
                self.step_scale(1, now);
                UiAction::None
            }
            Key::ScaleDown => {
                self.step_scale(-1, now);
                UiAction::None
            }
            Key::ScaleReset => {
                self.settings.ui_scale = 100;
                self.set_notice("UI scale reset to 100%", now);
                UiAction::None
            }
            Key::Screenshot => UiAction::CopyScreenshot,
            Key::Tab | Key::BackTab => {
                self.by_keyboard = true;
                let step = if key == Key::Tab { 1isize } else { -1 };
                self.focus_idx = Some(match self.focus_idx {
                    None => 0,
                    Some(i) => i.saturating_add_signed(step),
                });
                UiAction::None
            }
            _ => UiAction::None,
        }
    }

    pub fn draw(
        &mut self,
        cv: &mut Canvas,
        snap: &AppSnapshot,
        inp: InputState,
        layered: bool,
    ) -> UiAction {
        if inp.pressed || inp.clicked {
            self.by_keyboard = false;
        }
        self.hover_input_this_frame = false;
        self.input_hit_this_frame = false;
        if self.overlay == Overlay::None {
            self.modal_offset = (0.0, 0.0);
            self.modal_drag_anchor = None;
            self.modal_backdrop_pressed = false;
            self.color_popup = None;
            self.color_popup_backdrop_pressed = false;
        }
        let p = Paint::from_theme(self.settings.theme, cv.accessibility, layered);
        let (wpx, hpx) = cv.size();
        let scale = cv.scale();
        let (lw, lh) = (wpx as f32 / scale, hpx as f32 / scale);

        let modal_open = self.overlay != Overlay::None;
        if !modal_open && inp.clicked {
            for page in Page::ALL {
                let cy = page.nav_y();
                if Rect::new(12.0, cy - 17.0, RAIL_W - 24.0, 34.0).contains(inp.mx, inp.my) {
                    self.go(page);
                    break;
                }
            }
        }
        let target_y = self.page.nav_y();
        let dt = inp.now.saturating_duration_since(self.lens_at).as_secs_f32();
        self.lens_at = inp.now;
        anim_begin(dt, p.still);
        let lens_moving = integrate_spring(
            &mut self.lens_y,
            &mut self.lens_vel,
            target_y,
            dt,
            300.0,
            23.5,
            0.15,
            p.still,
        );
        if lens_moving {
            ANIM.with(|b| b.borrow_mut().active = true);
        }

        let skip_desktop_planes = cv.live_desktop && !p.solid;
        let need_content = !skip_desktop_planes;
        let need_surfaces = !skip_desktop_planes || modal_open;
        cv.begin_frame(
            wpx as u32,
            hpx as u32,
            scale,
            p.bg,
            need_content,
            need_surfaces,
        );

        let ch = |c: u32, n: u32| ((c >> n) & 255) as f32 / 255.0;
        let over_chrome = cv.window_active
            && !p.still
            && self.overlay == Overlay::None
            && (inp.mx < RAIL_W || inp.my < HEADER_H);

        let (pill_dot, pill_text) = match snap.override_mode {
            OverrideMode::ForceOn => (p.warn, "Force On".to_string()),
            OverrideMode::ForceOff => (p.warn, "Force Off".to_string()),
            OverrideMode::Paused => (p.muted, "Paused".to_string()),
            OverrideMode::Auto => match snap.desired_active {
                Some(true) if snap.sensor.hid_streaming => {
                    (p.ok, format!("Worn · {}", fmt_num(snap.sensor.avg_prox)))
                }
                Some(true) => (p.ok, "Worn · Active".to_string()),
                Some(false) if snap.sensor.hid_streaming => {
                    (p.muted, format!("Off-Head · {}", fmt_num(snap.sensor.avg_prox)))
                }
                Some(false) => (p.muted, "Off-Head · Gated".to_string()),
                None => (p.warn, "Waiting…".to_string()),
            },
        };
        let toolbar_w = 186.0;
        let toolbar_x = lw - 102.0 - toolbar_w;
        let pill_w = (cv.measure(Font::Semibold, 13.0, &pill_text) + 42.0).clamp(112.0, 196.0);
        let pill_x = toolbar_x - pill_w - 12.0;

        cv.glass = [
            wpx as f32,
            hpx as f32,
            scale,
            if p.dark { 1.0 } else { 0.0 },
            if p.solid {
                1.0
            } else {
                f32::from(self.settings.theme.background_opacity) / 100.0
            },
            if cv.window_active { 1.0 } else { 0.0 },
            self.lens_y,
            if over_chrome {
                if inp.down { 1.0 } else { 0.62 }
            } else {
                0.0
            },
            ch(p.accent, 16),
            ch(p.accent, 8),
            ch(p.accent, 0),
            f32::from(self.settings.theme.background_blur) / 100.0,
            ch(p.edge, 16),
            ch(p.edge, 8),
            ch(p.edge, 0),
            if p.custom_border { 0.92 } else { 0.0 },
            RAIL_W,
            toolbar_x + toolbar_w * 0.5,
            toolbar_w * 0.5,
            inp.my,
            inp.mx,
            if p.solid { 1.0 } else { 0.0 },
            pill_x + pill_w * 0.5,
            pill_w * 0.5,
            f32::from(self.settings.theme.glass_refraction) / 100.0,
            f32::from(self.settings.theme.glass_dispersion) / 100.0,
            f32::from(self.settings.theme.glass_depth) / 100.0,
            0.0,
            0.0,
            ch(p.bg, 16),
            ch(p.bg, 8),
            ch(p.bg, 0),
        ];

        if need_content && !p.solid {
            cv.ambient_wash(140.0, 120.0, 360.0, p.accent, if p.dark { 22 } else { 14 });
            cv.ambient_wash(lw - 180.0, lh - 120.0, 420.0, p.family, if p.dark { 18 } else { 11 });
            cv.ambient_wash(lw * 0.55, 80.0, 300.0, p.accent, if p.dark { 12 } else { 8 });
        }

        cv.begin_ink_layer(!p.solid);
        if modal_open && skip_desktop_planes {
            if let Some(clip) = overlays::modal_backdrop_clip(self, lw, lh) {
                cv.set_surface_clip(clip);
            }
        }

        let bg_inp = if modal_open {
            InputState {
                mx: -999.0,
                my: -999.0,
                pressed: false,
                down: false,
                clicked: false,
                wheel: 0.0,
                ctrl: false,
                now: inp.now,
            }
        } else {
            inp
        };

        // Floating Sidebar Rail + Elastic ActiveBlob Capsule (NO side accent bars!)
        let lens_speed = self.lens_vel.abs();
        let lens_motion = (lens_speed / 900.0).clamp(0.0, 1.0);
        let lens_stretch_y = (lens_speed * 0.014).min(15.0);
        let lens_pinch_x = lens_motion * 2.8;
        let blob_r = Rect::new(
            12.0 + lens_pinch_x * 0.5,
            self.lens_y - 17.0 - lens_stretch_y * 0.5,
            (RAIL_W - 24.0) - lens_pinch_x,
            34.0 + lens_stretch_y,
        );

        if p.solid {
            cv.rounded(Rect::new(0.0, 0.0, RAIL_W, lh), 8.0, p.sidebar, 255);
            cv.rounded(
                blob_r,
                11.0,
                theme::blend(p.sidebar, p.accent, if p.dark { 0.22 } else { 0.16 }),
                255,
            );
            cv.rounded(Rect::new(toolbar_x, 14.0, toolbar_w, 36.0), 18.0, p.raised, 255);
            cv.ring_alpha(Rect::new(toolbar_x, 14.0, toolbar_w, 36.0), 18.0, 1.0, p.line, 255);
            cv.rounded(Rect::new(pill_x, 14.0, pill_w, 36.0), 18.0, p.raised, 255);
            cv.ring_alpha(Rect::new(pill_x, 14.0, pill_w, 36.0), 18.0, 1.0, p.line, 255);
        } else {
            let rail_hov = anim_step(
                0x51de_ba01,
                if bg_inp.mx >= 0.0 && bg_inp.mx <= RAIL_W { 0.45 } else { 0.0 },
                14.0,
            );
            cv.push_glass(
                Rect::new(0.0, 0.0, RAIL_W, lh),
                8.0,
                GlassCorner::Squircle,
                GlassKind::Sidebar,
                0,
                p.sidebar,
                0.42,
                rail_hov,
                0.0,
                0.0,
                1.0,
            );
            let blob_in = blob_r.contains(bg_inp.mx, bg_inp.my);
            let blob_hov = anim_step(0x51de_b10b, if blob_in { 1.0 } else { 0.0 }, 20.0);
            let blob_prs = anim_step(0x51de_b10c, if blob_in && bg_inp.down { 1.0 } else { 0.0 }, 30.0);
            let blob_tint = theme::blend(p.sidebar, p.accent, if p.dark { 0.34 } else { 0.24 });
            cv.push_glass(
                blob_r.inflate(-1.0 * blob_prs),
                11.0,
                GlassCorner::Capsule,
                GlassKind::ActiveBlob,
                2,
                blob_tint,
                0.56 - 0.22 * lens_motion,
                blob_hov.max(0.95 * lens_motion),
                blob_prs,
                1.0,
                1.0 + 0.55 * lens_motion + 0.16 * blob_prs,
            );
        }

        let mut action = self.draw_sidebar(cv, p, snap, lh, bg_inp);
        let hdr_act = self.draw_header(
            cv,
            p,
            lw,
            toolbar_x,
            toolbar_w,
            pill_x,
            pill_w,
            pill_dot,
            &pill_text,
            bg_inp,
        );
        if hdr_act != UiAction::None && action == UiAction::None {
            action = hdr_act;
        }

        let content_rect = Rect::new(
            RAIL_W + 24.0,
            HEADER_H + 14.0,
            lw - RAIL_W - 48.0,
            lh - HEADER_H - 28.0,
        );
        let page_act = match self.page {
            Page::Overview => pages::draw_overview(cv, p, self, snap, content_rect, bg_inp),
            Page::Audio => pages::draw_audio(cv, p, self, snap, content_rect, bg_inp),
            Page::Sensor => pages::draw_sensor(cv, p, self, snap, content_rect, bg_inp),
            Page::Log => pages::draw_log(cv, p, self, snap, content_rect, bg_inp),
            Page::Startup => pages::draw_startup(cv, p, self, content_rect, bg_inp),
        };
        if page_act != UiAction::None && action == UiAction::None {
            action = page_act;
        }

        // Toast notification capsule
        if !self.notice.is_empty() && !modal_open {
            let tw = (cv.measure(Font::Semibold, 12.5, &self.notice) + 28.0).clamp(140.0, 460.0);
            let toast = Rect::new(lw - tw - 24.0, lh - 40.0, tw, 28.0);
            if p.solid {
                cv.rounded_ink(toast, 14.0, p.panel, 240);
                cv.ring_alpha(toast, 14.0, 1.0, p.accent, 190);
            } else {
                cv.push_glass(
                    toast,
                    14.0,
                    GlassCorner::Capsule,
                    GlassKind::Capsule,
                    3,
                    p.panel,
                    0.62,
                    0.0,
                    0.0,
                    1.0,
                    1.0,
                );
            }
            cv.text_clip(Font::Semibold, 12.5, toast, p.fg, &self.notice, true);
        }

        self.modal_rect = None;
        if modal_open {
            let ov_act = overlays::draw(cv, p, self, lw, lh, inp);
            if ov_act != UiAction::None {
                action = ov_act;
            }
        }

        if inp.pressed && !self.input_hit_this_frame && self.active_edit.is_some() {
            self.commit_edit();
        }

        if !inp.down {
            self.drag_slider = None;
            self.modal_drag_anchor = None;
            self.modal_backdrop_pressed = false;
            self.color_popup_backdrop_pressed = false;
            self.scroll_drag = None;
            if let Some(ed) = &mut self.active_edit {
                ed.drag_selecting = false;
            }
        }
        self.animating = anim_end();

        self.last_hover_ibeam = self.hover_input_this_frame;
        self.last_hover_hand =
            !self.last_hover_ibeam && cv.controls.iter().any(|r| r.contains(inp.mx, inp.my));

        if self.by_keyboard && !cv.controls.is_empty() {
            let idx = self.focus_idx.unwrap_or(0) % cv.controls.len();
            self.focus_idx = Some(idx);
            let fr = cv.controls[idx];
            cv.ring(fr.inflate(1.5), (fr.h * 0.35).min(12.0), 1.8, p.accent);
        }

        action
    }

    fn draw_sidebar(
        &mut self,
        cv: &mut Canvas,
        p: Paint,
        snap: &AppSnapshot,
        lh: f32,
        inp: InputState,
    ) -> UiAction {
        let mut act = UiAction::None;
        let ink = if p.dark { 0xf7_f7fa } else { 0x16_1820 };
        let muted = if p.dark { 0x9c_a0ad } else { 0x5c_6170 };

        draw_brand_visor(cv, 20.0, 20.0, p.accent, p.ok);
        cv.text(Font::Semibold, 16.0, 50.0, 21.5, ink, "Beyond Audio");

        cv.text(Font::Semibold, 11.0, 22.0, 70.0, muted, "CONTROL");
        cv.text(Font::Semibold, 11.0, 22.0, 256.0, muted, "SYSTEM");

        // Gliding Liquid Glass hover pill on inactive nav rows
        let mut hov_y = None;
        for page in Page::ALL {
            let cy = page.nav_y();
            let r = Rect::new(12.0, cy - 17.0, RAIL_W - 24.0, 34.0);
            if r.contains(inp.mx, inp.my) && self.page != page {
                hov_y = Some(cy);
                break;
            }
        }
        let prev_vis = anim_peek(0x51de_4001).unwrap_or(0.0);
        let hov_vis = anim_step(0x51de_4001, if hov_y.is_some() { 1.0 } else { 0.0 }, 22.0);
        let hov_pt = anim_step(
            0x51de_4003,
            if hov_y.is_some() && inp.down { 1.0 } else { 0.0 },
            32.0,
        );
        let target = hov_y
            .or_else(|| spring_peek(0x51de_4002))
            .unwrap_or(self.page.nav_y());
        let (hy, hvel) = spring_step_px(
            0x51de_4002,
            target,
            360.0,
            27.0,
            hov_y.is_some() && prev_vis <= 0.02,
        );
        if hov_vis > 0.01 {
            let stretch = (hvel.abs() * 0.008).min(7.0);
            let hr = Rect::new(12.0, hy - 17.0 - stretch * 0.5, RAIL_W - 24.0, 34.0 + stretch)
                .inflate(-0.8 * hov_pt);
            if p.solid {
                cv.rounded(hr, 10.0, ink, ((15.0 + 17.0 * hov_pt) * hov_vis) as u8);
            } else {
                cv.push_glass(
                    hr,
                    10.0,
                    GlassCorner::Squircle,
                    GlassKind::Button,
                    1,
                    p.raised,
                    0.34 * hov_vis,
                    hov_vis,
                    hov_pt,
                    0.0,
                    0.85,
                );
            }
        }

        for page in Page::ALL {
            let cy = page.nav_y();
            let r = Rect::new(12.0, cy - 17.0, RAIL_W - 24.0, 34.0);
            cv.register(r);
            let prox = 1.0 - ((cy - self.lens_y).abs() / 34.0).clamp(0.0, 1.0);
            let icon_col = theme::blend(
                theme::blend(muted, ink, 0.25),
                theme::blend(p.accent, ink, 0.22),
                prox,
            );
            draw_nav_icon(cv, page, 24.0, cy - 8.0, icon_col);
            cv.text_clip(
                if prox > 0.5 { Font::Semibold } else { Font::Regular },
                13.5,
                Rect::new(48.0, cy - 12.0, 134.0, 24.0),
                ink,
                page.label(),
                false,
            );
            if page == Page::Sensor && (snap.sensor.hid_streaming || snap.sensor.openvr_connected) {
                cv.dot(
                    RAIL_W - 24.0,
                    cy,
                    3.2,
                    if snap.sensor.effective_worn == Some(true) {
                        p.ok
                    } else {
                        muted
                    },
                );
            } else if page == Page::Audio && snap.audio.last_error.is_some() {
                cv.dot(RAIL_W - 24.0, cy, 3.2, p.err);
            } else if page == Page::Startup
                && (matches!(self.win_startup, Startup::Enabled(true))
                    || matches!(self.steamvr_startup, Startup::Enabled(true)))
            {
                cv.dot(RAIL_W - 24.0, cy, 3.2, p.ok);
            }
        }

        // Quiet bottom hardware status footer
        let sep_y = lh - 88.0;
        cv.fill_ink(Rect::new(18.0, sep_y, RAIL_W - 36.0, 1.0), ink, 34);

        let status_dot = if snap.audio.last_error.is_some() {
            p.err
        } else if snap.sensor.hid_streaming || snap.sensor.openvr_connected {
            p.ok
        } else {
            p.warn
        };
        cv.dot(26.0, sep_y + 20.0, 3.6, status_dot);
        cv.text_clip(
            Font::Semibold,
            13.0,
            Rect::new(36.0, sep_y + 9.0, 108.0, 22.0),
            ink,
            snap.sensor.active_source,
            false,
        );
        let rate_str = if snap.sensor.hid_streaming && snap.sensor.hid_rate_hz > 0.05 {
            format!("{:.1} Hz", snap.sensor.hid_rate_hz)
        } else {
            format!("v{}", env!("CARGO_PKG_VERSION"))
        };
        cv.text_right(Font::Mono, 11.0, RAIL_W - 18.0, sep_y + 13.0, muted, &rate_str);

        if draw_btn(
            cv,
            p,
            Rect::new(16.0, lh - 44.0, RAIL_W - 32.0, 30.0),
            "Restore Audio",
            false,
            false,
            inp,
        ) {
            act = UiAction::RestoreAudioNow;
        }

        act
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_header(
        &mut self,
        cv: &mut Canvas,
        p: Paint,
        lw: f32,
        toolbar_x: f32,
        toolbar_w: f32,
        pill_x: f32,
        pill_w: f32,
        pill_dot: u32,
        pill_text: &str,
        inp: InputState,
    ) -> UiAction {
        let mut act = UiAction::None;
        let ink = if p.dark { 0xf7_f7fa } else { 0x16_1820 };

        cv.text(Font::Semibold, 21.5, RAIL_W + 24.0, 19.0, ink, self.page.title());
        cv.fill_ink(
            Rect::new(RAIL_W, HEADER_H, lw - RAIL_W, 1.0),
            ink,
            if p.solid { 36 } else { 24 },
        );

        let start_ctrl = cv.controls.len();

        // Live status capsule
        let pill_r = Rect::new(pill_x, 14.0, pill_w, 36.0);
        cv.register(pill_r);
        let pill_hov = pill_r.contains(inp.mx, inp.my);
        let pill_ht = anim_step(0xca01, if pill_hov { 1.0 } else { 0.0 }, 20.0);
        let pill_pt = anim_step(0xca02, if pill_hov && inp.down { 1.0 } else { 0.0 }, 32.0);
        if !p.solid {
            cv.push_glass(
                pill_r.inflate(-1.0 * pill_pt),
                18.0,
                GlassCorner::Capsule,
                GlassKind::Capsule,
                1,
                p.raised,
                0.38,
                pill_ht,
                pill_pt,
                0.0,
                1.0 + 0.14 * pill_pt,
            );
        } else if pill_ht > 0.01 {
            cv.rounded_ink(pill_r, 18.0, ink, ((15.0 + 17.0 * pill_pt) * pill_ht) as u8);
        }
        cv.dot(pill_r.x + 16.0, pill_r.y + 18.0, 3.8, pill_dot);
        cv.text_clip(
            Font::Semibold,
            13.0,
            Rect::new(pill_r.x + 25.0, pill_r.y, pill_r.w - 34.0, pill_r.h),
            ink,
            pill_text,
            false,
        );
        if pill_hov && inp.clicked {
            self.go(Page::Overview);
        }

        // Grouped action capsule: Options | Appearance
        let toolbar_r = Rect::new(toolbar_x, 14.0, toolbar_w, 36.0);
        let tb_hov = toolbar_r.contains(inp.mx, inp.my);
        let tb_ht = anim_step(0xca03, if tb_hov { 1.0 } else { 0.0 }, 18.0);
        let tb_pt = anim_step(0xca04, if tb_hov && inp.down { 1.0 } else { 0.0 }, 30.0);
        if !p.solid {
            cv.push_glass(
                toolbar_r,
                18.0,
                GlassCorner::Capsule,
                GlassKind::Capsule,
                1,
                p.raised,
                0.40,
                tb_ht,
                tb_pt,
                0.0,
                1.0 + 0.1 * tb_pt,
            );
        }
        let opt_w = 82.0;
        let opt_r = Rect::new(toolbar_x, 14.0, opt_w, 36.0);
        let app_r = Rect::new(toolbar_x + opt_w, 14.0, toolbar_w - opt_w, 36.0);
        cv.fill_ink(Rect::new(toolbar_x + opt_w, 22.0, 1.0, 20.0), ink, 36);

        let tb_items = [
            (opt_r, "Options", Overlay::Options),
            (app_r, "Appearance", Overlay::Appearance),
        ];
        let hovered_half = tb_items
            .iter()
            .find(|(r, _, _)| r.contains(inp.mx, inp.my))
            .map(|(r, _, _)| *r);
        let prev_vis = anim_peek(0xca10).unwrap_or(0.0);
        let tb_vis = anim_step(0xca10, if hovered_half.is_some() { 1.0 } else { 0.0 }, 22.0);
        let tb_prs = anim_step(
            0xca13,
            if hovered_half.is_some() && inp.down { 1.0 } else { 0.0 },
            32.0,
        );
        let snap_tb = hovered_half.is_some() && prev_vis <= 0.02;
        let tgt_x = hovered_half.map(|r| r.x).or_else(|| spring_peek(0xca11)).unwrap_or(opt_r.x);
        let tgt_w = hovered_half.map(|r| r.w).or_else(|| spring_peek(0xca12)).unwrap_or(opt_r.w);
        let (hx, hvx) = spring_step_px(0xca11, tgt_x, 380.0, 27.0, snap_tb);
        let (hw, _) = spring_step_px(0xca12, tgt_w, 380.0, 27.0, snap_tb);
        if tb_vis > 0.01 {
            let stretch = (hvx.abs() * 0.008).min(8.0);
            let min_x = toolbar_x + 2.0;
            let max_r = toolbar_x + toolbar_w - 2.0;
            let x0 = (hx + 2.0 - stretch * 0.5).clamp(min_x, max_r - 24.0);
            let x1 = (hx + hw - 2.0 + stretch * 0.5).clamp(x0 + 24.0, max_r);
            let pill_draw = Rect::new(x0, 16.0, x1 - x0, 32.0).inflate(-0.8 * tb_prs);
            if p.solid {
                cv.rounded_ink(pill_draw, 16.0, ink, ((16.0 + 18.0 * tb_prs) * tb_vis) as u8);
            } else {
                let motion = (hvx.abs() / 600.0).clamp(0.0, 1.0);
                cv.push_glass(
                    pill_draw,
                    16.0,
                    GlassCorner::Capsule,
                    GlassKind::ActiveBlob,
                    2,
                    theme::blend(p.raised, p.accent, 0.25),
                    (0.42 - 0.10 * motion) * tb_vis,
                    tb_vis,
                    tb_prs,
                    0.65 * tb_vis,
                    0.82 + 0.30 * motion + 0.16 * tb_prs,
                );
            }
        }
        for (r, label, target) in tb_items {
            cv.register(r);
            let hov = r.contains(inp.mx, inp.my);
            cv.text_clip(
                if hov { Font::Semibold } else { Font::Regular },
                13.5,
                r,
                ink,
                label,
                true,
            );
            if hov && inp.clicked {
                self.commit_edit();
                self.overlay = target;
            }
        }

        // Minimize (—) & Hide-to-Tray (×)
        let min_r = Rect::new(lw - 88.0, 14.0, 36.0, 36.0);
        let close_r = Rect::new(lw - 46.0, 14.0, 36.0, 36.0);
        for (i, (r, is_close)) in [(min_r, false), (close_r, true)].into_iter().enumerate() {
            cv.register(r);
            let hov = r.contains(inp.mx, inp.my);
            let ht = anim_step(0xca30 + i as u64, if hov { 1.0 } else { 0.0 }, 22.0);
            let pt = anim_step(0xca40 + i as u64, if hov && inp.down { 1.0 } else { 0.0 }, 34.0);
            if ht > 0.01 {
                if p.solid {
                    cv.rounded_ink(
                        r,
                        12.0,
                        if is_close { p.err } else { ink },
                        if is_close {
                            ((185.0 + 35.0 * pt) * ht) as u8
                        } else {
                            ((20.0 + 16.0 * pt) * ht) as u8
                        },
                    );
                } else {
                    cv.push_glass(
                        r.inflate(-1.1 * pt),
                        12.0,
                        GlassCorner::Squircle,
                        if is_close { GlassKind::PrimaryBtn } else { GlassKind::Button },
                        2,
                        if is_close { p.err } else { p.raised },
                        if is_close { 0.90 * ht } else { 0.45 * ht },
                        ht,
                        pt,
                        if is_close { ht } else { 0.0 },
                        0.82 + 0.16 * pt,
                    );
                }
            }
            let cx = r.x + 18.0;
            let cy = r.y + 18.0;
            let stroke_col = if is_close && hov { 0xff_ffff } else { ink };
            if is_close {
                cv.line(cx - 5.0, cy - 5.0, cx + 5.0, cy + 5.0, 1.5, stroke_col);
                cv.line(cx + 5.0, cy - 5.0, cx - 5.0, cy + 5.0, 1.5, stroke_col);
            } else {
                cv.line(cx - 5.5, cy, cx + 5.5, cy, 1.5, stroke_col);
            }
            if hov && inp.clicked {
                act = if is_close {
                    UiAction::Hide
                } else {
                    UiAction::Minimize
                };
            }
        }

        self.header_controls = cv.controls[start_ctrl..].to_vec();
        if inp.pressed
            && inp.my >= 0.0
            && inp.my < HEADER_H
            && !self.header_controls.iter().any(|r| r.contains(inp.mx, inp.my))
        {
            act = UiAction::DragWindow;
        }
        act
    }
}

// ── Shared Vector Marks & Liquid Glass Controls ──

pub fn fmt_num(n: u16) -> String {
    let s = n.to_string();
    if s.len() > 3 {
        let split = s.len() - 3;
        format!("{},{}", &s[..split], &s[split..])
    } else {
        s
    }
}

fn draw_brand_visor(cv: &mut Canvas, x: f32, y: f32, accent: u32, ok: u32) {
    let tile = Rect::new(x, y, 24.0, 24.0);
    cv.rounded_ink(tile, 7.0, 0x10_1420, 255);
    cv.ring_alpha(tile, 7.0, 1.1, accent, 220);
    let visor = Rect::new(x + 3.5, y + 7.5, 17.0, 8.5);
    cv.rounded_ink(visor, 4.0, ok, 245);
    cv.rounded_ink(Rect::new(x + 9.5, y + 13.5, 5.0, 3.0), 1.5, 0x10_1420, 255);
}

fn draw_nav_icon(cv: &mut Canvas, page: Page, x: f32, y: f32, col: u32) {
    match page {
        Page::Overview => {
            cv.ring_alpha(Rect::new(x + 1.0, y + 3.5, 14.0, 9.0), 4.0, 1.5, col, 240);
            cv.dot(x + 5.5, y + 8.0, 1.6, col);
            cv.dot(x + 10.5, y + 8.0, 1.6, col);
        }
        Page::Audio => {
            cv.rounded_ink(Rect::new(x + 2.0, y + 5.5, 4.0, 5.0), 1.0, col, 240);
            cv.line(x + 6.0, y + 5.5, x + 9.5, y + 2.8, 1.5, col);
            cv.line(x + 9.5, y + 2.8, x + 9.5, y + 13.2, 1.5, col);
            cv.line(x + 9.5, y + 13.2, x + 6.0, y + 10.5, 1.5, col);
            cv.line(x + 12.2, y + 5.2, x + 13.8, y + 8.0, 1.4, col);
            cv.line(x + 13.8, y + 8.0, x + 12.2, y + 10.8, 1.4, col);
        }
        Page::Sensor => {
            cv.dot(x + 8.0, y + 8.0, 2.2, col);
            cv.ring_alpha(Rect::new(x + 3.0, y + 3.0, 10.0, 10.0), 5.0, 1.3, col, 220);
            cv.ring_alpha(Rect::new(x, y, 16.0, 16.0), 8.0, 1.1, col, 150);
        }
        Page::Log => {
            cv.line(x + 2.0, y + 4.0, x + 14.0, y + 4.0, 1.5, col);
            cv.line(x + 2.0, y + 8.0, x + 11.5, y + 8.0, 1.5, col);
            cv.line(x + 2.0, y + 12.0, x + 13.0, y + 12.0, 1.5, col);
        }
        Page::Startup => {
            // Crisp power / launch glyph
            cv.ring_alpha(Rect::new(x + 2.0, y + 2.5, 12.0, 12.0), 6.0, 1.5, col, 230);
            cv.line(x + 8.0, y + 0.5, x + 8.0, y + 7.5, 1.7, col);
        }
    }
}

pub fn draw_card(cv: &mut Canvas, p: Paint, r: Rect) {
    let bg = if p.dark {
        theme::blend(p.panel, p.fg, 0.025)
    } else {
        p.panel
    };
    let hov_now = r.contains(cv.glass[20], cv.glass[19]);
    let ht = anim_step(anim_key(0xc001, r), if hov_now { 0.36 } else { 0.0 }, 12.0);
    cv.rounded(r, 16.0, bg, 255);
    if p.solid {
        cv.ring_alpha(r, 16.0, 1.0, p.line, 255);
    } else {
        cv.push_glass(
            r,
            16.0,
            GlassCorner::Squircle,
            GlassKind::Card,
            1,
            bg,
            0.46,
            ht,
            0.0,
            0.0,
            1.0 + 0.04 * ht,
        );
    }
}

pub fn draw_pill_badge(cv: &mut Canvas, p: Paint, r: Rect, tint: u32, label: &str) {
    let fill = theme::blend(p.panel, tint, if p.dark { 0.24 } else { 0.16 });
    cv.rounded_ink(r, r.h * 0.5, fill, 235);
    cv.ring_alpha(r, r.h * 0.5, 1.0, tint, if p.dark { 175 } else { 150 });
    let ink = theme::legible(tint, &[fill, p.panel]);
    cv.text_clip(Font::Semibold, 11.0, r, ink, label, true);
}

pub fn draw_btn(
    cv: &mut Canvas,
    p: Paint,
    r: Rect,
    label: &str,
    primary: bool,
    danger: bool,
    inp: InputState,
) -> bool {
    cv.register(r);
    let hover = r.contains(inp.mx, inp.my);
    let ht = anim_step(anim_key(0xb001, r), if hover { 1.0 } else { 0.0 }, 20.0);
    let pt = anim_step(anim_key(0xb002, r), if hover && inp.down { 1.0 } else { 0.0 }, 34.0);

    let base_fill = if danger {
        p.err
    } else if primary {
        p.accent
    } else {
        p.raised
    };
    let fill = theme::blend(
        base_fill,
        p.fg,
        (if primary || danger { 0.14 } else { 0.10 }) * ht,
    );
    let part = r.inflate(-1.35 * pt + 0.35 * ht * (1.0 - pt));
    let rad = (part.h * 0.45).min(16.0);
    if p.solid {
        if primary || danger {
            cv.rounded_ink(part, rad, fill, 255);
        } else {
            cv.rounded(part, rad, fill, 255);
            cv.ring_alpha(part, rad, 1.0, p.edge, (140.0 + 85.0 * ht) as u8);
        }
    } else {
        cv.rounded(part, rad, fill, 255);
        cv.push_glass(
            part,
            rad,
            GlassCorner::Capsule,
            if primary || danger {
                GlassKind::PrimaryBtn
            } else {
                GlassKind::Button
            },
            2,
            fill,
            if primary || danger { 0.88 } else { 0.46 },
            ht,
            pt,
            if primary || danger { 1.0 } else { 0.0 },
            0.90 + 0.12 * ht + 0.22 * pt,
        );
    }
    let col = if primary || danger {
        theme::ink(fill)
    } else {
        theme::legible(p.fg, &[fill])
    };
    cv.text_clip(
        if primary || danger || hover {
            Font::Semibold
        } else {
            Font::Regular
        },
        if r.h <= 28.0 { 12.0 } else { 13.0 },
        part,
        col,
        label,
        true,
    );
    hover && inp.clicked
}

pub fn draw_toggle(
    cv: &mut Canvas,
    p: Paint,
    r: Rect,
    label: &str,
    on: bool,
    inp: InputState,
) -> bool {
    cv.register(r);
    let hover = r.contains(inp.mx, inp.my);
    let clicked = hover && inp.clicked;
    let eff_on = if clicked { !on } else { on };
    let sw_w = 40.0;
    let sw_h = 22.0;
    let sw = Rect::new(r.x + r.w - sw_w, r.y + (r.h - sw_h) * 0.5, sw_w, sw_h);
    let (tt_raw, vel) = spring_step(
        anim_key(0x7001, r),
        if eff_on { 1.0 } else { 0.0 },
        380.0,
        26.0,
    );
    let tt = tt_raw.clamp(0.0, 1.0);
    let ht = anim_step(anim_key(0x7002, r), if hover { 1.0 } else { 0.0 }, 20.0);
    let pt = anim_step(anim_key(0x7003, r), if hover && inp.down { 1.0 } else { 0.0 }, 34.0);

    let off_col = theme::blend(p.raised, p.fg, 0.24 + 0.12 * ht);
    let base = theme::blend(off_col, p.accent, tt);
    cv.text_clip(
        Font::Semibold,
        13.0,
        Rect::new(r.x, r.y, (r.w - sw_w - 8.0).max(20.0), r.h),
        if eff_on || hover { p.fg } else { p.muted },
        label,
        false,
    );
    let sw_draw = sw.inflate(-0.6 * pt);
    if p.solid {
        cv.rounded_ink(sw_draw, sw_draw.h * 0.5, base, 255);
    } else {
        cv.push_glass(
            sw_draw,
            sw_draw.h * 0.5,
            GlassCorner::Capsule,
            if tt > 0.5 { GlassKind::PrimaryBtn } else { GlassKind::Toggle },
            2,
            base,
            0.52 + 0.34 * tt,
            ht,
            pt,
            tt,
            0.78 + 0.18 * pt,
        );
    }
    let speed = vel.abs();
    let motion = (speed / 7.5).clamp(0.0, 1.0);
    let travel = sw_w - sw_h;
    let kx = sw.x + sw_h * 0.5 + travel * tt_raw;
    let ky = sw.y + sw_h * 0.5;
    let stretch = (speed * 1.15).min(8.5) + 3.2 * pt;
    let kw = 16.8 + stretch;
    let kh = 16.8 + 1.2 * motion + 1.0 * pt;
    let knob = Rect::new(
        (kx - kw * 0.5).clamp(sw.x + 2.2, sw.x + sw.w - kw - 2.2),
        ky - kh * 0.5,
        kw,
        kh,
    );
    cv.rounded_ink(knob, kh * 0.5, 0xff_ffff, 255);
    clicked
}

pub fn draw_segment(
    cv: &mut Canvas,
    p: Paint,
    r: Rect,
    labels: &[&str],
    current: usize,
    inp: InputState,
) -> Option<usize> {
    let count = labels.len().max(1);
    let pad = 3.0;
    let cell_w = (r.w - pad * 2.0) / count as f32;

    let mut picked = None;
    for i in 0..count {
        let item = Rect::new(r.x + pad + cell_w * i as f32, r.y + pad, cell_w, r.h - pad * 2.0);
        cv.register(item);
        if item.contains(inp.mx, inp.my) && inp.clicked {
            picked = Some(i);
        }
    }
    let eff_current = picked.unwrap_or(current);
    let has_active = eff_current < count;

    let track = theme::blend(p.raised, p.panel, if p.dark { 0.45 } else { 0.35 });
    let tr_ht = anim_step(
        anim_key(0x5e01, r),
        if r.contains(inp.mx, inp.my) { 0.55 } else { 0.0 },
        16.0,
    );
    cv.rounded(r, 10.0, track, 255);
    if !p.solid {
        cv.push_glass(
            r,
            10.0,
            GlassCorner::Squircle,
            GlassKind::Segment,
            2,
            track,
            0.40,
            tr_ht,
            0.0,
            0.0,
            0.85,
        );
    }

    let slide_key = anim_key(0x5e02, r);
    let vis_key = anim_key(0x5e04, r);
    let prev_vis = anim_peek(vis_key).unwrap_or(if has_active { 1.0 } else { 0.0 });
    let pill_vis = anim_step(vis_key, if has_active { 1.0 } else { 0.0 }, 24.0);
    let target_idx = if has_active {
        eff_current as f32
    } else {
        spring_peek(slide_key).unwrap_or(0.0)
    };
    let (slide_idx, vel) = spring_step_snap(
        slide_key,
        target_idx,
        330.0,
        24.5,
        has_active && prev_vis <= 0.02,
    );

    let active_fill = if p.dark {
        theme::blend(p.raised, p.fg, 0.16)
    } else {
        0xff_ffff
    };

    if pill_vis > 0.01 {
        let speed = vel.abs();
        let motion = (speed / 9.0).clamp(0.0, 1.0);
        let stretch_x = (speed * 2.2).min(cell_w * 0.34);
        let swell_y = motion * 2.2;
        let raw_x = r.x + pad + cell_w * slide_idx - stretch_x * 0.5;
        let raw_w = cell_w + stretch_x;
        let min_x = r.x + 1.0;
        let max_right = r.x + r.w - 1.0;
        let x0 = raw_x.clamp(min_x, (max_right - 12.0).max(min_x));
        let x1 = (raw_x + raw_w).clamp(x0 + 12.0, max_right);
        let active_pill = Rect::new(x0, r.y + pad - swell_y * 0.5, x1 - x0, r.h - pad * 2.0 + swell_y);
        let ap_hov = active_pill.contains(inp.mx, inp.my);
        let ap_pt = anim_step(anim_key(0x5e03, r), if ap_hov && inp.down { 1.0 } else { 0.0 }, 32.0);
        let ap_draw = active_pill.inflate(-0.8 * ap_pt);
        if p.solid {
            cv.rounded_ink(ap_draw, 7.5, active_fill, (255.0 * pill_vis) as u8);
        } else {
            cv.push_glass(
                ap_draw,
                7.5,
                GlassCorner::Squircle,
                GlassKind::ActiveBlob,
                2,
                theme::blend(active_fill, p.accent, if p.dark { 0.22 } else { 0.12 }),
                (0.62 - 0.18 * motion) * pill_vis,
                (if ap_hov { 0.85_f32 } else { 0.25_f32 }).max(0.95 * motion) * pill_vis,
                ap_pt,
                pill_vis,
                0.86 + 0.52 * motion + 0.18 * ap_pt,
            );
        }
        cv.rounded_ink(
            Rect::new(
                ap_draw.x + ap_draw.w * 0.34,
                ap_draw.y + ap_draw.h - 2.4,
                ap_draw.w * 0.32,
                1.8,
            ),
            0.9,
            theme::legible(p.accent, &[active_fill]),
            (255.0 * pill_vis) as u8,
        );
    }

    for (i, &lbl) in labels.iter().enumerate() {
        let item = Rect::new(r.x + pad + cell_w * i as f32, r.y + pad, cell_w, r.h - pad * 2.0);
        let prox = if has_active {
            (1.0 - (i as f32 - slide_idx).abs()).clamp(0.0, 1.0) * pill_vis
        } else {
            0.0
        };
        let col_idle = theme::legible(p.fg, &[track]);
        let col_act = theme::legible(p.fg, &[active_fill]);
        let col = theme::blend(col_idle, col_act, prox);
        cv.text_clip(
            if prox > 0.5 { Font::Semibold } else { Font::Regular },
            if r.h <= 28.0 { 11.5 } else { 12.5 },
            item,
            col,
            lbl,
            true,
        );
    }
    picked
}

#[allow(clippy::too_many_arguments)]
pub fn draw_slider(
    ui: &mut UiState,
    cv: &mut Canvas,
    p: Paint,
    id: &'static str,
    r: Rect,
    label: &str,
    value_text: &str,
    value: &mut f32,
    min: f32,
    max: f32,
    inp: InputState,
) -> bool {
    cv.register(r);
    let hov = r.contains(inp.mx, inp.my);
    let active = ui.drag_slider == Some(id);
    let ht = anim_step(anim_key(0x5101, r), if hov || active { 1.0 } else { 0.0 }, 22.0);
    let pt = anim_step(anim_key(0x5102, r), if active { 1.0 } else { 0.0 }, 32.0);
    let track_y = r.y + r.h - 10.0;
    let track = Rect::new(r.x, track_y, r.w, 6.0);
    cv.text(Font::Semibold, 12.5, r.x, r.y + 1.0, p.fg, label);
    if !value_text.is_empty() {
        cv.text_right(
            Font::Mono,
            12.0,
            r.x + r.w,
            r.y + 1.5,
            theme::legible(p.accent, &[p.panel]),
            value_text,
        );
    }
    let t = ((*value - min) / (max - min).max(1e-5)).clamp(0.0, 1.0);
    let bg_track = theme::blend(p.panel, p.fg, if p.dark { 0.16 } else { 0.14 });
    cv.rounded_ink(track, 3.0, bg_track, 255);
    let fill_w = (track.w * t).max(6.0);
    cv.rounded_ink(Rect::new(track.x, track.y, fill_w, track.h), 3.0, p.accent, 255);
    let kx = track.x + track.w * t;
    let ky = track.y + track.h * 0.5;
    let kr = 6.2 + 1.3 * ht + 1.3 * pt;
    cv.dot(kx, ky, kr, 0xff_ffff);
    cv.ring(Rect::new(kx - kr, ky - kr, kr * 2.0, kr * 2.0), kr, 1.4 + 0.4 * pt, p.accent);

    if inp.pressed && hov {
        ui.drag_slider = Some(id);
    }
    if inp.down && ui.drag_slider == Some(id) {
        let frac = ((inp.mx - track.x) / track.w.max(1.0)).clamp(0.0, 1.0);
        let next = min + (max - min) * frac;
        if (next - *value).abs() > 1e-4 {
            *value = next;
            return true;
        }
    }
    false
}

#[allow(clippy::too_many_arguments)]
pub fn draw_scrollbar(
    ui: &mut UiState,
    cv: &mut Canvas,
    p: Paint,
    id: &'static str,
    track: Rect,
    scroll: &mut f32,
    visible_items: usize,
    total_items: usize,
    inp: InputState,
) {
    if total_items <= visible_items || track.h < 20.0 {
        *scroll = 0.0;
        return;
    }
    let max_scroll = (total_items - visible_items) as f32;
    *scroll = scroll.clamp(0.0, max_scroll);
    let thumb_h = ((visible_items as f32 / total_items as f32) * track.h).clamp(28.0, track.h);
    let travel = (track.h - thumb_h).max(1.0);
    let thumb_y = track.y + (*scroll / max_scroll) * travel;
    let hit_track = Rect::new(track.x - 10.0, track.y - 4.0, 20.0, track.h + 8.0);
    let hit_thumb = Rect::new(track.x - 10.0, thumb_y - 4.0, 20.0, thumb_h + 8.0);
    cv.register(hit_track);

    let dragging = ui.scroll_drag.is_some_and(|(sid, _, _)| sid == id);
    if inp.pressed && hit_track.contains(inp.mx, inp.my) {
        if hit_thumb.contains(inp.mx, inp.my) {
            ui.scroll_drag = Some((id, inp.my, *scroll));
        } else {
            let frac = ((inp.my - track.y - thumb_h * 0.5) / travel).clamp(0.0, 1.0);
            *scroll = frac * max_scroll;
            ui.scroll_drag = Some((id, inp.my, *scroll));
        }
    }
    if let Some((sid, start_y, start_scroll)) = ui.scroll_drag
        && sid == id
        && inp.down
    {
        let dy = inp.my - start_y;
        *scroll = (start_scroll + (dy / travel) * max_scroll).clamp(0.0, max_scroll);
    }
    let thumb_y = track.y + (*scroll / max_scroll) * travel;
    let w = if dragging { 6.5 } else { 4.8 };
    let thumb_r = Rect::new(track.x + track.w - w, thumb_y, w, thumb_h);
    let col = if dragging { p.accent } else { p.muted };
    cv.rounded_ink(thumb_r, w * 0.5, col, if dragging { 230 } else { 155 });
}

pub fn draw_hex_input(
    ui: &mut UiState,
    cv: &mut Canvas,
    p: Paint,
    r: Rect,
    current: &str,
    inp: InputState,
) {
    cv.register(r);
    let hov = r.contains(inp.mx, inp.my);
    if hov {
        ui.hover_input_this_frame = true;
    }
    if inp.pressed && hov {
        ui.input_hit_this_frame = true;
        if ui.active_edit.as_ref().is_none_or(|e| e.field != EditField::CustomHex) {
            ui.begin_edit(EditField::CustomHex, current.to_owned(), inp.now);
        }
    }
    let active = ui.active_edit.as_ref().is_some_and(|e| e.field == EditField::CustomHex);
    let fill = theme::blend(p.panel, p.bg, if p.dark { 0.35 } else { 0.15 });
    cv.rounded_ink(r, 8.0, fill, 240);
    cv.ring_alpha(
        r,
        8.0,
        if active { 1.6 } else { 1.0 },
        if active { p.accent } else { p.line },
        230,
    );
    let display = if let Some(ed) = &ui.active_edit
        && ed.field == EditField::CustomHex
    {
        ed.text.as_str()
    } else {
        current
    };
    cv.text_clip(
        Font::Mono,
        12.5,
        Rect::new(r.x + 10.0, r.y, r.w - 20.0, r.h),
        p.fg,
        display,
        false,
    );
    if active && ui.caret_blink_visible {
        let tw = cv.measure(Font::Mono, 12.5, display);
        let cx = (r.x + 10.0 + tw).min(r.x + r.w - 8.0);
        cv.line(cx, r.y + 6.0, cx, r.y + r.h - 6.0, 1.4, p.accent);
    }
}
