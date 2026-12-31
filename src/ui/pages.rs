//! The four Beyond Audio workspace pages: Overview, Audio Routing, Proximity Sensor, Activity Log.

use super::{
    Page, Paint, Startup, UiAction, UiState, draw_btn, draw_card, draw_pill_badge, draw_scrollbar,
    draw_segment, draw_slider, draw_toggle, fmt_num,
};
use crate::audio::AudioDeviceInfo;
use crate::canvas::{Canvas, Font, Rect};
use crate::config::{
    AudioAction, ChannelConfig, DisconnectBehavior, OverrideMode, SensorSource, ThresholdMode,
};
use crate::native::InputState;
use crate::runtime::AppSnapshot;
use crate::startup;
use crate::theme;

// ── 1. Overview Page ────────────────────────────────────────────────────────────

pub fn draw_overview(
    cv: &mut Canvas,
    p: Paint,
    ui: &mut UiState,
    snap: &AppSnapshot,
    area: Rect,
    inp: InputState,
) -> UiAction {
    let mut act = UiAction::None;
    let gap = 16.0;
    let half_w = (area.w - gap) * 0.5;
    let top_h = 216.0;

    let left_card = Rect::new(area.x, area.y, half_w, top_h);
    let right_card = Rect::new(area.x + half_w + gap, area.y, half_w, top_h);
    let chart_card = Rect::new(area.x, area.y + top_h + gap, area.w, area.h - top_h - gap);

    draw_card(ui, cv, p, left_card, inp);
    draw_card(ui, cv, p, right_card, inp);
    draw_card(ui, cv, p, chart_card, inp);

    // ── Left Top Card: Headset Presence & Override ──
    let lx = left_card.x + 18.0;
    let lw = left_card.w - 36.0;
    cv.text(Font::Semibold, 11.0, lx, left_card.y + 16.0, p.muted, "HEADSET PRESENCE");
    let src_badge = if snap.sensor.hid_streaming && snap.sensor.hid_rate_hz >= 0.2 {
        format!("HID · {:.1} Hz", snap.sensor.hid_rate_hz)
    } else if snap.sensor.hid_streaming {
        "Direct HID".to_string()
    } else {
        snap.sensor.active_source.to_string()
    };
    let sb_w = (cv.measure(Font::Semibold, 11.0, &src_badge) + 18.0).clamp(66.0, 148.0);
    draw_pill_badge(
        cv,
        p,
        Rect::new(lx + lw - sb_w, left_card.y + 12.0, sb_w, 22.0),
        if snap.sensor.hid_streaming || snap.sensor.openvr_connected {
            p.ok
        } else {
            p.warn
        },
        &src_badge,
    );

    let (hero_title, hero_col, hero_sub) = match snap.override_mode {
        OverrideMode::ForceOn => (
            "Force On",
            p.warn,
            "Override active — headset audio forced enabled".to_string(),
        ),
        OverrideMode::ForceOff => (
            "Force Off",
            p.warn,
            "Override active — headset audio forced gated".to_string(),
        ),
        OverrideMode::Paused => (
            "Paused",
            p.muted,
            "Automatic audio gating paused by user".to_string(),
        ),
        OverrideMode::Auto => match snap.desired_active {
            Some(true) => (
                "Worn",
                p.ok,
                format!("Headset on — {}", snap.audio.resolved_output_name),
            ),
            Some(false) => (
                "Off-Head",
                p.muted,
                if ui.settings.output.action == AudioAction::DisableDevice {
                    format!("Hidden from Windows — {}", snap.audio.resolved_output_name)
                } else {
                    format!(
                        "Audio gated ({}) — {}",
                        ui.settings.output.action.short_label(),
                        snap.audio.resolved_output_name
                    )
                },
            ),
            None => (
                "Waiting…",
                p.warn,
                "Connect Bigscreen Beyond or start SteamVR".to_string(),
            ),
        },
    };
    cv.dot(lx + 8.0, left_card.y + 62.0, 6.5, hero_col);
    cv.text(Font::Bold, 28.0, lx + 24.0, left_card.y + 44.0, p.fg, hero_title);
    cv.text_clip(
        Font::Regular,
        12.5,
        Rect::new(lx, left_card.y + 84.0, lw, 20.0),
        p.muted,
        &hero_sub,
        false,
    );

    // Live countdown bar when debouncing OR live proximity gauge bar
    let bar_y = left_card.y + 114.0;
    if let Some(pend) = snap.pending {
        let lbl = if pend.target_active {
            format!("Activating audio in {:.1}s…", pend.remaining_secs)
        } else {
            format!("Gating audio in {:.1}s…", pend.remaining_secs)
        };
        cv.text(Font::Semibold, 12.0, lx, bar_y, p.warn, &lbl);
        cv.text_right(Font::Mono, 11.5, lx + lw, bar_y, p.warn, &format!("{:.0}%", pend.progress * 100.0));
        let track = Rect::new(lx, bar_y + 20.0, lw, 7.0);
        cv.rounded_ink(track, 3.5, theme::blend(p.panel, p.fg, 0.14), 255);
        cv.rounded_ink(
            Rect::new(track.x, track.y, (track.w * pend.progress).max(7.0), track.h),
            3.5,
            p.warn,
            255,
        );
    } else {
        let max_scale = (snap.sensor.eff_thresh as f32 * 2.5)
            .max(snap.sensor.avg_prox as f32 * 1.15)
            .max(4000.0);
        let fill_frac = (snap.sensor.avg_prox as f32 / max_scale).clamp(0.0, 1.0);
        let thresh_frac = (snap.sensor.eff_thresh as f32 / max_scale).clamp(0.02, 0.98);
        cv.text(Font::Regular, 12.0, lx, bar_y, p.muted, "Proximity level");
        cv.text_right(
            Font::Mono,
            12.0,
            lx + lw,
            bar_y,
            p.fg,
            &format!(
                "{} / {}",
                fmt_num(snap.sensor.avg_prox),
                fmt_num(snap.sensor.eff_thresh)
            ),
        );
        let track = Rect::new(lx, bar_y + 20.0, lw, 7.0);
        cv.rounded_ink(track, 3.5, theme::blend(p.panel, p.fg, 0.14), 255);
        let fill_col = if snap.sensor.effective_worn == Some(true) {
            p.ok
        } else {
            p.accent
        };
        if fill_frac > 0.005 {
            cv.rounded_ink(
                Rect::new(track.x, track.y, (track.w * fill_frac).max(7.0), track.h),
                3.5,
                fill_col,
                255,
            );
        }
        // Threshold tick marker
        let tx = track.x + track.w * thresh_frac;
        cv.line(tx, track.y - 3.0, tx, track.y + track.h + 3.0, 2.0, p.warn);
    }

    // Override segmented bar
    let ov_labels = ["Auto", "Force On", "Force Off", "Paused"];
    if let Some(idx) = draw_segment(
        ui,
        cv,
        p,
        Rect::new(lx, left_card.y + top_h - 48.0, lw, 34.0),
        &ov_labels,
        ui.settings.override_mode as usize,
        inp,
    ) {
        ui.settings.override_mode = OverrideMode::from_u8(idx as u8);
    }

    // ── Right Top Card: Live Audio Output & Input Gate Status ──
    let rx = right_card.x + 18.0;
    let rw = right_card.w - 36.0;
    cv.text(Font::Semibold, 11.0, rx, right_card.y + 16.0, p.muted, "AUDIO ENDPOINTS");
    if draw_btn(
        ui,
        cv,
        p,
        Rect::new(rx + rw - 82.0, right_card.y + 10.0, 82.0, 24.0),
        "Configure",
        false,
        false,
        inp,
    ) {
        ui.go(Page::Audio);
    }

    let out_dev = snap
        .audio
        .resolved_output_id
        .as_deref()
        .and_then(|id| snap.audio.outputs.iter().find(|d| d.id == id));
    draw_endpoint_summary(
        cv,
        p,
        Rect::new(rx, right_card.y + 44.0, rw, 66.0),
        "SPEAKERS",
        ui.settings.output.enabled,
        ui.settings.output.action,
        &snap.audio.resolved_output_name,
        out_dev,
        snap.audio.output_gated,
    );

    cv.fill_ink(Rect::new(rx, right_card.y + 118.0, rw, 1.0), p.line, 150);

    let in_dev = snap
        .audio
        .resolved_input_id
        .as_deref()
        .and_then(|id| snap.audio.inputs.iter().find(|d| d.id == id));
    draw_endpoint_summary(
        cv,
        p,
        Rect::new(rx, right_card.y + 128.0, rw, 66.0),
        "MICROPHONE",
        ui.settings.input.enabled,
        ui.settings.input.action,
        &snap.audio.resolved_input_name,
        in_dev,
        snap.audio.input_gated,
    );

    if let Some(ref err) = snap.audio.last_error {
        cv.text_clip(
            Font::Semibold,
            11.5,
            Rect::new(rx, right_card.y + top_h - 22.0, rw, 18.0),
            p.err,
            err,
            false,
        );
    }

    // ── Bottom Full-Width Card: Live Proximity Waveform ──
    let cx = chart_card.x + 18.0;
    let cw = chart_card.w - 36.0;
    cv.text(
        Font::Semibold,
        15.0,
        cx,
        chart_card.y + 16.0,
        p.fg,
        "Live Proximity Telemetry",
    );
    let stats = format!(
        "Raw {}   ·   Avg {}   ·   Threshold {} ±{}",
        fmt_num(snap.sensor.raw_prox),
        fmt_num(snap.sensor.avg_prox),
        fmt_num(snap.sensor.eff_thresh),
        snap.sensor.eff_hyst
    );
    cv.text_right(Font::Mono, 12.0, cx + cw, chart_card.y + 19.0, p.muted, &stats);

    let plot = Rect::new(cx, chart_card.y + 48.0, cw - 54.0, chart_card.h - 116.0);
    draw_proximity_chart(cv, p, plot, snap);

    // Footer timing summary + quick buttons
    let fy = chart_card.y + chart_card.h - 48.0;
    cv.fill_ink(Rect::new(cx, fy - 12.0, cw, 1.0), p.line, 140);
    let put_on_s = if ui.settings.put_on_delay_ms == 0 {
        "Instant".into()
    } else {
        format!("{:.1}s", ui.settings.put_on_delay_ms as f32 / 1000.0)
    };
    let take_off_s = format!("{:.1}s", ui.settings.take_off_delay_ms as f32 / 1000.0);
    let serial_txt = if snap.sensor.hmd_serial.is_empty() {
        "Bigscreen Beyond".into()
    } else {
        snap.sensor.hmd_serial.clone()
    };
    let footer_meta = format!(
        "{serial_txt}   ·   Put-on: {put_on_s}   ·   Take-off grace: {take_off_s}   ·   Fade: {} ms",
        ui.settings.fade_ms
    );
    cv.text_clip(
        Font::Regular,
        12.5,
        Rect::new(cx, fy, cw - 292.0, 32.0),
        p.muted,
        &footer_meta,
        false,
    );

    if draw_btn(
        ui,
        cv,
        p,
        Rect::new(cx + cw - 282.0, fy, 152.0, 32.0),
        "Calibrate Off-Head",
        false,
        false,
        inp,
    ) {
        act = UiAction::CalibrateOffHead;
    }
    if draw_btn(
        ui,
        cv,
        p,
        Rect::new(cx + cw - 120.0, fy, 120.0, 32.0),
        "Tune Sensor →",
        true,
        false,
        inp,
    ) {
        ui.go(Page::Sensor);
    }

    act
}

