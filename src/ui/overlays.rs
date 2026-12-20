//! Liquid Glass modals: Appearance Studio (6 presets, 8 color groups + 2D HSV popover,
//! Accent Hue Shift rainbow slider + Reset hue, 4 optical profiles, 5 optical sliders,
//! Reduce transparency & Reduce motion) and Options modal (Windows/SteamVR startup & exit).

use super::{
    Overlay, Paint, Startup, UiAction, UiState, anim_key, anim_peek, anim_step, anim_step_from,
    draw_btn, draw_hex_input, draw_segment, draw_slider, draw_toggle, scale_stop_labels,
    spring_peek, spring_step_snap,
};
use crate::canvas::{Canvas, Font, GlassCorner, GlassKind, Rect};
use crate::config::UI_SCALE_STOPS;
use crate::native::InputState;
use crate::theme::{self, COLOR_SLOT_COUNT, GLASS_PRESETS, NAMES, PRESETS, Theme};
use std::time::Duration;

const SURFACE_SWATCHES: [u32; 12] = [
    0x08_080a, 0x18_181c, 0x0b_1724, 0x14_283b, 0x14_0e21, 0x21_1018, 0x0d_1c16, 0x1f_1b18,
    0x2c_2c34, 0xee_f2f7, 0xfa_fafd, 0xff_ffff,
];
const INK_SWATCHES: [u32; 12] = [
    0x78_b7ff, 0x06_63cd, 0x5e_ead4, 0x89_dbac, 0xb8_9aff, 0xff_9ac4, 0xff_9f5a, 0xfb_bf24,
    0xf8_7171, 0xff_ffff, 0xd8_dce6, 0x18_1920,
];
const GROUP_LABELS: [&str; COLOR_SLOT_COUNT] = [
    "Background",
    "Panels",
    "Text",
    "Accent",
    "Sidebar",
    "Controls",
    "Borders",
    "Secondary",
];

fn inert_input(inp: InputState) -> InputState {
    InputState {
        mx: -999.0,
        my: -999.0,
        pressed: false,
        down: false,
        clicked: false,
        wheel: 0.0,
        ctrl: inp.ctrl,
        now: inp.now,
    }
}

fn appearance_metrics(modal: Rect) -> (f32, f32, f32, f32, f32) {
    let pad = 22.0;
    let gap = 28.0;
    let col_w = (modal.w - pad * 2.0 - gap) * 0.5;
    let lx = modal.x + pad;
    let rx = lx + col_w + gap;
    let top_y = modal.y + 62.0;
    (pad, col_w, lx, rx, top_y)
}

fn color_chip_rect(modal: Rect, slot: usize) -> Rect {
    let (_, col_w, lx, _, top_y) = appearance_metrics(modal);
    let cw = (col_w - 8.0) * 0.5;
    let col = (slot % 2) as f32;
    let row = (slot / 2) as f32;
    Rect::new(lx + col * (cw + 8.0), top_y + 138.0 + row * 42.0, cw, 34.0)
}

fn color_popover_rect(modal: Rect, slot: usize, lw: f32, lh: f32) -> Rect {
    let chip = color_chip_rect(modal, slot);
    let pop_w = 324.0;
    let pop_h = 294.0;
    let x = (chip.x + chip.w + 12.0).clamp(14.0, (lw - pop_w - 14.0).max(14.0));
    let y = (chip.y - 54.0).clamp(14.0, (lh - pop_h - 14.0).max(14.0));
    Rect::new(x, y, pop_w, pop_h)
}

fn rect_union(a: Rect, b: Rect) -> Rect {
    let x0 = a.x.min(b.x);
    let y0 = a.y.min(b.y);
    let x1 = (a.x + a.w).max(b.x + b.w);
    let y1 = (a.y + a.h).max(b.y + b.h);
    Rect::new(x0, y0, x1 - x0, y1 - y0)
}

pub fn modal_backdrop_clip(ui: &UiState, lw: f32, lh: f32) -> Option<Rect> {
    if ui.modal_drag_anchor.is_some() {
        return None;
    }
    let (mw, mh) = match ui.overlay {
        Overlay::Appearance => (760.0, 586.0),
        Overlay::Options => (488.0, 390.0),
        Overlay::None => return None,
    };
    let base_x = (lw - mw) * 0.5;
    let base_y = (lh - mh) * 0.5;
    let ox = ui.modal_offset.0.clamp(160.0 - mw - base_x, lw - 160.0 - base_x);
    let oy = ui.modal_offset.1.clamp(8.0 - base_y, lh - 64.0 - base_y);
    let modal = Rect::new(base_x + ox, base_y + oy, mw, mh);
    let union = if ui.overlay == Overlay::Appearance
        && let Some(s) = ui.color_popup
    {
        rect_union(modal, color_popover_rect(modal, s.min(COLOR_SLOT_COUNT - 1), lw, lh))
    } else {
        modal
    };
    Some(union.inflate(10.0))
}

