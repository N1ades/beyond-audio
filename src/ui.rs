//! Nyades Liquid Glass UI shell powered by `liquid-glass-win`:
//! zero `thread_local!` state, shared Apple-HIG controls, floating sidebar rail
//! (zero vertical left indicator bars), and free-floating header bar.

pub mod overlays;
pub mod pages;

use crate::canvas::{Canvas, Font, FrameUniforms, GlassCorner, GlassKind, Rect};
use crate::config::{OverrideMode, Settings};
use crate::native::{InputState, Key};
use crate::runtime::AppSnapshot;
use crate::theme::{self, Paint};
use liquid_glass_win::ui::{
    self as lg_ui, AppearanceState, ButtonStyle, EditKeyOutcome, ModalState, UiKit,
    integrate_spring, stable_id,
};
use std::time::{Duration, Instant};

pub const RAIL_W: f32 = 216.0;
pub const HEADER_H: f32 = 62.0;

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

pub struct UiState {
    pub settings: Settings,
    pub page: Page,
    pub overlay: Overlay,
    pub win_startup: Startup,
    pub steamvr_startup: Startup,
    pub kit: UiKit,
    pub appearance: AppearanceState,
    pub options_modal: ModalState,
    pub ime_preedit: Option<String>,
    pub notice: String,
    pub notice_until: Option<Instant>,
    pub confirm_quit_until: Option<Instant>,
    pub lens_y: f32,
    pub lens_vel: f32,
    pub lens_at: Instant,
    pub animating: bool,
    pub last_route: (Page, Overlay),
    pub header_controls: Vec<Rect>,
    pub modal_rect: Option<Rect>,
    pub last_hover_ibeam: bool,
    pub last_hover_hand: bool,
    pub log_scroll: f32,
    pub out_list_scroll: f32,
    pub in_list_scroll: f32,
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
            kit: UiKit::new(),
            appearance: AppearanceState::default(),
            options_modal: ModalState::default(),
            ime_preedit: None,
            notice: String::new(),
            notice_until: None,
            confirm_quit_until: None,
            lens_y: Page::Overview.nav_y(),
            lens_vel: 0.0,
            lens_at: Instant::now(),
            animating: false,
            last_route: (Page::Overview, Overlay::None),
            header_controls: Vec::new(),
            modal_rect: None,
            last_hover_ibeam: false,
            last_hover_hand: false,
            log_scroll: 0.0,
            out_list_scroll: 0.0,
            in_list_scroll: 0.0,
            offset_secs,
        }
    }

    pub fn is_editing_text(&self) -> bool {
        self.appearance.hex_edit.is_some()
    }

    pub fn is_dragging(&self) -> bool {
        self.kit.drag_slider.is_some()
            || self.kit.scroll_drag.is_some()
            || self.appearance.modal.drag_anchor.is_some()
            || self.options_modal.drag_anchor.is_some()
    }

    pub fn on_window_blur(&mut self) {
        let _ = self.appearance.commit_hex(&mut self.settings.theme);
        self.ime_preedit = None;
        self.kit.release_drags();
        self.appearance.modal.end_drag();
        self.options_modal.end_drag();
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
        if let Some(ed) = self.appearance.hex_edit.as_ref() {
            let phase = self.settings.theme.reduce_motion
                || ed.drag_selecting
                || (now
                    .saturating_duration_since(ed.caret_blink_at)
                    .as_millis()
                    / 530)
                    .is_multiple_of(2);
            if phase != self.kit.caret_blink_visible {
                self.kit.caret_blink_visible = phase;
                changed = true;
            }
        }
        changed
    }

    pub fn wants_animation(&self) -> bool {
        (self.lens_y - self.page.nav_y()).abs() > 0.15
            || self.lens_vel.abs() > 1.2
            || self.animating
            || self.is_dragging()
    }

    pub fn go(&mut self, page: Page) {
        if self.page != page {
            let _ = self.appearance.commit_hex(&mut self.settings.theme);
            self.page = page;
            self.kit.focus.clear();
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

    pub fn on_char(&mut self, ch: char, now: Instant) {
        if let Some(ed) = self.appearance.hex_edit.as_mut()
            && ed.insert_char(ch, now)
        {
            self.kit.caret_blink_visible = true;
            let _ = self.appearance.sync_live_hex(&mut self.settings.theme);
        }
    }

    pub fn on_key(&mut self, key: Key, clipboard: Option<&str>, now: Instant) -> UiAction {
        if let Some(ed) = self.appearance.hex_edit.as_mut() {
            self.kit.caret_blink_visible = true;
            if key == Key::Paste {
                if let Some(clip) = clipboard {
                    let clean: String = clip.chars().filter(|&c| c != '\r' && c != '\n').collect();
                    ed.insert_str(&clean, now);
                } else {
                    let _ = ed.on_key(Key::Paste, now);
                }
                let _ = self.appearance.sync_live_hex(&mut self.settings.theme);
                return UiAction::None;
            }
            if matches!(key, Key::Tab | Key::BackTab) {
                let _ = self.appearance.commit_hex(&mut self.settings.theme);
                let _ = self.kit.focus.on_key(key, false);
                return UiAction::None;
            }
            match ed.on_key(key, now) {
                EditKeyOutcome::Commit => {
                    let _ = self.appearance.commit_hex(&mut self.settings.theme);
                }
                EditKeyOutcome::Cancel => {
                    let orig = ed.original.clone();
                    self.appearance.hex_edit = None;
                    let hex = orig.trim().trim_start_matches('#');
                    if hex.len() == 6
                        && let Ok(val) = u32::from_str_radix(hex, 16)
                    {
                        let slot = self.appearance.color_slot.min(theme::COLOR_SLOT_COUNT - 1);
                        self.settings.theme.set_color_slot(slot, val);
                        let (h, s, v) = theme::rgb_to_hsv(val);
                        self.appearance.picker_hsv = Some((slot, h, s, v));
                    }
                }
                EditKeyOutcome::Modified => {
                    let _ = self.appearance.sync_live_hex(&mut self.settings.theme);
                }
                EditKeyOutcome::Ignored => {}
            }
            return UiAction::None;
        }

        match key {
            Key::Escape => {
                if self.overlay == Overlay::Appearance {
                    if self.appearance.handle_escape() {
                        self.overlay = Overlay::None;
                        self.modal_rect = None;
                        self.kit.focus.clear();
                    }
                    UiAction::None
                } else if self.overlay != Overlay::None {
                    self.overlay = Overlay::None;
                    self.modal_rect = None;
                    self.kit.focus.clear();
                    UiAction::None
                } else {
                    UiAction::Hide
                }
            }
            Key::NextPage if self.overlay == Overlay::None => {
                let idx = Page::ALL.iter().position(|&p| p == self.page).unwrap_or(0);
                self.go(Page::ALL[(idx + 1) % Page::ALL.len()]);
                UiAction::None
            }
            Key::PreviousPage if self.overlay == Overlay::None => {
                let idx = Page::ALL.iter().position(|&p| p == self.page).unwrap_or(0);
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
            other => {
                let _ = self.kit.focus.on_key(other, false);
                UiAction::None
            }
        }
    }

    pub fn draw(
        &mut self,
        cv: &mut Canvas,
        snap: &AppSnapshot,
        raw_inp: InputState,
        layered: bool,
    ) -> UiAction {
        let route_before = (self.page, self.overlay);
        if self.overlay != Overlay::Appearance {
            self.appearance.reset_transient();
        }
        if self.overlay != Overlay::Options {
            self.options_modal.reset();
        }

        let p = Paint::from_theme(self.settings.theme, cv.accessibility, layered);
        let inp = self.kit.begin_frame(raw_inp, p.still);
        let (wpx, hpx) = cv.size();
        let scale = cv.scale();
        let (lw, lh) = (wpx as f32 / scale, hpx as f32 / scale);

        let modal_open = self.overlay != Overlay::None;
        if !modal_open {
            for page in Page::ALL {
                let cy = page.nav_y();
                let r = Rect::new(12.0, cy - 17.0, RAIL_W - 24.0, 34.0);
                if inp.clicked_in(r) {
                    self.go(page);
                    break;
                }
            }
        }

        let target_y = self.page.nav_y();
        let dt = inp.now.saturating_duration_since(self.lens_at).as_secs_f32();
        self.lens_at = inp.now;
        let _lens_moving = integrate_spring(
            &mut self.lens_y,
            &mut self.lens_vel,
            target_y,
            dt,
            300.0,
            23.5,
            0.15,
            p.still,
        );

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

        let (pill_dot, pill_text) = match snap.override_mode {
            OverrideMode::ForceOn => (p.warn, "Force On".to_string()),
            OverrideMode::ForceOff => (p.warn, "Force Off".to_string()),
            OverrideMode::Paused => (p.muted, "Paused".to_string()),
            OverrideMode::Auto => match snap.desired_active {
                Some(true) if snap.sensor.hid_streaming => {
                    (p.ok, format!("Worn · {}", fmt_num(snap.sensor.avg_prox)))
                }
                Some(true) => (p.ok, "Worn · Active".to_string()),
                Some(false) if snap.sensor.hid_streaming => (
                    p.muted,
                    format!("Off-Head · {}", fmt_num(snap.sensor.avg_prox)),
                ),
                Some(false) => (p.muted, "Off-Head · Gated".to_string()),
                None => (p.warn, "Waiting…".to_string()),
            },
        };
        let toolbar_w = 186.0;
        let toolbar_x = lw - 102.0 - toolbar_w;
        let pill_w = (cv.measure(Font::Semibold, 13.0, &pill_text) + 42.0).clamp(112.0, 196.0);
        let pill_x = toolbar_x - pill_w - 12.0;

        cv.uniforms = FrameUniforms::from_theme_paint(
            wpx as u32,
            hpx as u32,
            scale,
            self.settings.theme,
            p,
            cv.window_active,
            (inp.mx, inp.my),
            RAIL_W,
            8.0,
            GlassCorner::Squircle,
        );

        if need_content && !p.solid {
            cv.ambient_wash(140.0, 120.0, 360.0, p.accent, if p.dark { 22 } else { 14 });
            cv.ambient_wash(
                lw - 180.0,
                lh - 120.0,
                420.0,
                p.secondary,
                if p.dark { 18 } else { 11 },
            );
            cv.ambient_wash(lw * 0.55, 80.0, 300.0, p.accent, if p.dark { 12 } else { 8 });
        }

        cv.begin_ink_layer(!p.solid);

        let bg_inp = if modal_open { inp.masked() } else { inp };

        // Floating Sidebar Rail + Elastic ActiveBlob Capsule (zero vertical left bars!)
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
            cv.rounded(
                Rect::new(toolbar_x, 14.0, toolbar_w, 36.0),
                18.0,
                p.raised,
                255,
            );
            cv.ring_alpha(
                Rect::new(toolbar_x, 14.0, toolbar_w, 36.0),
                18.0,
                1.0,
                p.line,
                255,
            );
            cv.rounded(Rect::new(pill_x, 14.0, pill_w, 36.0), 18.0, p.raised, 255);
            cv.ring_alpha(
                Rect::new(pill_x, 14.0, pill_w, 36.0),
                18.0,
                1.0,
                p.line,
                255,
            );
        } else {
            let rail_hov = self.kit.anim.step(
                0x51de_ba01,
                if bg_inp.mx >= 0.0 && bg_inp.mx <= RAIL_W {
                    0.45
                } else {
                    0.0
                },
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
            let blob_hov = self
                .kit
                .anim
                .step(0x51de_b10b, if blob_in { 1.0 } else { 0.0 }, 20.0);
            let blob_prs = self.kit.anim.step(
                0x51de_b10c,
                if blob_in && bg_inp.down { 1.0 } else { 0.0 },
                30.0,
            );
            let blob_tint = theme::blend(p.sidebar, p.accent, if p.dark { 0.34 } else { 0.24 });
            cv.push_glass(
                blob_r.inflate(-blob_prs),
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

        if !self.notice.is_empty() && !modal_open {
            lg_ui::draw_toast(cv, p, lw, lh, &self.notice);
        }

        self.modal_rect = None;
        if modal_open {
            let ov_act = overlays::draw(cv, p, self, lw, lh, inp);
            if ov_act != UiAction::None {
                action = ov_act;
            }
        }

        if inp.pressed && !self.kit.input_hit && self.appearance.hex_edit.is_some() {
            let _ = self.appearance.commit_hex(&mut self.settings.theme);
        }

        if !inp.down {
            self.kit.release_drags();
            self.appearance.modal.end_drag();
            self.options_modal.end_drag();
            if let Some(ed) = self.appearance.hex_edit.as_mut() {
                ed.drag_selecting = false;
            }
        }

        let route_after = (self.page, self.overlay);
        let route_changed = route_after != route_before;
        self.last_route = route_after;
        self.animating = self.kit.end_frame(cv, p, lw, lh, route_changed);

        self.last_hover_ibeam = self.kit.hover_input
            || self
                .appearance
                .hex_edit
                .as_ref()
                .is_some_and(|e| e.drag_selecting);
        self.last_hover_hand =
            !self.last_hover_ibeam && cv.controls.iter().any(|r| r.contains(inp.mx, inp.my));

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

        // Gliding Liquid Glass hover pill on inactive nav rows (zero vertical bars)
        let mut hov_y = None;
        for page in Page::ALL {
            let cy = page.nav_y();
            let r = Rect::new(12.0, cy - 17.0, RAIL_W - 24.0, 34.0);
            if r.contains(inp.mx, inp.my) && self.page != page {
                hov_y = Some(cy);
                break;
            }
        }
        let prev_vis = self.kit.anim.peek(0x51de_4001).unwrap_or(0.0);
        let hov_vis = self
            .kit
            .anim
            .step(0x51de_4001, if hov_y.is_some() { 1.0 } else { 0.0 }, 22.0);
        let hov_pt = self.kit.anim.step(
            0x51de_4003,
            if hov_y.is_some() && inp.down { 1.0 } else { 0.0 },
            32.0,
        );
        let target = hov_y
            .or_else(|| self.kit.anim.spring_peek(0x51de_4002))
            .unwrap_or(self.page.nav_y());
        let (hy, hvel) = self.kit.anim.spring_px(
            0x51de_4002,
            target,
            360.0,
            27.0,
            hov_y.is_some() && prev_vis <= 0.02,
        );
        if hov_vis > 0.01 {
            let stretch = (hvel.abs() * 0.008).min(7.0);
            let hr = Rect::new(
                12.0,
                hy - 17.0 - stretch * 0.5,
                RAIL_W - 24.0,
                34.0 + stretch,
            )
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
                if prox > 0.5 {
                    Font::Semibold
                } else {
                    Font::Regular
                },
                13.5,
                Rect::new(48.0, cy - 12.0, 134.0, 24.0),
                ink,
                page.label(),
                false,
            );
            if page == Page::Sensor
                && (snap.sensor.hid_streaming || snap.sensor.openvr_connected)
            {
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
        cv.text_right(
            Font::Mono,
            11.0,
            RAIL_W - 18.0,
            sep_y + 13.0,
            muted,
            &rate_str,
        );

        if draw_btn(
            self,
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

        cv.text(
            Font::Semibold,
            21.5,
            RAIL_W + 24.0,
            19.0,
            ink,
            self.page.title(),
        );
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
        let pill_ht = self
            .kit
            .anim
            .step(0xca01, if pill_hov { 1.0 } else { 0.0 }, 20.0);
        let pill_pt = self.kit.anim.step(
            0xca02,
            if pill_hov && inp.down { 1.0 } else { 0.0 },
            32.0,
        );
        if !p.solid {
            cv.push_glass(
                pill_r.inflate(-pill_pt),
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
            cv.rounded_ink(
                pill_r,
                18.0,
                ink,
                ((15.0 + 17.0 * pill_pt) * pill_ht) as u8,
            );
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
        if inp.clicked_in(pill_r) {
            self.go(Page::Overview);
        }

        // Grouped action capsule: Options | Appearance
        let toolbar_r = Rect::new(toolbar_x, 14.0, toolbar_w, 36.0);
        let tb_hov = toolbar_r.contains(inp.mx, inp.my);
        let tb_ht = self
            .kit
            .anim
            .step(0xca03, if tb_hov { 1.0 } else { 0.0 }, 18.0);
        let tb_pt = self.kit.anim.step(
            0xca04,
            if tb_hov && inp.down { 1.0 } else { 0.0 },
            30.0,
        );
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
        let prev_vis = self.kit.anim.peek(0xca10).unwrap_or(0.0);
        let tb_vis = self.kit.anim.step(
            0xca10,
            if hovered_half.is_some() { 1.0 } else { 0.0 },
            22.0,
        );
        let tb_prs = self.kit.anim.step(
            0xca13,
            if hovered_half.is_some() && inp.down {
                1.0
            } else {
                0.0
            },
            32.0,
        );
        let snap_tb = hovered_half.is_some() && prev_vis <= 0.02;
        let tgt_x = hovered_half
            .map(|r| r.x)
            .or_else(|| self.kit.anim.spring_peek(0xca11))
            .unwrap_or(opt_r.x);
        let tgt_w = hovered_half
            .map(|r| r.w)
            .or_else(|| self.kit.anim.spring_peek(0xca12))
            .unwrap_or(opt_r.w);
        let (hx, hvx) = self.kit.anim.spring_px(0xca11, tgt_x, 380.0, 27.0, snap_tb);
        let (hw, _) = self.kit.anim.spring_px(0xca12, tgt_w, 380.0, 27.0, snap_tb);
        if tb_vis > 0.01 {
            let stretch = (hvx.abs() * 0.008).min(8.0);
            let min_x = toolbar_x + 2.0;
            let max_r = toolbar_x + toolbar_w - 2.0;
            let x0 = (hx + 2.0 - stretch * 0.5).clamp(min_x, max_r - 24.0);
            let x1 = (hx + hw - 2.0 + stretch * 0.5).clamp(x0 + 24.0, max_r);
            let pill_draw = Rect::new(x0, 16.0, x1 - x0, 32.0).inflate(-0.8 * tb_prs);
            if p.solid {
                cv.rounded_ink(
                    pill_draw,
                    16.0,
                    ink,
                    ((16.0 + 18.0 * tb_prs) * tb_vis) as u8,
                );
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
            if inp.clicked_in(r) {
                let _ = self.appearance.commit_hex(&mut self.settings.theme);
                self.overlay = target;
            }
        }

        // Minimize (—) & Hide-to-Tray (×)
        let min_r = Rect::new(lw - 88.0, 14.0, 36.0, 36.0);
        let close_r = Rect::new(lw - 46.0, 14.0, 36.0, 36.0);
        for (i, (r, is_close)) in [(min_r, false), (close_r, true)].into_iter().enumerate() {
            cv.register(r);
            let hov = r.contains(inp.mx, inp.my);
            let ht = self
                .kit
                .anim
                .step(0xca30 + i as u64, if hov { 1.0 } else { 0.0 }, 22.0);
            let pt = self.kit.anim.step(
                0xca40 + i as u64,
                if hov && inp.down { 1.0 } else { 0.0 },
                34.0,
            );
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
                        if is_close {
                            GlassKind::PrimaryBtn
                        } else {
                            GlassKind::Button
                        },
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
            if inp.clicked_in(r) {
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

// ── Shared Vector Marks & Thin Widget Adapters over `liquid_glass_win::ui` ────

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
            cv.ring_alpha(Rect::new(x + 2.0, y + 2.5, 12.0, 12.0), 6.0, 1.5, col, 230);
            cv.line(x + 8.0, y + 0.5, x + 8.0, y + 7.5, 1.7, col);
        }
    }
}

pub fn draw_card(ui: &mut UiState, cv: &mut Canvas, p: Paint, r: Rect, inp: InputState) {
    lg_ui::draw_card(&mut ui.kit, cv, p, r, inp);
}

pub fn draw_pill_badge(cv: &mut Canvas, p: Paint, r: Rect, tint: u32, label: &str) {
    let fill = theme::blend(p.panel, tint, if p.dark { 0.24 } else { 0.16 });
    cv.rounded_ink(r, r.h * 0.5, fill, 235);
    cv.ring_alpha(r, r.h * 0.5, 1.0, tint, if p.dark { 175 } else { 150 });
    let ink = theme::legible(tint, &[fill, p.panel]);
    cv.text_clip(Font::Semibold, 11.0, r, ink, label, true);
}

#[allow(clippy::too_many_arguments)]
pub fn draw_btn(
    ui: &mut UiState,
    cv: &mut Canvas,
    p: Paint,
    r: Rect,
    label: &str,
    primary: bool,
    danger: bool,
    inp: InputState,
) -> bool {
    let style = if danger {
        ButtonStyle::Danger
    } else if primary {
        ButtonStyle::Primary
    } else {
        ButtonStyle::Secondary
    };
    lg_ui::draw_btn(&mut ui.kit, cv, p, r, label, style, inp)
}

pub fn draw_toggle(
    ui: &mut UiState,
    cv: &mut Canvas,
    p: Paint,
    r: Rect,
    label: &str,
    on: bool,
    inp: InputState,
) -> bool {
    lg_ui::draw_toggle(&mut ui.kit, cv, p, r, label, on, inp)
}

pub fn draw_segment(
    ui: &mut UiState,
    cv: &mut Canvas,
    p: Paint,
    r: Rect,
    labels: &[&str],
    current: usize,
    inp: InputState,
) -> Option<usize> {
    lg_ui::draw_segment(&mut ui.kit, cv, p, r, labels, current, inp)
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
    lg_ui::draw_slider(
        &mut ui.kit,
        cv,
        p,
        stable_id(0x5100, id),
        r,
        label,
        value_text,
        value,
        min,
        max,
        inp,
    )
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
    lg_ui::draw_scrollbar(
        &mut ui.kit,
        cv,
        p,
        stable_id(0x5c00, id),
        track,
        scroll,
        visible_items,
        total_items,
        inp,
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::{AudioDeviceInfo, AudioSnapshot};
    use crate::native::{LOGICAL_H, LOGICAL_W};
    use crate::runtime::LogEntry;
    use crate::sensor::{FactoryCalibration, OpenVrActivity, SensorSnapshot};

    fn demo_snapshot() -> AppSnapshot {
        AppSnapshot {
            sensor: SensorSnapshot {
                hid_connected: true,
                hid_streaming: true,
                hid_worn: Some(true),
                raw_prox: 8180,
                avg_prox: 8190,
                eff_thresh: 1500,
                eff_hyst: 100,
                hid_rate_hz: 20.0,
                hid_samples: 420,
                fan_duty: 58,
                mainboard_c: Some(41.2),
                disp_left_c: Some(38.5),
                disp_right_c: Some(38.7),
                fw_state: 0x01,
                openvr_connected: true,
                openvr_activity: OpenVrActivity::UserInteraction,
                openvr_worn: Some(true),
                effective_worn: Some(true),
                active_source: "Direct HID",
                hmd_model: "Bigscreen Beyond".into(),
                hmd_serial: "BSB-042819".into(),
                factory_cal: FactoryCalibration {
                    loaded_from_disk: true,
                    serial: "BSB-042819".into(),
                    cal: 1200,
                    thresh: 1500,
                    hyst: 100,
                    trim: 0,
                    prox_offset: 0,
                },
                history: vec![
                    1450, 1460, 1445, 1470, 1490, 4200, 7800, 8150, 8190, 8130, 8240, 8180,
                ],
            },
            audio: AudioSnapshot {
                outputs: vec![
                    AudioDeviceInfo {
                        id: "out-beyond".into(),
                        name: "Speakers (Beyond Audio Strap)".into(),
                        disabled: false,
                        is_default_console: true,
                        is_default_comms: true,
                        muted: false,
                        volume: 0.78,
                        peak: 0.42,
                        is_beyond: true,
                    },
                    AudioDeviceInfo {
                        id: "out-desk".into(),
                        name: "Speakers (Realtek USB Audio)".into(),
                        disabled: false,
                        is_default_console: false,
                        is_default_comms: false,
                        muted: false,
                        volume: 0.65,
                        peak: 0.0,
                        is_beyond: false,
                    },
                ],
                inputs: vec![AudioDeviceInfo {
                    id: "in-beyond".into(),
                    name: "Microphone (Beyond Audio)".into(),
                    disabled: false,
                    is_default_console: true,
                    is_default_comms: true,
                    muted: false,
                    volume: 0.85,
                    peak: 0.18,
                    is_beyond: true,
                }],
                resolved_output_id: Some("out-beyond".into()),
                resolved_output_name: "Speakers (Beyond Audio Strap)".into(),
                resolved_input_id: Some("in-beyond".into()),
                resolved_input_name: "Microphone (Beyond Audio)".into(),
                output_gated: false,
                input_gated: false,
                last_error: None,
            },
            desired_active: Some(true),
            pending: None,
            override_mode: OverrideMode::Auto,
            logs: vec![
                LogEntry {
                    ts: 1_796_619_958,
                    level: 1,
                    message: "Loaded Beyond factory calibration (thresh=1500, hyst=100)".into(),
                },
                LogEntry {
                    ts: 1_796_619_995,
                    level: 1,
                    message: "Headset worn (Direct HID) -> Unmuted Speakers (Beyond Audio Strap)"
                        .into(),
                },
            ],
            updated_ts: 1_796_620_000,
        }
    }

    #[test]
    fn gpu_audit_renders_all_pages_and_idle_zero_fps() {
        use liquid_glass_win::{AuditRunner, render_popup_preview_png};

        let out_dir = std::env::var_os("BEYOND_AUDIO_GPU_AUDIT_DIR").map(std::path::PathBuf::from);
        if let Some(dir) = out_dir.as_deref() {
            std::fs::create_dir_all(dir).expect("create audit dir");
        }

        let mut runner = AuditRunner::new("Nyades.BeyondAudio.Audit", LOGICAL_W, LOGICAL_H)
            .expect("AuditRunner::new");
        let (wpx, hpx) = runner.size();
        let scale = runner.scale();
        let mut cv = Canvas::new().expect("Canvas::new");
        let snap = demo_snapshot();
        let mut ui = UiState::new(Settings::default(), 0);
        ui.win_startup = Startup::Enabled(true);
        ui.steamvr_startup = Startup::Enabled(true);
        let mut t = Instant::now();

        let make_inp = |mx: f32, my: f32, now: Instant| InputState {
            mx,
            my,
            press_x: mx,
            press_y: my,
            pressed: false,
            down: false,
            clicked: false,
            right_clicked: false,
            wheel: 0.0,
            ctrl: false,
            shift: false,
            now,
        };

        let mut capture =
            |name: &str, ui: &mut UiState, preset: u8, solid: bool, page: Page, ov: Overlay| {
                ui.settings.theme.apply_preset(preset);
                ui.settings.theme.reduce_transparency = solid;
                ui.settings.theme.reduce_motion = false;
                ui.page = page;
                ui.lens_y = page.nav_y();
                ui.lens_vel = 0.0;
                ui.overlay = ov;
                ui.appearance.reset_transient();
                ui.options_modal.reset();
                let [bg, _, _, _] = ui.settings.theme.palette();
                cv.window_active = true;
                cv.live_desktop = false;
                cv.set_viewport(wpx as u32, hpx as u32, scale);
                for _ in 0..2 {
                    t += Duration::from_millis(16);
                    let _ = ui.draw(&mut cv, &snap, make_inp(-999.0, -999.0, t), !solid);
                }
                let rep = runner.capture(&cv, bg).expect("GPU capture");
                assert!(rep.premultiplied_valid, "{name}: invalid premultiplied BGRA");
                if let Some(dir) = out_dir.as_deref() {
                    rep.save_png(&dir.join(format!("{name}.png")), bg)
                        .expect("save PNG");
                }
            };

        capture("overview-dark", &mut ui, 0, false, Page::Overview, Overlay::None);
        capture("audio-dark", &mut ui, 0, false, Page::Audio, Overlay::None);
        capture("sensor-dark", &mut ui, 0, false, Page::Sensor, Overlay::None);
        capture("startup-dark", &mut ui, 0, false, Page::Startup, Overlay::None);
        capture("overview-light", &mut ui, 1, false, Page::Overview, Overlay::None);
        capture("appearance-modal", &mut ui, 0, false, Page::Overview, Overlay::Appearance);
        capture("reduce-transparency", &mut ui, 0, true, Page::Overview, Overlay::None);

        // Verify settled idle 0-FPS behavior across 500 frames
        ui.settings.theme.apply_preset(0);
        ui.settings.theme.reduce_transparency = false;
        ui.settings.theme.reduce_motion = false;
        ui.page = Page::Overview;
        ui.lens_y = Page::Overview.nav_y();
        ui.lens_vel = 0.0;
        ui.overlay = Overlay::None;
        for _ in 0..60 {
            t += Duration::from_millis(16);
            let _ = ui.draw(&mut cv, &snap, make_inp(-999.0, -999.0, t), true);
            if !ui.wants_animation() {
                break;
            }
        }
        let mut idle_frames = 0usize;
        for _ in 0..500 {
            t += Duration::from_millis(16);
            let _ = ui.draw(&mut cv, &snap, make_inp(-999.0, -999.0, t), true);
            if ui.wants_animation() {
                idle_frames += 1;
            }
        }
        assert_eq!(idle_frames, 0, "Expected 0/500 idle animation frames");

        if let Some(dir) = out_dir.as_deref() {
            let pop_spec = crate::popup::build_spec(
                crate::theme::Theme::default(),
                OverrideMode::Auto,
                "Worn · 8,190",
                true,
            );
            render_popup_preview_png(
                &dir.join("tray-popup.png"),
                &pop_spec,
                scale,
                Some(crate::popup::Action::Open as i32),
            )
            .expect("render tray popup PNG");
        }
    }
}