#[allow(clippy::too_many_arguments)]
fn draw_endpoint_summary(
    cv: &mut Canvas,
    p: Paint,
    r: Rect,
    kind: &str,
    enabled: bool,
    action: AudioAction,
    name: &str,
    dev: Option<&AudioDeviceInfo>,
    gated: bool,
) {
    cv.text(Font::Semibold, 10.5, r.x, r.y, p.muted, kind);
    let (badge_txt, badge_col) = if !enabled {
        ("BYPASSED", p.muted)
    } else if let Some(d) = dev {
        if d.disabled {
            ("HIDDEN", p.warn)
        } else if d.muted {
            ("MUTED", p.muted)
        } else {
            ("ACTIVE", p.ok)
        }
    } else if gated {
        ("GATED", p.warn)
    } else {
        ("NOT FOUND", p.err)
    };
    let bw = (cv.measure(Font::Semibold, 10.5, badge_txt) + 16.0).clamp(58.0, 94.0);
    draw_pill_badge(cv, p, Rect::new(r.x + r.w - bw, r.y - 3.0, bw, 20.0), badge_col, badge_txt);

    cv.text_clip(
        Font::Semibold,
        13.5,
        Rect::new(r.x, r.y + 18.0, r.w - 74.0, 22.0),
        p.fg,
        name,
        false,
    );
    let vol_txt = dev
        .filter(|d| !d.disabled)
        .map(|d| format!("{:.0}%", d.volume * 100.0))
        .unwrap_or_else(|| action.short_label().into());
    cv.text_right(Font::Mono, 12.0, r.x + r.w, r.y + 21.0, p.muted, &vol_txt);

    // Live audio peak bar
    let bar = Rect::new(r.x, r.y + 46.0, r.w, 6.0);
    cv.rounded_ink(bar, 3.0, theme::blend(p.panel, p.fg, 0.12), 255);
    let peak = dev.filter(|d| !d.disabled && !d.muted).map_or(0.0, |d| d.peak);
    if peak > 0.005 {
        let col = if peak > 0.85 { p.warn } else { p.ok };
        cv.rounded_ink(
            Rect::new(bar.x, bar.y, (bar.w * peak.clamp(0.0, 1.0)).max(6.0), bar.h),
            3.0,
            col,
            255,
        );
    }
}