pub fn draw(
    cv: &mut Canvas,
    p: Paint,
    ui: &mut UiState,
    lw: f32,
    lh: f32,
    inp: InputState,
) -> UiAction {
    let (mw, mh, ov_tag) = match ui.overlay {
        Overlay::Appearance => (760.0, 586.0, 1u64),
        Overlay::Options => (488.0, 390.0, 2u64),
        Overlay::None => return UiAction::None,
    };
    let base_x = (lw - mw) * 0.5;
    let base_y = (lh - mh) * 0.5;
    let clamp_offset = |ox: f32, oy: f32| -> (f32, f32) {
        let min_x = 160.0 - mw - base_x;
        let max_x = lw - 160.0 - base_x;
        let min_y = 8.0 - base_y;
        let max_y = lh - 64.0 - base_y;
        (ox.clamp(min_x, max_x), oy.clamp(min_y, max_y))
    };
    let (ox0, oy0) = clamp_offset(ui.modal_offset.0, ui.modal_offset.1);
    ui.modal_offset = (ox0, oy0);
    let mut modal = Rect::new(base_x + ox0, base_y + oy0, mw, mh);

    let active_pop = if ui.overlay == Overlay::Appearance {
        ui.color_popup.map(|s| {
            let slot = s.min(COLOR_SLOT_COUNT - 1);
            (slot, color_popover_rect(modal, slot, lw, lh))
        })
    } else {
        ui.color_popup = None;
        None
    };
    let pointer_in_pop = active_pop.is_some_and(|(_, pr)| pr.contains(inp.mx, inp.my));
    let pointer_on_chip = ui.overlay == Overlay::Appearance
        && (0..COLOR_SLOT_COUNT).any(|i| color_chip_rect(modal, i).contains(inp.mx, inp.my));

    let drag_bar = Rect::new(modal.x, modal.y, (modal.w - 54.0).max(0.0), 50.0);
    if inp.pressed {
        if let Some((_, pop_r)) = active_pop {
            ui.color_popup_backdrop_pressed = !pop_r.contains(inp.mx, inp.my) && !pointer_on_chip;
            ui.modal_backdrop_pressed = false;
        } else {
            ui.color_popup_backdrop_pressed = false;
            ui.modal_backdrop_pressed = !modal.contains(inp.mx, inp.my);
        }
        if !pointer_in_pop && drag_bar.contains(inp.mx, inp.my) {
            ui.modal_drag_anchor = Some((inp.mx, inp.my, ui.modal_offset.0, ui.modal_offset.1));
        }
    }
    if let Some((sx, sy, ax, ay)) = ui.modal_drag_anchor
        && inp.down
    {
        ui.modal_offset = clamp_offset(ax + (inp.mx - sx), ay + (inp.my - sy));
        modal = Rect::new(base_x + ui.modal_offset.0, base_y + ui.modal_offset.1, mw, mh);
    }

    let active_pop = if ui.overlay == Overlay::Appearance {
        ui.color_popup.map(|s| {
            let slot = s.min(COLOR_SLOT_COUNT - 1);
            (slot, color_popover_rect(modal, slot, lw, lh))
        })
    } else {
        None
    };
    ui.modal_rect = Some(match active_pop {
        Some((_, pr)) => rect_union(modal, pr),
        None => modal,
    });

    if let Some((_, pop_r)) = active_pop
        && inp.clicked
        && ui.color_popup_backdrop_pressed
        && ui.drag_slider.is_none()
        && ui.modal_drag_anchor.is_none()
        && !pop_r.contains(inp.mx, inp.my)
        && !pointer_on_chip
    {
        ui.commit_edit();
        ui.color_popup = None;
        ui.color_popup_backdrop_pressed = false;
    } else if active_pop.is_none()
        && inp.clicked
        && ui.modal_backdrop_pressed
        && ui.drag_slider.is_none()
        && ui.modal_drag_anchor.is_none()
        && !modal.contains(inp.mx, inp.my)
    {
        ui.commit_edit();
        ui.overlay = Overlay::None;
        ui.color_popup = None;
        ui.modal_offset = (0.0, 0.0);
        ui.modal_backdrop_pressed = false;
        return UiAction::None;
    }

    let enter_t = anim_step_from(0x000a_1000 + ov_tag, 0.0, 1.0, 26.0);
    let sheet_inset = -5.0 * (1.0 - enter_t);
    let vis_modal = Rect::new(
        modal.x - sheet_inset,
        modal.y - sheet_inset + 4.0 * (1.0 - enter_t),
        modal.w + sheet_inset * 2.0,
        modal.h + sheet_inset * 2.0,
    );

    if cv.live_desktop && !p.solid && active_pop.is_none() {
        cv.disable_surfaces();
        cv.snapshot_and_cut_modal(vis_modal, 20.0, true);
    } else {
        if !p.solid {
            cv.snapshot_backdrop_region(vis_modal);
        }
        cv.cut_ink(vis_modal, 20.0);
    }
    let sheet_bg = if p.dark {
        theme::blend(p.panel, p.bg, 0.18)
    } else {
        0xfd_fdff
    };
    cv.rounded(vis_modal, 20.0, sheet_bg, 255);
    if p.solid {
        cv.ring_alpha(vis_modal, 20.0, 1.15, p.edge, 255);
    } else {
        cv.push_glass(
            vis_modal,
            20.0,
            GlassCorner::Squircle,
            GlassKind::Modal,
            3,
            sheet_bg,
            0.54,
            0.0,
            0.0,
            0.0,
            1.15,
        );
    }

    cv.glass_z_boost = 4;
    let mut modal_inp = if ui.drag_slider.is_some() || ui.modal_drag_anchor.is_some() {
        InputState {
            clicked: false,
            ..inp
        }
    } else {
        inp
    };
    if active_pop.is_some()
        && (pointer_in_pop || matches!(ui.drag_slider, Some("hsv_sv" | "hsv_hue")))
    {
        modal_inp = inert_input(inp);
    }

    let act = match ui.overlay {
        Overlay::Appearance => draw_appearance(cv, p, ui, modal, modal_inp, lw, lh, inp),
        Overlay::Options => draw_options(cv, p, ui, modal, modal_inp),
        Overlay::None => UiAction::None,
    };
    cv.glass_z_boost = 0;
    act
}

