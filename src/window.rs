//! Liquid Glass desktop window controller (`--window-child`).
//! Connects `native::Surface` (D3D11 + DirectComposition), `canvas::Canvas`, `ui::UiState`,
//! and `ui_pipe::WindowClient`.

use crate::canvas::Canvas;
use crate::config::Settings;
use crate::native::{InputState, Key, LOGICAL_H, LOGICAL_W, Surface};
use crate::runtime::AppSnapshot;
use crate::startup;
use crate::ui::{HEADER_H, Overlay, Page, RAIL_W, Startup, UiAction, UiState};
use crate::ui_pipe::WindowClient;
use std::io::{self, Read, Write};
use std::time::{Duration, Instant};

pub fn run(
    settings: Settings,
    bridge: &mut WindowClient<impl Read, impl Write>,
) -> io::Result<()> {
    let offset_secs = startup::local_utc_offset_secs();
    let mut surface = Surface::new(settings.ui_scale).map_err(io::Error::other)?;
    surface.apply_frame_chrome(&settings.theme);

    let mut canvas = Canvas::new().map_err(io::Error::other)?;
    let mut ui = UiState::new(settings, offset_secs);
    ui.win_startup = match startup::status() {
        Ok(b) => Startup::Enabled(b),
        Err(_) => Startup::Unavailable,
    };
    ui.steamvr_startup = match startup::steamvr_status() {
        Ok(b) => Startup::Enabled(b),
        Err(_) => Startup::Unavailable,
    };

    let (mut last_gen, mut snapshot) = match bridge.snapshot_if_changed(0)? {
        Some((g, snap, cfg_opt, _)) => {
            if let Some(c) = cfg_opt {
                ui.settings = c;
            }
            (g, snap)
        }
        None => (0, AppSnapshot::default()),
    };

    let mut applied_settings = ui.settings.clone();
    let mut settings_save_due: Option<Instant> = None;
    let mut next_poll = Instant::now() + Duration::from_millis(200);
    let mut last_mouse = (-999.0f32, -999.0f32);
    let mut was_inside_window = false;
    let mut last_hover_sig = 0u64;
    let mut was_focused = surface.focused();

    loop {
        let now = Instant::now();
        let Some(frame) = surface.poll(ui.is_editing_text()) else {
            break;
        };
        let mut inp = frame.input;
        ui.ime_preedit = frame.ime_preedit;
        if frame.blurred {
            ui.on_window_blur();
            surface.dirty = true;
        }
        if frame.dpi_changed {
            surface.dirty = true;
        }

        let (wpx, hpx) = surface.size();
        let scale = (wpx as f32 / LOGICAL_W).clamp(0.5, 4.0);

        let focused = surface.focused();
        if focused != was_focused {
            was_focused = focused;
            surface.dirty = true;
        }
        if surface.minimized() {
            surface.poll_desktop_dirty(false);
            surface.wait(Duration::from_millis(80));
            continue;
        }

        if inp.ctrl
            && inp.wheel.abs() > 0.01
            && !ui.is_editing_text()
            && ui.step_scale(if inp.wheel > 0.0 { 1 } else { -1 }, now)
        {
            surface.dirty = true;
            inp.wheel = 0.0;
        }

        let clip = if frame.keys.contains(&Key::Paste) {
            arboard::Clipboard::new()
                .ok()
                .and_then(|mut c| c.get_text().ok())
        } else {
            None
        };
        let mut action = UiAction::None;
        for key in frame.keys {
            let a = ui.on_key(key, clip.as_deref(), now);
            if a != UiAction::None {
                action = a;
            }
            surface.dirty = true;
        }
        for ch in frame.chars {
            ui.on_char(ch, now);
            surface.dirty = true;
        }

        if ui.tick(now) {
            surface.dirty = true;
        }

        let inside_window =
            inp.mx >= 0.0 && inp.mx <= LOGICAL_W && inp.my >= 0.0 && inp.my <= LOGICAL_H;
        let mouse_moved =
            (inp.mx - last_mouse.0).abs() > 0.4 || (inp.my - last_mouse.1).abs() > 0.4;
        let mut pointer_only = false;
        if focused && mouse_moved && (inside_window || was_inside_window || inp.down) {
            last_mouse = (inp.mx, inp.my);
            if inp.down || inside_window != was_inside_window {
                surface.dirty = true;
            } else {
                let sig = canvas.hover_signature(inp.mx, inp.my, RAIL_W, HEADER_H);
                if sig != last_hover_sig {
                    surface.dirty = true;
                } else if !surface.dirty && !ui.wants_animation() {
                    pointer_only = true;
                }
            }
        }
        if inp.pressed || inp.clicked || inp.right_clicked || inp.wheel.abs() > 0.01 {
            surface.dirty = true;
        }

        // Poll daemon for live sensor / audio updates (~5 Hz)
        if now >= next_poll {
            next_poll = now + Duration::from_millis(200);
            if let Some((g, snap, cfg_opt, startup_changed)) =
                bridge.snapshot_if_changed(last_gen)?
            {
                last_gen = g;
                snapshot = snap;
                if let Some(c) = cfg_opt
                    && settings_save_due.is_none()
                    && !ui.is_dragging()
                    && !ui.is_editing_text()
                    && (c.override_mode != ui.settings.override_mode
                        || c.threshold_mode != ui.settings.threshold_mode
                        || c.custom_threshold != ui.settings.custom_threshold)
                {
                    ui.settings.override_mode = c.override_mode;
                    ui.settings.threshold_mode = c.threshold_mode;
                    ui.settings.custom_threshold = c.custom_threshold;
                    applied_settings = ui.settings.clone();
                }
                if startup_changed {
                    ui.win_startup = match startup::status() {
                        Ok(b) => Startup::Enabled(b),
                        Err(_) => Startup::Unavailable,
                    };
                }
                surface.dirty = true;
            }
        }

        if ui.wants_animation() {
            surface.dirty = true;
        }

        let want_live = ui.settings.theme.live_desktop_refraction
            && !ui.settings.theme.reduce_transparency
            && !surface.constraints.solid
            && !surface.constraints.high_contrast
            && ui.settings.theme.background_opacity < 100;
        let mut backdrop_dirty = false;
        if !surface.dirty && surface.poll_desktop_dirty(want_live) {
            backdrop_dirty = true;
        }

        if surface.dirty {
            surface.dirty = false;
            canvas.accessibility = surface.constraints;
            canvas.window_active = focused;
            canvas.live_desktop = surface.live_desktop_ready(want_live);
            canvas.set_viewport(wpx as u32, hpx as u32, scale);

            let draw_act = ui.draw(&mut canvas, &snapshot, inp, surface.layered);
            if draw_act != UiAction::None && action == UiAction::None {
                action = draw_act;
            }
            was_inside_window = inside_window;
            last_hover_sig = canvas.hover_signature(inp.mx, inp.my, RAIL_W, HEADER_H);

            surface.set_drag_region(
                scale,
                ui.settings.ui_scale,
                HEADER_H,
                &ui.header_controls,
                ui.modal_rect,
            );
            surface.set_cursor(ui.last_hover_ibeam, ui.last_hover_hand);
            let _ = surface.present(&canvas, ui.settings.theme.resolved_colors()[0], want_live);
        } else if backdrop_dirty {
            let _ = surface.present_backdrop_only();
        } else if pointer_only {
            let _ = surface.present_pointer_only(inp.mx, inp.my);
        }

        // Apply live settings edits (debounced writes to daemon + immediate window chrome sync)
        if ui.settings != applied_settings {
            if ui.settings.theme != applied_settings.theme {
                surface.apply_frame_chrome(&ui.settings.theme);
            }
            if ui.settings.ui_scale != applied_settings.ui_scale {
                surface.resize_for_scale(ui.settings.ui_scale);
            }
            if ui.settings.override_mode != applied_settings.override_mode {
                let _ = bridge.set_override(ui.settings.override_mode);
            }
            applied_settings = ui.settings.clone();
            settings_save_due = Some(now + Duration::from_millis(120));
            surface.dirty = true;
        }
        if let Some(due) = settings_save_due
            && now >= due
            && !ui.is_dragging()
        {
            settings_save_due = None;
            let _ = bridge.save_settings(&ui.settings);
        }

        match action {
            UiAction::None => {}
            UiAction::Hide => break,
            UiAction::Minimize => surface.minimize(),
            UiAction::DragWindow => surface.begin_drag(),
            UiAction::Quit => {
                if settings_save_due.is_some() {
                    let _ = bridge.save_settings(&ui.settings);
                }
                let _ = bridge.quit_app();
                break;
            }
            UiAction::ToggleWindowsStartup => {
                let cur = matches!(ui.win_startup, Startup::Enabled(true));
                let res = if cur {
                    startup::unregister()
                } else {
                    startup::register()
                };
                match res {
                    Ok(()) => {
                        ui.win_startup = Startup::Enabled(!cur);
                        ui.set_notice(
                            if !cur {
                                "Enabled Start with Windows"
                            } else {
                                "Disabled Start with Windows"
                            },
                            now,
                        );
                    }
                    Err(e) => ui.set_notice(format!("Startup failed: {e}"), now),
                }
                surface.dirty = true;
            }
            UiAction::ToggleSteamVrStartup => {
                let cur = matches!(ui.steamvr_startup, Startup::Enabled(true));
                match startup::set_steamvr_autolaunch(!cur) {
                    Ok(()) => {
                        ui.steamvr_startup = Startup::Enabled(!cur);
                        ui.set_notice(
                            if !cur {
                                "Registered SteamVR auto-launch"
                            } else {
                                "Removed SteamVR auto-launch"
                            },
                            now,
                        );
                    }
                    Err(e) => ui.set_notice(format!("SteamVR startup failed: {e}"), now),
                }
                surface.dirty = true;
            }
            UiAction::CalibrateOffHead => {
                let _ = bridge.calibrate_off_head();
                ui.set_notice("Calibrated off-head proximity baseline", now);
                next_poll = now;
                surface.dirty = true;
            }
            UiAction::ResetFactoryThreshold => {
                let _ = bridge.reset_factory_threshold();
                ui.set_notice("Reset threshold to factory calibration", now);
                next_poll = now;
                surface.dirty = true;
            }
            UiAction::RestoreAudioNow => {
                let _ = bridge.restore_audio_now();
                ui.set_notice("Restored headset audio endpoints", now);
                next_poll = now;
                surface.dirty = true;
            }
            UiAction::RefreshAudio => {
                let _ = bridge.refresh_now();
                ui.set_notice("Refreshed Windows audio endpoints", now);
                next_poll = now;
                surface.dirty = true;
            }
            UiAction::ClearLogs => {
                let _ = bridge.clear_logs();
                next_poll = now;
                surface.dirty = true;
            }
            UiAction::CopyDiagnostics => {
                let txt = snapshot.diagnostics_text(ui.offset_secs);
                if arboard::Clipboard::new()
                    .and_then(|mut c| c.set_text(txt))
                    .is_ok()
                {
                    ui.set_notice("Copied diagnostics to clipboard", now);
                }
                surface.dirty = true;
            }
            UiAction::CopyScreenshot => {
                match surface.copy_screenshot_to_clipboard() {
                    Ok(()) => ui.set_notice("Copied window screenshot to clipboard", now),
                    Err(e) => ui.set_notice(format!("Screenshot failed: {e}"), now),
                }
                surface.dirty = true;
            }
            UiAction::OpenSettingsFolder => {
                if let Ok(dir) = crate::config::data_dir() {
                    let _ = std::fs::create_dir_all(&dir);
                    let _ = std::process::Command::new("explorer.exe").arg(&dir).spawn();
                    ui.set_notice("Opened settings folder", now);
                }
                surface.dirty = true;
            }
            UiAction::CopyExePath => {
                let exe = startup::current_exe_display();
                if arboard::Clipboard::new()
                    .and_then(|mut c| c.set_text(exe))
                    .is_ok()
                {
                    ui.set_notice("Copied executable path to clipboard", now);
                }
                surface.dirty = true;
            }
        }

        let wait = if ui.wants_animation() || surface.is_dragging() {
            Duration::from_millis(8)
        } else if settings_save_due.is_some() {
            Duration::from_millis(30)
        } else {
            Duration::from_millis(120)
        };
        surface.wait(wait);
    }

    if settings_save_due.is_some() {
        let _ = bridge.save_settings(&ui.settings);
    }
    Ok(())
}