fn draw_proximity_chart(cv: &mut Canvas, p: Paint, plot: Rect, snap: &AppSnapshot) {
    let bg = theme::blend(p.panel, p.bg, if p.dark { 0.45 } else { 0.30 });
    cv.rounded_ink(plot, 10.0, bg, 185);
    cv.ring_alpha(plot, 10.0, 1.0, p.line, 150);

    let max_hist = snap.sensor.history.iter().copied().max().unwrap_or(0);
    let y_max = (snap.sensor.eff_thresh.saturating_mul(2) as f32)
        .max(max_hist as f32 * 1.18)
        .max(3500.0);

    let y_for = |val: f32| -> f32 {
        let t = (val / y_max).clamp(0.0, 1.0);
        plot.y + plot.h - 10.0 - t * (plot.h - 20.0)
    };

    // Gridlines + right-side scale labels
    for step in 0..=3 {
        let v = y_max * (step as f32 / 3.0);
        let gy = y_for(v);
        cv.fill_ink(Rect::new(plot.x + 8.0, gy, plot.w - 16.0, 1.0), p.line, 95);
        cv.text(
            Font::Mono,
            10.5,
            plot.x + plot.w + 8.0,
            gy - 6.0,
            p.muted,
            &fmt_num(v.round() as u16),
        );
    }

    // Hysteresis deadband shading around threshold
    let th = snap.sensor.eff_thresh as f32;
    let hy = snap.sensor.eff_hyst as f32;
    let y_hi = y_for(th + hy);
    let y_lo = y_for((th - hy).max(0.0));
    cv.fill_ink(
        Rect::new(plot.x + 2.0, y_hi, plot.w - 4.0, (y_lo - y_hi).max(2.0)),
        p.warn,
        if p.dark { 34 } else { 26 },
    );

    // Dashed threshold line
    let y_th = y_for(th);
    cv.polyline(
        &[(plot.x + 8.0, y_th), (plot.x + plot.w - 8.0, y_th)],
        1.5,
        p.warn,
        true,
    );

    if snap.sensor.history.len() >= 2 {
        let n = snap.sensor.history.len();
        let mut pts = Vec::with_capacity(n);
        for (i, &val) in snap.sensor.history.iter().enumerate() {
            let x = plot.x + 10.0 + (i as f32 / (n - 1) as f32) * (plot.w - 20.0);
            pts.push((x, y_for(val as f32)));
        }
        let line_col = if snap.sensor.effective_worn == Some(true) {
            p.ok
        } else {
            p.accent
        };
        cv.chart_area(&pts, plot.y + plot.h - 4.0, line_col);
        cv.polyline(&pts, 2.2, line_col, false);
        if let Some(&(lx, ly)) = pts.last() {
            cv.dot(lx, ly, 4.5, line_col);
            cv.ring(Rect::new(lx - 7.0, ly - 7.0, 14.0, 14.0), 7.0, 1.2, line_col);
        }
    } else {
        let msg = if snap.sensor.hid_connected {
            "Waiting for Bigscreen Beyond 0x23 proximity reports…"
        } else if snap.sensor.openvr_connected {
            "Using SteamVR activity level (HID sensor disconnected)"
        } else {
            "Connect Bigscreen Beyond to view live proximity waveform"
        };
        cv.text_clip(Font::Regular, 13.0, plot, p.muted, msg, true);
    }
}

// ── 2. Audio Routing Page ───────────────────────────────────────────────────────

pub fn draw_audio(
    cv: &mut Canvas,
    p: Paint,
    ui: &mut UiState,
    snap: &AppSnapshot,
    area: Rect,
    inp: InputState,
) -> UiAction {
    let mut act = UiAction::None;
    let gap = 16.0;
    let half_w = (area.w - gap) * 0.5;
    let left_card = Rect::new(area.x, area.y, half_w, area.h);
    let right_card = Rect::new(area.x + half_w + gap, area.y, half_w, area.h);
    draw_card(ui, cv, p, left_card, inp);
    draw_card(ui, cv, p, right_card, inp);

    let mut out_cfg = ui.settings.output.clone();
    let mut out_scroll = ui.out_list_scroll;
    let mut fade_ms = ui.settings.fade_ms;
    draw_channel_card(
        cv,
        p,
        ui,
        left_card,
        "HEADSET OUTPUT (SPEAKERS)",
        "Gate headset speakers",
        "Auto-detect Beyond Audio Strap",
        &snap.audio.outputs,
        &mut out_cfg,
        &mut out_scroll,
        Some(&mut fade_ms),
        "out_list",
        inp,
    );
    ui.settings.output = out_cfg;
    ui.out_list_scroll = out_scroll;
    ui.settings.fade_ms = fade_ms;

    let mut in_cfg = ui.settings.input.clone();
    let mut in_scroll = ui.in_list_scroll;
    draw_channel_card(
        cv,
        p,
        ui,
        right_card,
        "HEADSET INPUT (MICROPHONE)",
        "Gate headset microphone",
        "Auto-detect Beyond Microphone",
        &snap.audio.inputs,
        &mut in_cfg,
        &mut in_scroll,
        None,
        "in_list",
        inp,
    );
    ui.settings.input = in_cfg;
    ui.in_list_scroll = in_scroll;

    // Refresh devices button anchored at bottom-right of right card
    if draw_btn(
        ui,
        cv,
        p,
        Rect::new(right_card.x + 18.0, right_card.y + right_card.h - 48.0, right_card.w - 36.0, 32.0),
        "Refresh Windows Audio Devices",
        false,
        false,
        inp,
    ) {
        act = UiAction::RefreshAudio;
    }

    act
}