fn draw_modal_header(
    cv: &mut Canvas,
    p: Paint,
    ui: &UiState,
    modal: Rect,
    title: &str,
    inp: InputState,
) -> bool {
    let grip = Rect::new(modal.x + (modal.w - 38.0) * 0.5, modal.y + 6.0, 38.0, 3.5);
    cv.rounded_ink(grip, 1.75, p.fg, if p.dark { 46 } else { 36 });
    cv.text(Font::Semibold, 18.0, modal.x + 22.0, modal.y + 16.0, p.fg, title);

    let close_r = Rect::new(modal.x + modal.w - 46.0, modal.y + 11.0, 30.0, 30.0);
    cv.register(close_r);
    let hov = close_r.contains(inp.mx, inp.my);
    let ht = anim_step(anim_key(0xc105, close_r), if hov { 1.0 } else { 0.0 }, 24.0);
    let pt = anim_step(anim_key(0xc106, close_r), if hov && inp.down { 1.0 } else { 0.0 }, 34.0);
    if ht > 0.01 {
        let cr = close_r.inflate(-1.0 * pt);
        if p.solid {
            cv.rounded_ink(cr, 9.0, p.fg, ((20.0 + 18.0 * pt) * ht) as u8);
        } else {
            cv.push_glass(
                cr,
                9.0,
                GlassCorner::Squircle,
                GlassKind::Button,
                1,
                p.raised,
                0.44 * ht,
                ht,
                pt,
                0.0,
                0.85,
            );
        }
    }
    let cx = close_r.x + 15.0;
    let cy = close_r.y + 15.0;
    cv.line(cx - 4.5, cy - 4.5, cx + 4.5, cy + 4.5, 1.5, p.fg);
    cv.line(cx + 4.5, cy - 4.5, cx - 4.5, cy + 4.5, 1.5, p.fg);
    cv.fill_ink(Rect::new(modal.x + 22.0, modal.y + 50.0, modal.w - 44.0, 1.0), p.line, 190);
    hov && inp.clicked && ui.drag_slider.is_none() && ui.modal_drag_anchor.is_none()
}