/// GPU-accelerated preview renderer for automated multi-theme / modal visual verification.
pub fn render_previews(dir: &std::path::Path) -> Result<(), String> {
    use liquid_glass_win::{AuditRunner, render_popup_preview_png};

    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let mut cfg = Settings::default();
    let mut sensor = crate::sensor::SensorEngine::new(&cfg);
    std::thread::sleep(Duration::from_millis(1200));
    let mut audio = crate::audio::AudioController::new();
    let sn = sensor.poll(&cfg, Instant::now());
    let au = audio.enumerate(&cfg.output, &cfg.input);
    let mut snap = AppSnapshot {
        sensor: sn,
        audio: au,
        desired_active: Some(true),
        pending: None,
        override_mode: crate::config::OverrideMode::Auto,
        logs: vec![
            crate::runtime::LogEntry {
                ts: startup::now_unix_secs().saturating_sub(42),
                level: 1,
                message: "Loaded Beyond factory calibration".into(),
            },
            crate::runtime::LogEntry {
                ts: startup::now_unix_secs().saturating_sub(5),
                level: 1,
                message: "Headset worn (Direct HID) -> Unmuted Speakers (Beyond Audio Strap)".into(),
            },
        ],
        updated_ts: startup::now_unix_secs(),
    };
    if snap.sensor.history.len() < 8 {
        snap.sensor.history = vec![
            1450, 1460, 1445, 1470, 1490, 4200, 7800, 8150, 8190, 8130, 8240, 8180,
        ];
        if snap.sensor.avg_prox == 0 {
            snap.sensor.raw_prox = 8180;
            snap.sensor.avg_prox = 8190;
        }
    }

    let mut runner = AuditRunner::new("Nyades.BeyondAudio.Preview", LOGICAL_W, LOGICAL_H)
        .map_err(|e| e.to_string())?;
    let (wpx, hpx) = runner.size();
    let scale = runner.scale();
    let mut cv = Canvas::new().map_err(|e| e.to_string())?;
    let now = Instant::now();
    let inp = InputState {
        mx: -999.0,
        my: -999.0,
        press_x: -999.0,
        press_y: -999.0,
        pressed: false,
        down: false,
        clicked: false,
        right_clicked: false,
        wheel: 0.0,
        ctrl: false,
        shift: false,
        now,
    };

    let mut render_one =
        |settings: Settings, page: Page, overlay: Overlay, file: &str| -> Result<(), String> {
            let solid = settings.theme.reduce_transparency;
            let mut ui = UiState::new(settings, startup::local_utc_offset_secs());
            ui.page = page;
            ui.lens_y = page.nav_y();
            ui.overlay = overlay;
            ui.win_startup = Startup::Enabled(true);
            ui.steamvr_startup = Startup::Enabled(false);
            cv.window_active = true;
            cv.live_desktop = false;
            cv.set_viewport(wpx as u32, hpx as u32, scale);
            ui.draw(&mut cv, &snap, inp, !solid);
            ui.draw(&mut cv, &snap, inp, !solid);
            let bg = ui.settings.theme.resolved_colors()[0];
            let rep = runner.capture(&cv, bg).map_err(|e| e.to_string())?;
            rep.save_png(&dir.join(file), bg).map_err(|e| e.to_string())
        };

    cfg.theme = crate::theme::Theme::default();
    render_one(cfg.clone(), Page::Overview, Overlay::None, "preview-dark-overview.png")?;
    render_one(cfg.clone(), Page::Audio, Overlay::None, "preview-dark-audio.png")?;
    render_one(cfg.clone(), Page::Sensor, Overlay::None, "preview-dark-sensor.png")?;
    render_one(cfg.clone(), Page::Startup, Overlay::None, "preview-dark-startup.png")?;
    render_one(cfg.clone(), Page::Overview, Overlay::Appearance, "preview-dark-appearance.png")?;

    let mut light = cfg.clone();
    light.theme.apply_preset(1);
    render_one(light, Page::Overview, Overlay::None, "preview-light-overview.png")?;

    let mut hued = cfg.clone();
    hued.theme.hue_shift = 115;
    render_one(hued, Page::Overview, Overlay::None, "preview-hue-shift.png")?;

    let mut solid = cfg.clone();
    solid.theme.reduce_transparency = true;
    render_one(solid, Page::Overview, Overlay::None, "preview-reduce-transparency.png")?;

    let pop_spec = crate::popup::build_spec(
        cfg.theme,
        crate::config::OverrideMode::Auto,
        "Worn · 8,190",
        true,
    );
    render_popup_preview_png(
        &dir.join("preview-tray-popup.png"),
        &pop_spec,
        scale,
        Some(crate::popup::Action::Open as i32),
    )
    .map_err(|e| e.to_string())?;

    Ok(())
}