#[allow(clippy::too_many_arguments)]
fn draw_channel_card(
    cv: &mut Canvas,
    p: Paint,
    ui: &mut UiState,
    card: Rect,
    heading: &str,
    toggle_label: &str,
    auto_label: &str,
    devices: &[AudioDeviceInfo],
    cfg: &mut ChannelConfig,
    scroll: &mut f32,
    fade_ms: Option<&mut u16>,
    scroll_id: &'static str,
    inp: InputState,
) {
    let x = card.x + 18.0;
    let w = card.w - 36.0;
    let mut y = card.y + 16.0;

    cv.text(Font::Semibold, 11.0, x, y, p.muted, heading);
    y += 22.0;

    if draw_toggle(ui, cv, p, Rect::new(x, y, w, 30.0), toggle_label, cfg.enabled, inp) {
        cfg.enabled = !cfg.enabled;
    }
    y += 38.0;

    cv.text(Font::Semibold, 11.0, x, y, p.muted, "ACTION WHEN OFF-HEAD");
    y += 18.0;
    let actions = ["Hide Device", "Switch Default", "Mute"];
    let cur_seg = match cfg.action {
        AudioAction::DisableDevice => 0,
        AudioAction::SwitchDefault => 1,
        AudioAction::Mute => 2,
    };
    if let Some(idx) = draw_segment(ui, cv, p, Rect::new(x, y, w, 32.0), &actions, cur_seg, inp) {
        cfg.action = match idx {
            0 => AudioAction::DisableDevice,
            1 => AudioAction::SwitchDefault,
            _ => AudioAction::Mute,
        };
    }
    y += 38.0;

    let hint = match cfg.action {
        AudioAction::DisableDevice => "Removes device from Windows Sound list; restores on wear.",
        AudioAction::SwitchDefault => "Switches Windows default to fallback when taken off.",
        AudioAction::Mute => "Mutes endpoint via WASAPI — zero app or VRChat disruption.",
    };
    cv.text_clip(Font::Regular, 11.5, Rect::new(x, y, w, 18.0), p.muted, hint, false);
    y += 26.0;

    // Target device selector list
    cv.text(Font::Semibold, 11.0, x, y, p.muted, "TARGET HEADSET DEVICE");
    y += 18.0;

    let visible_rows = 4usize;
    let row_h = 34.0;
    let list_h = visible_rows as f32 * row_h + 6.0;
    let list_r = Rect::new(x, y, w, list_h);
    let total_rows = devices.len() + 1; // +1 for Auto row
    if list_r.contains(inp.mx, inp.my) && inp.wheel.abs() > 0.01 {
        *scroll = (*scroll - inp.wheel).clamp(0.0, total_rows.saturating_sub(visible_rows) as f32);
    }
    let list_bg = theme::blend(p.panel, p.bg, if p.dark { 0.42 } else { 0.25 });
    cv.rounded_ink(list_r, 10.0, list_bg, 200);
    cv.ring_alpha(list_r, 10.0, 1.0, p.line, 150);

    let first = (*scroll).floor() as usize;
    let inner_w = if total_rows > visible_rows { w - 18.0 } else { w - 8.0 };
    for slot in 0..visible_rows {
        let idx = first + slot;
        if idx >= total_rows {
            break;
        }
        let rr = Rect::new(x + 4.0, y + 3.0 + slot as f32 * row_h, inner_w, row_h - 3.0);
        cv.register(rr);
        let hov = rr.contains(inp.mx, inp.my);
        let (is_sel, label, tag, tag_col) = if idx == 0 {
            (cfg.target_id.is_empty(), auto_label, "AUTO", p.accent)
        } else {
            let d = &devices[idx - 1];
            let sel = cfg.target_id == d.id;
            let (t, tc) = if d.disabled {
                ("DISABLED", p.warn)
            } else if d.is_beyond {
                ("BEYOND", p.ok)
            } else if d.is_default_console {
                ("DEFAULT", p.accent)
            } else {
                ("", p.muted)
            };
            (sel, d.name.as_str(), t, tc)
        };
        if is_sel || hov {
            let fill = if is_sel {
                theme::blend(p.raised, p.accent, if p.dark { 0.28 } else { 0.18 })
            } else {
                theme::blend(p.raised, p.fg, 0.08)
            };
            cv.rounded_ink(rr, 7.0, fill, 225);
        }
        cv.dot(
            rr.x + 11.0,
            rr.y + rr.h * 0.5,
            3.6,
            if is_sel { p.accent } else { theme::blend(p.muted, p.panel, 0.4) },
        );
        let tag_w = if tag.is_empty() { 0.0 } else { 62.0 };
        cv.text_clip(
            if is_sel { Font::Semibold } else { Font::Regular },
            12.5,
            Rect::new(rr.x + 22.0, rr.y, rr.w - 26.0 - tag_w, rr.h),
            if is_sel { p.fg } else { p.muted },
            label,
            false,
        );
        if !tag.is_empty() {
            cv.text_right(Font::Semibold, 10.0, rr.x + rr.w - 8.0, rr.y + 10.0, tag_col, tag);
        }
        if hov && inp.clicked {
            cfg.target_id = if idx == 0 {
                String::new()
            } else {
                devices[idx - 1].id.clone()
            };
        }
    }
    draw_scrollbar(
        ui,
        cv,
        p,
        scroll_id,
        Rect::new(list_r.x + list_r.w - 11.0, list_r.y + 6.0, 6.0, list_r.h - 12.0),
        scroll,
        visible_rows,
        total_rows,
        inp,
    );
    y += list_h + 14.0;

    // Mode-specific options
    match cfg.action {
        AudioAction::Mute => {
            if let Some(fade) = fade_ms {
                let mut f = f32::from(*fade);
                let txt = if *fade == 0 {
                    "Instant".into()
                } else {
                    format!("{fade} ms")
                };
                if draw_slider(
                    ui,
                    cv,
                    p,
                    "fade_ms",
                    Rect::new(x, y, w, 36.0),
                    "Smooth volume fade",
                    &txt,
                    &mut f,
                    0.0,
                    1000.0,
                    inp,
                ) {
                    *fade = ((f / 20.0).round() * 20.0).clamp(0.0, 1000.0) as u16;
                }
            }
        }
        AudioAction::SwitchDefault => {
            cv.text(Font::Semibold, 11.0, x, y, p.muted, "FALLBACK DEVICE (OFF-HEAD)");
            y += 18.0;
            // Cycle pill for fallback device (clean, compact, works with any number of devices!)
            let non_target: Vec<&AudioDeviceInfo> = devices
                .iter()
                .filter(|d| !d.disabled && d.id != cfg.target_id && !(cfg.target_id.is_empty() && d.is_beyond))
                .collect();
            let cur_fb_name = if cfg.fallback_id.is_empty() {
                "Auto (previous default device)"
            } else {
                non_target
                    .iter()
                    .find(|d| d.id == cfg.fallback_id)
                    .map(|d| d.name.as_str())
                    .unwrap_or("Auto (previous default device)")
            };
            if draw_btn(ui, cv, p, Rect::new(x, y, w, 32.0), cur_fb_name, false, false, inp) {
                if non_target.is_empty() {
                    cfg.fallback_id.clear();
                } else if cfg.fallback_id.is_empty() {
                    cfg.fallback_id = non_target[0].id.clone();
                } else if let Some(pos) = non_target.iter().position(|d| d.id == cfg.fallback_id) {
                    if pos + 1 < non_target.len() {
                        cfg.fallback_id = non_target[pos + 1].id.clone();
                    } else {
                        cfg.fallback_id.clear();
                    }
                } else {
                    cfg.fallback_id.clear();
                }
            }
            y += 40.0;
            if draw_toggle(
                ui,
                cv,
                p,
                Rect::new(x, y, w, 28.0),
                "Also mute Beyond when switching away",
                cfg.also_mute_on_switch,
                inp,
            ) {
                cfg.also_mute_on_switch = !cfg.also_mute_on_switch;
            }
            y += 32.0;
            if draw_toggle(
                ui,
                cv,
                p,
                Rect::new(x, y, w, 28.0),
                "Also switch Communications role",
                cfg.include_comms_role,
                inp,
            ) {
                cfg.include_comms_role = !cfg.include_comms_role;
            }
        }
        AudioAction::DisableDevice => {
            cv.text(Font::Semibold, 11.0, x, y, p.muted, "FALLBACK DEVICE (WHEN HIDDEN)");
            y += 18.0;
            let non_target: Vec<&AudioDeviceInfo> = devices
                .iter()
                .filter(|d| !d.disabled && d.id != cfg.target_id && !(cfg.target_id.is_empty() && d.is_beyond))
                .collect();
            let cur_fb_name = if cfg.fallback_id.is_empty() {
                "Auto (Windows / previous default)"
            } else {
                non_target
                    .iter()
                    .find(|d| d.id == cfg.fallback_id)
                    .map(|d| d.name.as_str())
                    .unwrap_or("Auto (Windows / previous default)")
            };
            if draw_btn(ui, cv, p, Rect::new(x, y, w, 32.0), cur_fb_name, false, false, inp) {
                if non_target.is_empty() {
                    cfg.fallback_id.clear();
                } else if cfg.fallback_id.is_empty() {
                    cfg.fallback_id = non_target[0].id.clone();
                } else if let Some(pos) = non_target.iter().position(|d| d.id == cfg.fallback_id) {
                    if pos + 1 < non_target.len() {
                        cfg.fallback_id = non_target[pos + 1].id.clone();
                    } else {
                        cfg.fallback_id.clear();
                    }
                } else {
                    cfg.fallback_id.clear();
                }
            }
            y += 40.0;
            if draw_toggle(
                ui,
                cv,
                p,
                Rect::new(x, y, w, 28.0),
                "Set as Windows default when worn",
                cfg.set_default_on_enable,
                inp,
            ) {
                cfg.set_default_on_enable = !cfg.set_default_on_enable;
            }
            y += 32.0;
            if draw_toggle(
                ui,
                cv,
                p,
                Rect::new(x, y, w, 28.0),
                "Also switch Communications role",
                cfg.include_comms_role,
                inp,
            ) {
                cfg.include_comms_role = !cfg.include_comms_role;
            }
            y += 36.0;
            cv.text(
                Font::Regular,
                11.5,
                x,
                y,
                p.muted,
                "Hides the device from Sound output (Win+Ctrl+V) off-head",
            );
            cv.text(
                Font::Regular,
                11.5,
                x,
                y + 16.0,
                p.muted,
                "and re-enables it automatically when put back on.",
            );
        }
    }
}