#[allow(clippy::too_many_arguments)]
fn draw_appearance(
    cv: &mut Canvas,
    p: Paint,
    ui: &mut UiState,
    modal: Rect,
    inp: InputState,
    lw: f32,
    lh: f32,
    raw_inp: InputState,
) -> UiAction {
    let preset_name = NAMES
        .get(usize::from(ui.settings.theme.index))
        .copied()
        .unwrap_or("Dark");
    if draw_modal_header(cv, p, ui, modal, &format!("Appearance  ·  {preset_name}"), inp) {
        ui.commit_edit();
        ui.color_popup = None;
        ui.overlay = Overlay::None;
        return UiAction::None;
    }

    let (pad, col_w, lx, rx, top_y) = appearance_metrics(modal);
    cv.fill_ink(Rect::new(lx + col_w + 14.0, top_y, 1.0, modal.h - 132.0), p.line, 140);

    // ── Left Column: Presets + 8 Element Colors + UI Scale ──
    cv.text(Font::Semibold, 11.0, lx, top_y, p.muted, "THEME PRESET");
    let pw = (col_w - 16.0) / 3.0;
    let preset_rect = |i: u8| -> Rect {
        Rect::new(
            lx + (i % 3) as f32 * (pw + 8.0),
            top_y + 20.0 + (i / 3) as f32 * 40.0,
            pw,
            33.0,
        )
    };
    for i in 0..6u8 {
        let r = preset_rect(i);
        cv.register(r);
        if r.contains(inp.mx, inp.my) && inp.clicked {
            ui.commit_edit();
            ui.settings.theme.apply_preset(i);
            if let Some(open_slot) = ui.color_popup {
                let c = ui.settings.theme.color_slot(open_slot);
                let (h, s, v) = theme::rgb_to_hsv(c);
                ui.picker_hsv = Some((open_slot, h, s, v));
            }
        }
    }
    let active_preset = (ui.settings.theme.custom_ext_mask == 0 && ui.settings.theme.index < 6)
        .then_some(ui.settings.theme.index);

    for i in 0..6u8 {
        let r = preset_rect(i);
        let active = active_preset == Some(i);
        let hov = r.contains(inp.mx, inp.my);
        let ht = anim_step(0xaa10 + u64::from(i), if hov { 1.0 } else { 0.0 }, 22.0);
        let pt = anim_step(0xaa20 + u64::from(i), if hov && inp.down { 1.0 } else { 0.0 }, 34.0);
        let dr = r.inflate(-1.0 * pt + 0.25 * ht * (1.0 - pt));
        let fill = theme::blend(p.raised, p.fg, 0.09 * ht);
        cv.rounded(dr, 9.0, fill, 255);
        if p.solid {
            if !active {
                cv.ring_alpha(dr, 9.0, 1.0, p.line, (165.0 + 70.0 * ht) as u8);
            }
        } else {
            cv.push_glass(
                dr,
                9.0,
                GlassCorner::Squircle,
                GlassKind::Button,
                1,
                fill,
                0.42,
                if active { 0.0 } else { ht },
                pt,
                0.0,
                0.80,
            );
        }
    }

    let prev_pr_vis = anim_peek(0xaa50_0003).unwrap_or(if active_preset.is_some() { 1.0 } else { 0.0 });
    let pr_vis = anim_step(0xaa50_0003, if active_preset.is_some() { 1.0 } else { 0.0 }, 24.0);
    let pr_snap = active_preset.is_some() && prev_pr_vis <= 0.02;
    let tgt_pcol = active_preset.map(|i| (i % 3) as f32).or_else(|| spring_peek(0xaa50_0001)).unwrap_or(0.0);
    let tgt_prow = active_preset.map(|i| (i / 3) as f32).or_else(|| spring_peek(0xaa50_0002)).unwrap_or(0.0);
    let (pcol_f, pvx) = spring_step_snap(0xaa50_0001, tgt_pcol, 330.0, 24.5, pr_snap);
    let (prow_f, pvy) = spring_step_snap(0xaa50_0002, tgt_prow, 330.0, 24.5, pr_snap);
    if pr_vis > 0.01 {
        let pmotion = ((pvx * pvx + pvy * pvy).sqrt() / 10.0).clamp(0.0, 1.0);
        let blob = Rect::new(lx + pcol_f * (pw + 8.0), top_y + 20.0 + prow_f * 40.0, pw, 33.0);
        let bfill = theme::blend(p.raised, p.accent, 0.24);
        if p.solid {
            cv.rounded(blob, 9.0, bfill, (255.0 * pr_vis) as u8);
            cv.ring_alpha(blob, 9.0, 1.6, p.accent, (255.0 * pr_vis) as u8);
        } else {
            cv.push_glass(
                blob,
                9.0,
                GlassCorner::Squircle,
                GlassKind::ActiveBlob,
                2,
                bfill,
                (0.60 - 0.18 * pmotion) * pr_vis,
                (0.35 + 0.50 * pmotion) * pr_vis,
                0.0,
                pr_vis,
                0.88 + 0.45 * pmotion,
            );
        }
    }

    for i in 0..6u8 {
        let r = preset_rect(i);
        let pr = PRESETS[usize::from(i)];
        for (si, &sw_col) in pr.iter().enumerate() {
            cv.fill_ink(Rect::new(r.x + 8.0 + si as f32 * 5.0, r.y + 10.0, 5.0, 13.0), sw_col, 255);
        }
        cv.ring_alpha(Rect::new(r.x + 7.5, r.y + 9.5, 21.0, 14.0), 2.5, 0.8, p.edge, 210);
        cv.text_clip(
            if active_preset == Some(i) { Font::Semibold } else { Font::Regular },
            12.0,
            Rect::new(r.x + 33.0, r.y, r.w - 37.0, r.h),
            p.fg,
            NAMES[usize::from(i)],
            false,
        );
    }

    cv.fill_ink(Rect::new(lx, top_y + 106.0, col_w, 1.0), p.line, 150);
    cv.text(Font::Semibold, 11.0, lx, top_y + 118.0, p.muted, "ELEMENT COLORS");

    let pop_blocks_ptr = ui.color_popup.is_some_and(|open| {
        color_popover_rect(modal, open.min(COLOR_SLOT_COUNT - 1), lw, lh)
            .contains(raw_inp.mx, raw_inp.my)
    });
    for i in 0..COLOR_SLOT_COUNT {
        let r = color_chip_rect(modal, i);
        cv.register(r);
        let hov = r.contains(raw_inp.mx, raw_inp.my) && !pop_blocks_ptr;
        if hov && raw_inp.clicked && ui.drag_slider.is_none() && ui.modal_drag_anchor.is_none() {
            ui.commit_edit();
            if ui.color_popup == Some(i) {
                ui.color_popup = None;
            } else {
                ui.color_slot = i;
                ui.color_popup = Some(i);
                let col = ui.settings.theme.color_slot(i);
                let (h, s, v) = theme::rgb_to_hsv(col);
                ui.picker_hsv = Some((i, h, s, v));
            }
        }
        let open = ui.color_popup == Some(i);
        let fill = if open {
            theme::blend(p.raised, p.accent, 0.24)
        } else {
            theme::blend(p.raised, p.fg, if hov { 0.09 } else { 0.0 })
        };
        cv.rounded(r, 9.0, fill, 255);
        if p.solid {
            cv.ring_alpha(r, 9.0, if open { 1.5 } else { 1.0 }, if open { p.accent } else { p.line }, 230);
        } else {
            cv.push_glass(
                r,
                9.0,
                GlassCorner::Squircle,
                if open { GlassKind::ActiveBlob } else { GlassKind::Button },
                if open { 2 } else { 1 },
                fill,
                if open { 0.58 } else { 0.42 },
                if hov { 0.7 } else { 0.0 },
                0.0,
                if open { 1.0 } else { 0.0 },
                0.82,
            );
        }
        let col = ui.settings.theme.color_slot(i);
        cv.dot(r.x + 15.0, r.y + r.h * 0.5, 6.0, col);
        cv.ring_alpha(Rect::new(r.x + 9.0, r.y + r.h * 0.5 - 6.0, 12.0, 12.0), 6.0, 0.9, p.edge, 210);
        cv.text_clip(
            if open || hov { Font::Semibold } else { Font::Regular },
            12.0,
            Rect::new(r.x + 28.0, r.y, r.w - 86.0, r.h),
            p.fg,
            GROUP_LABELS[i],
            false,
        );
        cv.text_right(
            Font::Mono,
            10.0,
            r.x + r.w - 9.0,
            r.y + 11.0,
            if open { theme::legible(p.accent, &[fill]) } else { p.muted },
            &format!("#{col:06X}"),
        );
    }

    // UI Scale
    let scale_y = top_y + 324.0;
    cv.fill_ink(Rect::new(lx, top_y + 312.0, col_w, 1.0), p.line, 150);
    cv.text(Font::Semibold, 11.0, lx, scale_y, p.muted, "UI SCALE (CTRL + WHEEL)");
    let labels = scale_stop_labels();
    let label_refs: Vec<&str> = labels.iter().map(String::as_str).collect();
    let cur_sc = UI_SCALE_STOPS
        .iter()
        .position(|&s| s == ui.settings.ui_scale)
        .unwrap_or(3);
    if let Some(idx) = draw_segment(cv, p, Rect::new(lx, scale_y + 20.0, col_w, 32.0), &label_refs, cur_sc, inp) {
        ui.settings.ui_scale = UI_SCALE_STOPS[idx];
    }

    // ── Right Column: Decorative Accent Hue Shift + Apple Liquid Glass Optics ──
    let mut ry = top_y;
    let hue_val = ui.settings.theme.hue_shift;
    cv.text(
        Font::Semibold,
        12.5,
        rx,
        ry,
        p.fg,
        &format!("Accent hue  {hue_val:+}°"),
    );
    cv.dot(rx + 124.0, ry + 7.5, 5.5, p.accent);
    if hue_val != 0
        && draw_btn(
            cv,
            p,
            Rect::new(rx + col_w - 84.0, ry - 4.0, 84.0, 24.0),
            "Reset hue",
            false,
            false,
            inp,
        )
    {
        ui.settings.theme.hue_shift = 0;
    }
    let hue_bar_r = Rect::new(rx, ry + 22.0, col_w, 14.0);
    cv.register(hue_bar_r);
    cv.hue_bar(hue_bar_r, 7.0, 180.0);
    cv.ring_alpha(hue_bar_r, 7.0, 0.9, p.edge, 180);
    let hue_t = ((f32::from(ui.settings.theme.hue_shift) + 180.0) / 360.0).clamp(0.0, 1.0);
    let hkx = hue_bar_r.x + hue_bar_r.w * hue_t;
    let hky = hue_bar_r.y + hue_bar_r.h * 0.5;
    cv.dot(hkx, hky, 7.2, 0xff_ffff);
    cv.ring(Rect::new(hkx - 7.2, hky - 7.2, 14.4, 14.4), 7.2, 1.6, p.accent);
    if inp.pressed && hue_bar_r.contains(inp.mx, inp.my) {
        ui.drag_slider = Some("accent_hue");
    }
    if inp.down && ui.drag_slider == Some("accent_hue") {
        let frac = ((inp.mx - hue_bar_r.x) / hue_bar_r.w.max(1.0)).clamp(0.0, 1.0);
        ui.settings.theme.hue_shift = ((frac * 360.0 - 180.0).round() as i16).clamp(-180, 180);
    }
    ry += 48.0;

    cv.fill_ink(Rect::new(rx, ry - 4.0, col_w, 1.0), p.line, 140);
    cv.text(Font::Semibold, 11.0, rx, ry + 4.0, p.muted, "APPLE LIQUID GLASS OPTICS");
    ry += 22.0;

    let g_names: [&str; 4] = [
        GLASS_PRESETS[0].name,
        GLASS_PRESETS[1].name,
        GLASS_PRESETS[2].name,
        GLASS_PRESETS[3].name,
    ];
    let active_gp = ui.settings.theme.active_glass_preset().unwrap_or(usize::MAX);
    if let Some(idx) = draw_segment(cv, p, Rect::new(rx, ry, col_w, 30.0), &g_names, active_gp, inp) {
        ui.settings.theme.apply_glass_preset(idx);
    }
    ry += 38.0;

    let optics_paused = p.solid || ui.settings.theme.background_opacity >= 100;
    {
        let mut v = f32::from(ui.settings.theme.background_opacity);
        let txt = format!("{}%", ui.settings.theme.background_opacity);
        if !p.solid
            && draw_slider(ui, cv, p, "bg_opacity", Rect::new(rx, ry, col_w, 34.0), "Background opacity", &txt, &mut v, 0.0, 100.0, inp)
        {
            ui.settings.theme.background_opacity = v.round().clamp(0.0, 100.0) as u8;
        } else if p.solid {
            cv.text(Font::Semibold, 12.0, rx, ry + 8.0, p.muted, &format!("Background opacity · saved {txt}"));
        }
    }
    ry += 42.0;

    let opt_sliders: [(&'static str, &str, u8); 4] = [
        ("bg_blur", "Background blur", ui.settings.theme.background_blur),
        ("glass_refraction", "Refraction", ui.settings.theme.glass_refraction),
        ("glass_dispersion", "Dispersion (RGB prism)", ui.settings.theme.glass_dispersion),
        ("glass_depth", "Glass depth & rim", ui.settings.theme.glass_depth),
    ];
    for (idx, (id, lbl, cur)) in opt_sliders.into_iter().enumerate() {
        if optics_paused {
            cv.text(Font::Semibold, 12.0, rx, ry + 7.0, p.muted, lbl);
            cv.text_right(Font::Mono, 11.5, rx + col_w, ry + 7.0, p.muted, &format!("Paused ({cur}%)"));
        } else {
            let mut f = f32::from(cur);
            let txt = format!("{cur}%");
            if draw_slider(ui, cv, p, id, Rect::new(rx, ry, col_w, 34.0), lbl, &txt, &mut f, 0.0, 100.0, inp) {
                let nv = f.round().clamp(0.0, 100.0) as u8;
                match idx {
                    0 => ui.settings.theme.background_blur = nv,
                    1 => ui.settings.theme.glass_refraction = nv,
                    2 => ui.settings.theme.glass_dispersion = nv,
                    _ => ui.settings.theme.glass_depth = nv,
                }
            }
        }
        ry += 42.0;
    }

    ry += 6.0;
    cv.fill_ink(Rect::new(rx, ry, col_w, 1.0), p.line, 150);
    ry += 10.0;

    if draw_toggle(cv, p, Rect::new(rx, ry, col_w, 28.0), "Live desktop refraction (GPU)", ui.settings.theme.live_desktop_refraction, inp) {
        ui.settings.theme.live_desktop_refraction = !ui.settings.theme.live_desktop_refraction;
    }
    ry += 30.0;
    if draw_toggle(cv, p, Rect::new(rx, ry, col_w, 28.0), "Reduce transparency", ui.settings.theme.reduce_transparency, inp) {
        ui.settings.theme.reduce_transparency = !ui.settings.theme.reduce_transparency;
    }
    ry += 30.0;
    if draw_toggle(cv, p, Rect::new(rx, ry, col_w, 28.0), "Reduce motion", ui.settings.theme.reduce_motion, inp) {
        ui.settings.theme.reduce_motion = !ui.settings.theme.reduce_motion;
    }

    // Footer: Reset appearance + Done
    let foot_y = modal.y + modal.h - 50.0;
    cv.fill_ink(Rect::new(modal.x + pad, foot_y - 12.0, modal.w - pad * 2.0, 1.0), p.line, 180);
    if draw_btn(cv, p, Rect::new(modal.x + pad, foot_y, 140.0, 34.0), "Reset appearance", false, false, inp) {
        ui.commit_edit();
        ui.settings.theme = Theme::default();
        ui.settings.ui_scale = 100;
        ui.color_popup = None;
    }
    if draw_btn(cv, p, Rect::new(modal.x + modal.w - pad - 104.0, foot_y, 104.0, 34.0), "Done", true, false, inp) {
        ui.commit_edit();
        ui.color_popup = None;
        ui.overlay = Overlay::None;
    }

    if let Some(slot_raw) = ui.color_popup {
        let slot = slot_raw.min(COLOR_SLOT_COUNT - 1);
        let pop = color_popover_rect(modal, slot, lw, lh);
        let pop_inp = if ui.drag_slider.is_some() || ui.modal_drag_anchor.is_some() {
            InputState { clicked: false, ..raw_inp }
        } else {
            raw_inp
        };
        draw_color_popover(cv, p, ui, slot, pop, pop_inp);
    }

    UiAction::None
}

fn draw_color_popover(
    cv: &mut Canvas,
    p: Paint,
    ui: &mut UiState,
    slot: usize,
    pop: Rect,
    inp: InputState,
) {
    if !p.solid {
        cv.snapshot_backdrop_region(pop);
    }
    cv.cut_ink(pop, 16.0);
    let pop_bg = if p.dark { theme::blend(p.panel, p.bg, 0.10) } else { 0xff_ffff };
    cv.rounded(pop, 16.0, pop_bg, 255);
    if p.solid {
        cv.ring_alpha(pop, 16.0, 1.25, p.accent, 230);
    } else {
        cv.push_glass(pop, 16.0, GlassCorner::Squircle, GlassKind::Modal, 2, pop_bg, 0.76, 0.0, 0.0, 0.65, 1.15);
    }

    let prev_z = cv.glass_z_boost;
    cv.glass_z_boost = 6;
    let pad = 16.0;
    let ix = pop.x + pad;
    let iw = pop.w - pad * 2.0;
    let cur_rgb = ui.settings.theme.color_slot(slot);

    cv.dot(ix + 7.0, pop.y + 22.0, 6.0, cur_rgb);
    cv.text(Font::Semibold, 14.0, ix + 20.0, pop.y + 13.5, p.fg, GROUP_LABELS[slot]);
    if draw_btn(cv, p, Rect::new(pop.x + pop.w - 42.0, pop.y + 10.0, 26.0, 24.0), "×", false, false, inp) {
        ui.commit_edit();
        ui.color_popup = None;
        cv.glass_z_boost = prev_z;
        return;
    }

    let (mut h, mut s, mut v) = match ui.picker_hsv {
        Some((sl, hh, ss, vv)) if sl == slot => (hh, ss, vv),
        _ => {
            let (hh, ss, vv) = theme::rgb_to_hsv(cur_rgb);
            ui.picker_hsv = Some((slot, hh, ss, vv));
            (hh, ss, vv)
        }
    };

    let sv_r = Rect::new(ix, pop.y + 44.0, iw, 114.0);
    cv.register(sv_r);
    cv.hsv_square(sv_r, h, 8.0);
    cv.ring_alpha(sv_r, 8.0, 1.0, p.edge, 190);
    if inp.pressed && sv_r.contains(inp.mx, inp.my) {
        ui.drag_slider = Some("hsv_sv");
    }
    if inp.down && ui.drag_slider == Some("hsv_sv") {
        s = ((inp.mx - sv_r.x) / sv_r.w).clamp(0.0, 1.0);
        v = (1.0 - (inp.my - sv_r.y) / sv_r.h).clamp(0.0, 1.0);
        ui.picker_hsv = Some((slot, h, s, v));
        ui.settings.theme.set_color_slot(slot, theme::hsv_to_rgb(h, s, v));
    }
    let sx = sv_r.x + s * sv_r.w;
    let sy = sv_r.y + (1.0 - v) * sv_r.h;
    cv.dot(sx, sy, 6.0, theme::hsv_to_rgb(h, s, v));
    cv.ring(Rect::new(sx - 6.0, sy - 6.0, 12.0, 12.0), 6.0, 1.8, 0xff_ffff);

    let hb_r = Rect::new(ix, pop.y + 168.0, iw, 14.0);
    cv.register(hb_r);
    cv.hue_bar(hb_r, 7.0, 0.0);
    if inp.pressed && hb_r.contains(inp.mx, inp.my) {
        ui.drag_slider = Some("hsv_hue");
    }
    if inp.down && ui.drag_slider == Some("hsv_hue") {
        h = (((inp.mx - hb_r.x) / hb_r.w).clamp(0.0, 1.0) * 359.5).clamp(0.0, 359.5);
        ui.picker_hsv = Some((slot, h, s, v));
        ui.settings.theme.set_color_slot(slot, theme::hsv_to_rgb(h, s, v));
    }
    let hx = hb_r.x + (h / 360.0) * hb_r.w;
    cv.dot(hx, hb_r.y + 7.0, 7.0, 0xff_ffff);

    // 12 quick-pick swatches
    let swatches = if matches!(slot, 0 | 1 | 4 | 5) {
        SURFACE_SWATCHES
    } else {
        INK_SWATCHES
    };
    let step = (iw - 12.0 * 18.0) / 11.0;
    for (i, &col) in swatches.iter().enumerate() {
        let cx = ix + i as f32 * (18.0 + step) + 9.0;
        let cy = pop.y + 204.0;
        let sr = Rect::new(cx - 9.0, cy - 9.0, 18.0, 18.0);
        cv.register(sr);
        cv.dot(cx, cy, 8.0, col);
        cv.ring_alpha(Rect::new(cx - 8.0, cy - 8.0, 16.0, 16.0), 8.0, 0.9, p.edge, 210);
        if sr.contains(inp.mx, inp.my) && inp.clicked {
            ui.settings.theme.set_color_slot(slot, col);
            let (hh, ss, vv) = theme::rgb_to_hsv(col);
            ui.picker_hsv = Some((slot, hh, ss, vv));
        }
    }

    // Hex input + WCAG contrast badge
    let final_rgb = ui.settings.theme.color_slot(slot);
    let hex_str = format!("#{final_rgb:06X}");
    draw_hex_input(ui, cv, p, Rect::new(ix, pop.y + 234.0, 118.0, 32.0), &hex_str, inp);
    let contrast = theme::ratio(final_rgb, p.panel);
    let badge_r = Rect::new(ix + 128.0, pop.y + 234.0, iw - 128.0, 32.0);
    cv.rounded_ink(badge_r, 8.0, final_rgb, 240);
    cv.text_clip(
        Font::Semibold,
        12.0,
        badge_r,
        theme::ink(final_rgb),
        &format!("Contrast  {contrast:.1}:1"),
        true,
    );

    cv.glass_z_boost = prev_z;
}

fn draw_options(
    cv: &mut Canvas,
    p: Paint,
    ui: &mut UiState,
    modal: Rect,
    inp: InputState,
) -> UiAction {
    let mut act = UiAction::None;
    if draw_modal_header(cv, p, ui, modal, "Options & Startup", inp) {
        ui.overlay = Overlay::None;
        return UiAction::None;
    }

    let pad = 22.0;
    let x = modal.x + pad;
    let w = modal.w - pad * 2.0;
    let mut y = modal.y + 68.0;

    cv.text(Font::Semibold, 11.0, x, y, p.muted, "AUTO-START");
    y += 22.0;

    let win_on = matches!(ui.win_startup, Startup::Enabled(true));
    let win_lbl = match ui.win_startup {
        Startup::Checking => "Start with Windows (checking…)",
        Startup::Unavailable => "Start with Windows (unavailable)",
        Startup::Enabled(_) => "Start with Windows (tray)",
    };
    if draw_toggle(cv, p, Rect::new(x, y, w, 32.0), win_lbl, win_on, inp) {
        act = UiAction::ToggleWindowsStartup;
    }
    y += 38.0;

    let svr_on = matches!(ui.steamvr_startup, Startup::Enabled(true));
    let svr_lbl = match ui.steamvr_startup {
        Startup::Checking => "Start with SteamVR (checking…)",
        Startup::Unavailable => "Start with SteamVR (SteamVR not found)",
        Startup::Enabled(_) => "Start with SteamVR (.vrmanifest)",
    };
    if draw_toggle(cv, p, Rect::new(x, y, w, 32.0), svr_lbl, svr_on, inp) {
        act = UiAction::ToggleSteamVrStartup;
    }
    y += 46.0;

    cv.fill_ink(Rect::new(x, y, w, 1.0), p.line, 150);
    y += 14.0;
    cv.text(Font::Semibold, 11.0, x, y, p.muted, "LIFECYCLE");
    y += 22.0;

    if draw_toggle(
        cv,
        p,
        Rect::new(x, y, w, 32.0),
        "Start minimized to system tray",
        ui.settings.start_minimized,
        inp,
    ) {
        ui.settings.start_minimized = !ui.settings.start_minimized;
    }
    y += 38.0;

    if draw_toggle(
        cv,
        p,
        Rect::new(x, y, w, 32.0),
        "Restore headset audio when quitting app",
        ui.settings.restore_on_exit,
        inp,
    ) {
        ui.settings.restore_on_exit = !ui.settings.restore_on_exit;
    }

    // Footer: 2-click armed Quit Beyond Audio + Done
    let foot_y = modal.y + modal.h - 52.0;
    cv.fill_ink(Rect::new(x, foot_y - 14.0, w, 1.0), p.line, 180);
    let armed = ui.confirm_quit_until.is_some_and(|t| inp.now < t);
    let quit_lbl = if armed { "Confirm Quit?" } else { "Quit Beyond Audio" };
    if draw_btn(cv, p, Rect::new(x, foot_y, 154.0, 34.0), quit_lbl, false, armed, inp) {
        if armed {
            act = UiAction::Quit;
        } else {
            ui.confirm_quit_until = Some(inp.now + Duration::from_secs(4));
        }
    }
    if draw_btn(cv, p, Rect::new(modal.x + modal.w - pad - 104.0, foot_y, 104.0, 34.0), "Done", true, false, inp) {
        ui.overlay = Overlay::None;
    }

    act
}
