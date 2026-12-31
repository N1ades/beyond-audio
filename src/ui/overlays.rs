//! Liquid Glass 2026 modals powered by `liquid-glass-win`:
//! - Appearance Studio (`liquid_glass_win::ui::draw_appearance_studio`)
//! - Options & Startup sheet (`begin_modal` / `end_modal`)

use super::{Overlay, Paint, Startup, UiAction, UiState, draw_btn, draw_toggle};
use crate::canvas::{Canvas, Font, Rect};
use crate::native::InputState;
use crate::theme::Theme;
use liquid_glass_win::i18n::Lang;
use liquid_glass_win::ui::{
    AppearanceConfig, begin_modal, draw_appearance_studio, end_modal,
};
use std::time::Duration;

pub fn draw(
    cv: &mut Canvas,
    p: Paint,
    ui: &mut UiState,
    lw: f32,
    lh: f32,
    inp: InputState,
) -> UiAction {
    match ui.overlay {
        Overlay::None => UiAction::None,
        Overlay::Appearance => {
            let cfg = AppearanceConfig {
                show_ui_scale: true,
                default_theme: Theme::default(),
                default_ui_scale: 100,
            };
            let outcome = draw_appearance_studio(
                &mut ui.appearance,
                &mut ui.kit,
                cv,
                p,
                &mut ui.settings.theme,
                &mut ui.settings.ui_scale,
                cfg,
                &Lang::En,
                lw,
                lh,
                ui.ime_preedit.as_deref(),
                inp,
            );
            if outcome.closed {
                ui.overlay = Overlay::None;
                ui.modal_rect = None;
            } else {
                ui.modal_rect = ui.appearance.modal.rect;
            }
            UiAction::None
        }
        Overlay::Options => {
            let Some(frame) = begin_modal(
                &mut ui.options_modal,
                &mut ui.kit,
                cv,
                p,
                2,
                "Options & Startup",
                492.0,
                396.0,
                lw,
                lh,
                false,
                inp,
            ) else {
                ui.overlay = Overlay::None;
                ui.modal_rect = None;
                return UiAction::None;
            };
            ui.modal_rect = ui.options_modal.rect;
            let act = draw_options(cv, p, ui, frame.rect, frame.input);
            end_modal(cv);
            act
        }
    }
}

fn draw_options(
    cv: &mut Canvas,
    p: Paint,
    ui: &mut UiState,
    modal: Rect,
    inp: InputState,
) -> UiAction {
    let mut act = UiAction::None;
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
    if draw_toggle(ui, cv, p, Rect::new(x, y, w, 32.0), win_lbl, win_on, inp) {
        act = UiAction::ToggleWindowsStartup;
    }
    y += 38.0;

    let svr_on = matches!(ui.steamvr_startup, Startup::Enabled(true));
    let svr_lbl = match ui.steamvr_startup {
        Startup::Checking => "Start with SteamVR (checking…)",
        Startup::Unavailable => "Start with SteamVR (SteamVR not found)",
        Startup::Enabled(_) => "Start with SteamVR (.vrmanifest)",
    };
    if draw_toggle(ui, cv, p, Rect::new(x, y, w, 32.0), svr_lbl, svr_on, inp) {
        act = UiAction::ToggleSteamVrStartup;
    }
    y += 46.0;

    cv.fill_ink(Rect::new(x, y, w, 1.0), p.line, 150);
    y += 14.0;
    cv.text(Font::Semibold, 11.0, x, y, p.muted, "LIFECYCLE");
    y += 22.0;

    if draw_toggle(
        ui,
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
        ui,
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
    let quit_lbl = if armed {
        "Confirm Quit?"
    } else {
        "Quit Beyond Audio"
    };
    if draw_btn(
        ui,
        cv,
        p,
        Rect::new(x, foot_y, 154.0, 34.0),
        quit_lbl,
        false,
        armed,
        inp,
    ) {
        if armed {
            act = UiAction::Quit;
        } else {
            ui.confirm_quit_until = Some(inp.now + Duration::from_secs(4));
        }
    }
    if draw_btn(
        ui,
        cv,
        p,
        Rect::new(modal.x + modal.w - pad - 104.0, foot_y, 104.0, 34.0),
        "Done",
        true,
        false,
        inp,
    ) {
        ui.overlay = Overlay::None;
    }

    act
}