// ── 3. Proximity Sensor & Timing Page ───────────────────────────────────────────

pub fn draw_sensor(
    cv: &mut Canvas,
    p: Paint,
    ui: &mut UiState,
    snap: &AppSnapshot,
    area: Rect,
    inp: InputState,
) -> UiAction {
    let mut act = UiAction::None;
    let gap = 16.0;
    let half_w = (area.w - gap) * 0.5;
    let left_card = Rect::new(area.x, area.y, half_w, area.h);
    let right_card = Rect::new(area.x + half_w + gap, area.y, half_w, area.h);
    draw_card(ui, cv, p, left_card, inp);
    draw_card(ui, cv, p, right_card, inp);

    // ── Left Card: Sensor Source & Calibration ──
    let lx = left_card.x + 18.0;
    let lw = left_card.w - 36.0;
    let mut y = left_card.y + 16.0;

    cv.text(Font::Semibold, 11.0, lx, y, p.muted, "DETECTION SOURCE");
    y += 18.0;
    let sources = ["Auto", "Direct HID", "SteamVR"];
    if let Some(idx) = draw_segment(
        ui,
        cv,
        p,
        Rect::new(lx, y, lw, 32.0),
        &sources,
        ui.settings.sensor_source as usize,
        inp,
    ) {
        ui.settings.sensor_source = SensorSource::from_u8(idx as u8);
    }
    y += 46.0;

    // Live proximity readout box
    let meter_box = Rect::new(lx, y, lw, 68.0);
    cv.rounded_ink(
        meter_box,
        10.0,
        theme::blend(p.panel, p.bg, if p.dark { 0.42 } else { 0.25 }),
        200,
    );
    cv.ring_alpha(meter_box, 10.0, 1.0, p.line, 145);
    cv.text(Font::Semibold, 11.0, lx + 12.0, y + 10.5, p.muted, "LIVE");
    cv.text_right(
        Font::Mono,
        11.5,
        lx + lw - 12.0,
        y + 10.5,
        p.fg,
        &format!(
            "raw {} · avg {} · th {}",
            fmt_num(snap.sensor.raw_prox),
            fmt_num(snap.sensor.avg_prox),
            fmt_num(snap.sensor.eff_thresh)
        ),
    );
    let max_v = (snap.sensor.eff_thresh as f32 * 2.5)
        .max(snap.sensor.avg_prox as f32 * 1.15)
        .max(4000.0);
    let bar = Rect::new(lx + 12.0, y + 40.0, lw - 24.0, 9.0);
    cv.rounded_ink(bar, 4.5, theme::blend(p.panel, p.fg, 0.14), 255);
    let fill = (snap.sensor.avg_prox as f32 / max_v).clamp(0.0, 1.0);
    let th_x = bar.x + bar.w * (snap.sensor.eff_thresh as f32 / max_v).clamp(0.02, 0.98);
    if fill > 0.005 {
        cv.rounded_ink(
            Rect::new(bar.x, bar.y, (bar.w * fill).max(9.0), bar.h),
            4.5,
            if snap.sensor.effective_worn == Some(true) { p.ok } else { p.accent },
            255,
        );
    }
    cv.line(th_x, bar.y - 3.0, th_x, bar.y + bar.h + 3.0, 2.0, p.warn);
    y += 82.0;

    cv.text(Font::Semibold, 11.0, lx, y, p.muted, "THRESHOLD MODE");
    y += 18.0;
    if let Some(idx) = draw_segment(
        ui,
        cv,
        p,
        Rect::new(lx, y, lw, 32.0),
        &["Factory + Offset", "Custom"],
        ui.settings.threshold_mode as usize,
        inp,
    ) {
        ui.settings.threshold_mode = ThresholdMode::from_u8(idx as u8);
    }
    y += 44.0;

    match ui.settings.threshold_mode {
        ThresholdMode::Factory => {
            let fc = &snap.sensor.factory_cal;
            let f_txt = if fc.loaded_from_disk {
                format!(
                    "Flash ({})  thresh {} · hyst {} · cal {}",
                    fc.serial, fc.thresh, fc.hyst, fc.cal
                )
            } else {
                format!("Default calibration  thresh {} · hyst {}", fc.thresh, fc.hyst)
            };
            cv.text_clip(Font::Mono, 11.5, Rect::new(lx, y, lw, 20.0), p.muted, &f_txt, false);
            y += 28.0;

            let mut off = ui.settings.sensitivity_offset as f32;
            let off_txt = format!("{:+}", ui.settings.sensitivity_offset);
            if draw_slider(
                ui,
                cv,
                p,
                "sens_offset",
                Rect::new(lx, y, lw, 36.0),
                "Sensitivity offset",
                &off_txt,
                &mut off,
                -1500.0,
                1500.0,
                inp,
            ) {
                ui.settings.sensitivity_offset = ((off / 25.0).round() * 25.0) as i32;
            }
            y += 48.0;
        }
        ThresholdMode::Custom => {
            let mut th = f32::from(ui.settings.custom_threshold);
            let th_txt = fmt_num(ui.settings.custom_threshold);
            if draw_slider(
                ui,
                cv,
                p,
                "custom_thresh",
                Rect::new(lx, y, lw, 36.0),
                "Custom threshold",
                &th_txt,
                &mut th,
                200.0,
                15000.0,
                inp,
            ) {
                ui.settings.custom_threshold = ((th / 50.0).round() * 50.0).clamp(200.0, 15000.0) as u16;
            }
            y += 46.0;

            let mut hy = f32::from(ui.settings.hysteresis);
            let hy_txt = format!("±{}", ui.settings.hysteresis);
            if draw_slider(
                ui,
                cv,
                p,
                "custom_hyst",
                Rect::new(lx, y, lw, 36.0),
                "Hysteresis deadband",
                &hy_txt,
                &mut hy,
                25.0,
                1000.0,
                inp,
            ) {
                ui.settings.hysteresis = ((hy / 25.0).round() * 25.0).clamp(25.0, 1000.0) as u16;
            }
            y += 46.0;
        }
    }

    let mut avg_n = f32::from(ui.settings.moving_avg_samples);
    let avg_txt = format!("{} samples", ui.settings.moving_avg_samples);
    if draw_slider(
        ui,
        cv,
        p,
        "moving_avg",
        Rect::new(lx, y, lw, 36.0),
        "Moving average smoothing",
        &avg_txt,
        &mut avg_n,
        1.0,
        10.0,
        inp,
    ) {
        ui.settings.moving_avg_samples = avg_n.round().clamp(1.0, 10.0) as u8;
    }

    let btn_y = left_card.y + left_card.h - 48.0;
    let bw = (lw - 10.0) * 0.5;
    if draw_btn(ui, cv, p, Rect::new(lx, btn_y, bw, 32.0), "Calibrate Off-Head", true, false, inp) {
        act = UiAction::CalibrateOffHead;
    }
    if draw_btn(ui, cv, p, Rect::new(lx + bw + 10.0, btn_y, bw, 32.0), "Reset Factory", false, false, inp) {
        act = UiAction::ResetFactoryThreshold;
    }

    // ── Right Card: Timing, Disconnect Behavior & Hardware Telemetry ──
    let rx = right_card.x + 18.0;
    let rw = right_card.w - 36.0;
    let mut ry = right_card.y + 16.0;

    cv.text(Font::Semibold, 11.0, rx, ry, p.muted, "TRANSITION TIMING");
    ry += 22.0;

    let mut on_ms = ui.settings.put_on_delay_ms as f32;
    let on_txt = if ui.settings.put_on_delay_ms == 0 {
        "Instant".into()
    } else {
        format!("{:.2}s", ui.settings.put_on_delay_ms as f32 / 1000.0)
    };
    if draw_slider(
        ui,
        cv,
        p,
        "put_on_delay",
        Rect::new(rx, ry, rw, 36.0),
        "Put-on activation delay",
        &on_txt,
        &mut on_ms,
        0.0,
        5000.0,
        inp,
    ) {
        ui.settings.put_on_delay_ms = ((on_ms / 50.0).round() * 50.0).clamp(0.0, 5000.0) as u32;
    }
    ry += 48.0;

    let mut off_ms = ui.settings.take_off_delay_ms as f32;
    let off_txt = if ui.settings.take_off_delay_ms == 0 {
        "Instant".into()
    } else {
        format!("{:.2}s", ui.settings.take_off_delay_ms as f32 / 1000.0)
    };
    if draw_slider(
        ui,
        cv,
        p,
        "take_off_delay",
        Rect::new(rx, ry, rw, 36.0),
        "Take-off grace delay",
        &off_txt,
        &mut off_ms,
        0.0,
        30000.0,
        inp,
    ) {
        ui.settings.take_off_delay_ms = ((off_ms / 250.0).round() * 250.0).clamp(0.0, 30000.0) as u32;
    }
    ry += 52.0;

    cv.fill_ink(Rect::new(rx, ry, rw, 1.0), p.line, 150);
    ry += 14.0;
    cv.text(Font::Semibold, 11.0, rx, ry, p.muted, "WHEN SENSOR DISCONNECTED");
    ry += 18.0;
    if let Some(idx) = draw_segment(
        ui,
        cv,
        p,
        Rect::new(rx, ry, rw, 32.0),
        &["Treat as Off-Head", "Leave Unchanged"],
        ui.settings.disconnect_behavior as usize,
        inp,
    ) {
        ui.settings.disconnect_behavior = DisconnectBehavior::from_u8(idx as u8);
    }
    ry += 44.0;

    if draw_toggle(
        ui,
        cv,
        p,
        Rect::new(rx, ry, rw, 28.0),
        "Treat SteamVR Timeout as Worn",
        ui.settings.treat_timeout_as_worn,
        inp,
    ) {
        ui.settings.treat_timeout_as_worn = !ui.settings.treat_timeout_as_worn;
    }
    ry += 40.0;

    cv.fill_ink(Rect::new(rx, ry, rw, 1.0), p.line, 150);
    ry += 14.0;
    cv.text(Font::Semibold, 11.0, rx, ry, p.muted, "HEADSET TELEMETRY (HID 0x23)");
    ry += 22.0;

    let temp_fmt = |t: Option<f32>| t.map_or_else(|| "—".into(), |v| format!("{v:.1} °C"));
    let rows = [
        (
            "Headset",
            if snap.sensor.hmd_model.is_empty() {
                "Disconnected".into()
            } else if snap.sensor.hmd_serial.is_empty() {
                snap.sensor.hmd_model.clone()
            } else {
                format!("{} ({})", snap.sensor.hmd_model, snap.sensor.hmd_serial)
            },
        ),
        (
            "SteamVR Activity",
            snap.sensor.openvr_activity.label().to_string(),
        ),
        (
            "Mainboard / Fan",
            format!("{}  ·  duty {}", temp_fmt(snap.sensor.mainboard_c), snap.sensor.fan_duty),
        ),
        (
            "OLED L / R Temps",
            format!(
                "{}  /  {}",
                temp_fmt(snap.sensor.disp_left_c),
                temp_fmt(snap.sensor.disp_right_c)
            ),
        ),
        (
            "Firmware State",
            if snap.sensor.hid_streaming {
                let unit = if snap.sensor.hid_samples == 1 { "pkt" } else { "pkts" };
                format!("0x{:02X}  ·  {} {unit}", snap.sensor.fw_state, snap.sensor.hid_samples)
            } else {
                "—".into()
            },
        ),
    ];
    for (k, v) in rows {
        cv.text(Font::Regular, 12.5, rx, ry, p.muted, k);
        cv.text_right(Font::Mono, 12.0, rx + rw, ry + 0.5, p.fg, &v);
        ry += 25.0;
    }

    act
}

// ── 4. Activity Log Page ────────────────────────────────────────────────────────

pub fn draw_log(
    cv: &mut Canvas,
    p: Paint,
    ui: &mut UiState,
    snap: &AppSnapshot,
    area: Rect,
    inp: InputState,
) -> UiAction {
    let mut act = UiAction::None;
    let top_h = 68.0;
    let top_card = Rect::new(area.x, area.y, area.w, top_h);
    let log_card = Rect::new(area.x, area.y + top_h + 14.0, area.w, area.h - top_h - 14.0);
    draw_card(ui, cv, p, top_card, inp);
    draw_card(ui, cv, p, log_card, inp);

    let tx = top_card.x + 18.0;
    let tw = top_card.w - 36.0;
    cv.text(
        Font::Semibold,
        14.0,
        tx,
        top_card.y + 14.0,
        p.fg,
        &format!("{} recorded events", snap.logs.len()),
    );
    let sub = format!(
        "Source: {}  ·  HID packets: {}  ·  Output: {}",
        snap.sensor.active_source, snap.sensor.hid_samples, snap.audio.resolved_output_name
    );
    cv.text_clip(
        Font::Regular,
        12.0,
        Rect::new(tx, top_card.y + 38.0, tw - 260.0, 20.0),
        p.muted,
        &sub,
        false,
    );
    if draw_btn(
        ui,
        cv,
        p,
        Rect::new(tx + tw - 246.0, top_card.y + 18.0, 146.0, 32.0),
        "Copy Diagnostics",
        false,
        false,
        inp,
    ) {
        act = UiAction::CopyDiagnostics;
    }
    if draw_btn(
        ui,
        cv,
        p,
        Rect::new(tx + tw - 90.0, top_card.y + 18.0, 90.0, 32.0),
        "Clear Log",
        false,
        false,
        inp,
    ) {
        act = UiAction::ClearLogs;
    }

    // Scrollable newest-first log list
    let lx = log_card.x + 18.0;
    let lw = log_card.w - 36.0;
    let list_r = Rect::new(lx, log_card.y + 16.0, lw, log_card.h - 32.0);
    let row_h = 28.0;
    let visible = (list_r.h / row_h).floor().max(1.0) as usize;
    let total = snap.logs.len();

    if list_r.contains(inp.mx, inp.my) && inp.wheel.abs() > 0.01 {
        ui.log_scroll = (ui.log_scroll - inp.wheel * 2.0)
            .clamp(0.0, total.saturating_sub(visible) as f32);
    }

    if total == 0 {
        cv.text_clip(
            Font::Regular,
            13.0,
            list_r,
            p.muted,
            "No events yet — put on or take off your Bigscreen Beyond to see transitions.",
            true,
        );
    } else {
        let first = ui.log_scroll.floor() as usize;
        for slot in 0..visible {
            let rev_idx = first + slot;
            if rev_idx >= total {
                break;
            }
            let entry = &snap.logs[total - 1 - rev_idx];
            let ry = list_r.y + slot as f32 * row_h;
            let dot_col = match entry.level {
                1 => p.ok,
                2 => p.warn,
                3 => p.err,
                _ => p.muted,
            };
            cv.dot(lx + 6.0, ry + 13.0, 3.2, dot_col);
            let ts = startup::format_local_hms(entry.ts, ui.offset_secs);
            cv.text(Font::Mono, 11.5, lx + 18.0, ry + 6.5, p.muted, &ts);
            cv.text_clip(
                Font::Regular,
                12.5,
                Rect::new(lx + 92.0, ry, lw - 110.0, row_h),
                if entry.level == 3 { p.err } else { p.fg },
                &entry.message,
                false,
            );
            if slot + 1 < visible && rev_idx + 1 < total {
                cv.fill_ink(Rect::new(lx, ry + row_h - 1.0, lw - 14.0, 1.0), p.line, 80);
            }
        }
    }

    let mut log_scroll = ui.log_scroll;
    draw_scrollbar(
        ui,
        cv,
        p,
        "activity_log",
        Rect::new(list_r.x + list_r.w - 8.0, list_r.y, 6.0, list_r.h),
        &mut log_scroll,
        visible,
        total,
        inp,
    );
    ui.log_scroll = log_scroll;

    act
}

// ── 5. Startup & App Page ───────────────────────────────────────────────────────

pub fn draw_startup(
    cv: &mut Canvas,
    p: Paint,
    ui: &mut UiState,
    area: Rect,
    inp: InputState,
) -> UiAction {
    let mut act = UiAction::None;
    let gap = 16.0;
    let half_w = (area.w - gap) * 0.5;
    let left_card = Rect::new(area.x, area.y, half_w, area.h);
    let right_card = Rect::new(area.x + half_w + gap, area.y, half_w, area.h);
    draw_card(ui, cv, p, left_card, inp);
    draw_card(ui, cv, p, right_card, inp);

    // ── Left Card: Auto-Start (Windows Login + SteamVR) ──
    let lx = left_card.x + 18.0;
    let lw = left_card.w - 36.0;
    let mut y = left_card.y + 16.0;

    cv.text(Font::Semibold, 11.0, lx, y, p.muted, "AUTO-START");
    y += 24.0;

    let win_on = matches!(ui.win_startup, Startup::Enabled(true));
    let (win_badge, win_col) = match ui.win_startup {
        Startup::Enabled(true) => ("ENABLED", p.ok),
        Startup::Enabled(false) => ("OFF", p.muted),
        Startup::Checking => ("CHECKING", p.warn),
        Startup::Unavailable => ("UNAVAILABLE", p.err),
    };
    draw_pill_badge(cv, p, Rect::new(lx + lw - 76.0, left_card.y + 12.0, 76.0, 20.0), win_col, win_badge);

    if draw_toggle(
        ui,
        cv,
        p,
        Rect::new(lx, y, lw, 32.0),
        "Start with Windows (system tray)",
        win_on,
        inp,
    ) {
        act = UiAction::ToggleWindowsStartup;
    }
    y += 34.0;
    cv.text_clip(
        Font::Regular,
        12.0,
        Rect::new(lx, y, lw, 20.0),
        p.muted,
        "Adds HKCU\\...\\Run (--background) for auto-gating at sign-in.",
        false,
    );
    y += 30.0;

    cv.fill_ink(Rect::new(lx, y, lw, 1.0), p.line, 140);
    y += 16.0;

    let svr_on = matches!(ui.steamvr_startup, Startup::Enabled(true));
    let svr_lbl = match ui.steamvr_startup {
        Startup::Unavailable => "Start with SteamVR (not detected)",
        _ => "Start with SteamVR (.vrmanifest)",
    };
    if draw_toggle(ui, cv, p, Rect::new(lx, y, lw, 32.0), svr_lbl, svr_on, inp) {
        act = UiAction::ToggleSteamVrStartup;
    }
    y += 34.0;
    cv.text_clip(
        Font::Regular,
        12.0,
        Rect::new(lx, y, lw, 20.0),
        p.muted,
        "Registers a .vrmanifest so SteamVR launches Beyond Audio.",
        false,
    );
    y += 32.0;

    cv.fill_ink(Rect::new(lx, y, lw, 1.0), p.line, 140);
    y += 16.0;

    if draw_toggle(
        ui,
        cv,
        p,
        Rect::new(lx, y, lw, 32.0),
        "Start minimized to system tray",
        ui.settings.start_minimized,
        inp,
    ) {
        ui.settings.start_minimized = !ui.settings.start_minimized;
    }
    y += 34.0;
    cv.text_clip(
        Font::Regular,
        12.0,
        Rect::new(lx, y, lw, 20.0),
        p.muted,
        "Starts silently in the system tray even when opened manually.",
        false,
    );
    y += 38.0;

    // Registry command status box
    let cmd_box = Rect::new(lx, y, lw, 78.0);
    cv.rounded_ink(
        cmd_box,
        10.0,
        theme::blend(p.panel, p.bg, if p.dark { 0.42 } else { 0.25 }),
        200,
    );
    cv.ring_alpha(cmd_box, 10.0, 1.0, p.line, 145);
    cv.text(Font::Semibold, 10.5, lx + 12.0, y + 10.0, p.muted, "WINDOWS RUN ENTRY");
    let reg_cmd = startup::registered_command();
    let expected = startup::expected_command().ok();
    let mismatch = reg_cmd
        .as_deref()
        .zip(expected.as_deref())
        .is_some_and(|(cur, exp)| !cur.eq_ignore_ascii_case(exp));
    if mismatch {
        draw_pill_badge(cv, p, Rect::new(lx + lw - 110.0, y + 7.0, 98.0, 19.0), p.warn, "MOVED EXE");
    }
    let display_cmd = reg_cmd.unwrap_or_else(|| "Not registered (toggle Start with Windows above)".into());
    cv.text_clip(
        Font::Mono,
        11.0,
        Rect::new(lx + 12.0, y + 32.0, lw - 24.0, 34.0),
        if mismatch { p.warn } else { p.fg },
        &display_cmd,
        false,
    );

    let btn_y = left_card.y + left_card.h - 48.0;
    let bw = (lw - 10.0) * 0.5;
    if draw_btn(ui, cv, p, Rect::new(lx, btn_y, bw, 32.0), "Open Settings Folder", false, false, inp) {
        act = UiAction::OpenSettingsFolder;
    }
    if draw_btn(ui, cv, p, Rect::new(lx + bw + 10.0, btn_y, bw, 32.0), "Copy EXE Path", false, false, inp) {
        act = UiAction::CopyExePath;
    }

    // ── Right Card: Lifecycle, Safety & Paths ──
    let rx = right_card.x + 18.0;
    let rw = right_card.w - 36.0;
    let mut ry = right_card.y + 16.0;

    cv.text(Font::Semibold, 11.0, rx, ry, p.muted, "LIFECYCLE & SAFETY");
    ry += 24.0;

    if draw_toggle(
        ui,
        cv,
        p,
        Rect::new(rx, ry, rw, 32.0),
        "Restore headset audio on quit",
        ui.settings.restore_on_exit,
        inp,
    ) {
        ui.settings.restore_on_exit = !ui.settings.restore_on_exit;
    }
    ry += 34.0;
    cv.text_clip(
        Font::Regular,
        12.0,
        Rect::new(rx, ry, rw, 20.0),
        p.muted,
        "Re-enables or unmutes Beyond audio cleanly when quitting.",
        false,
    );
    ry += 38.0;

    cv.fill_ink(Rect::new(rx, ry, rw, 1.0), p.line, 140);
    ry += 16.0;
    cv.text(Font::Semibold, 11.0, rx, ry, p.muted, "INSTALLATION & CLI");
    ry += 24.0;

    let settings_file = crate::config::settings_path()
        .map(|pb| pb.display().to_string())
        .unwrap_or_else(|_| "%LOCALAPPDATA%\\Beyond Audio\\settings.json".into());
    let exe_path = startup::current_exe_display();
    let info_rows = [
        ("Version", format!("v{}", env!("CARGO_PKG_VERSION"))),
        ("Executable", exe_path),
        ("Settings JSON", settings_file),
        ("Tray Daemon CLI", "--background  |  --register  |  --probe".into()),
    ];
    for (k, v) in info_rows {
        cv.text(Font::Semibold, 11.5, rx, ry, p.muted, k);
        ry += 17.0;
        cv.text_clip(Font::Mono, 11.0, Rect::new(rx, ry, rw, 20.0), p.fg, &v, false);
        ry += 28.0;
    }

    let rbtn_y = right_card.y + right_card.h - 48.0;
    let armed = ui.confirm_quit_until.is_some_and(|t| inp.now < t);
    let quit_lbl = if armed { "Confirm Quit?" } else { "Quit Beyond Audio" };
    if draw_btn(ui, cv, p, Rect::new(rx, rbtn_y, (rw - 10.0) * 0.5, 32.0), "Restore Audio Now", false, false, inp) {
        act = UiAction::RestoreAudioNow;
    }
    if draw_btn(
        ui,
        cv,
        p,
        Rect::new(rx + (rw - 10.0) * 0.5 + 10.0, rbtn_y, (rw - 10.0) * 0.5, 32.0),
        quit_lbl,
        false,
        armed,
        inp,
    ) {
        if armed {
            act = UiAction::Quit;
        } else {
            ui.confirm_quit_until = Some(inp.now + std::time::Duration::from_secs(4));
        }
    }

    act
}
