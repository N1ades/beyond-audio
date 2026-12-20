//! Liquid Glass desktop window controller (`--window-child`).
//! Connects `native::Surface` (D3D11 + DirectComposition), `canvas::Canvas`, `ui::UiState`,
//! and `ui_pipe::WindowClient`.

use crate::canvas::Canvas;
use crate::config::Settings;
use crate::native::{LOGICAL_H, LOGICAL_W, Surface};
use crate::runtime::AppSnapshot;
use crate::startup;
use crate::ui::{HEADER_H, Startup, UiAction, UiState};
use crate::ui_pipe::WindowClient;
use std::io::{self, Read, Write};
use std::time::{Duration, Instant};

pub fn run(
    settings: Settings,
    bridge: &mut WindowClient<impl Read, impl Write>,
) -> io::Result<()> {
    let offset_secs = startup::local_utc_offset_secs();
    let mut surface = Surface::new(settings.ui_scale).map_err(io::Error::other)?;
    surface.apply_frame_chrome(settings.theme);

    let mut canvas = Canvas::new().map_err(io::Error::other)?;
    let mut ui = UiState::new(settings.clone(), offset_secs);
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
    let mut was_focused = surface.focused();
    let mut dirty = true;

    loop {
        let now = Instant::now();
        let Some((inp, keys, chars)) = surface.poll(ui.active_edit.is_some()) else {
            break;
        };
        let (wpx, hpx) = surface.size();
        let scale = (wpx as f32 / LOGICAL_W).clamp(0.5, 4.0);

        let focused = surface.focused();
        if focused != was_focused {
            was_focused = focused;
            dirty = true;
        }
        if surface.minimized() {
            surface.wait(Duration::from_millis(80));
            continue;
        }

        if inp.ctrl && inp.wheel.abs() > 0.01 && ui.step_scale(if inp.wheel > 0.0 { 1 } else { -1 }, now) {
            dirty = true;
        }

        let clip = if keys.contains(&crate::native::Key::Paste) {
            arboard::Clipboard::new().ok().and_then(|mut c| c.get_text().ok())
        } else {
            None
        };
        let mut action = UiAction::None;
        for key in keys {
            let a = ui.on_key(key, clip.as_deref(), now);
            if a != UiAction::None {
                action = a;
            }
            dirty = true;
        }
        for ch in chars {
            ui.on_char(ch, now);
            dirty = true;
        }

        if ui.tick(now) {
            dirty = true;
        }

        if (inp.mx - last_mouse.0).abs() > 0.25
            || (inp.my - last_mouse.1).abs() > 0.25
            || inp.pressed
            || inp.clicked
            || inp.wheel.abs() > 0.01
        {
            last_mouse = (inp.mx, inp.my);
            dirty = true;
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
                    && ui.drag_slider.is_none()
                    && ui.active_edit.is_none()
                {
                    // Sync external overrides / calibration edits from tray popup or runtime
                    if c.override_mode != ui.settings.override_mode
                        || c.threshold_mode != ui.settings.threshold_mode
                        || c.custom_threshold != ui.settings.custom_threshold
                    {
                        ui.settings.override_mode = c.override_mode;
                        ui.settings.threshold_mode = c.threshold_mode;
                        ui.settings.custom_threshold = c.custom_threshold;
                        applied_settings = ui.settings.clone();
                    }
                }
                if startup_changed {
                    ui.win_startup = match startup::status() {
                        Ok(b) => Startup::Enabled(b),
                        Err(_) => Startup::Unavailable,
                    };
                }
                dirty = true;
            }
        }

        let want_live = ui.settings.theme.live_desktop_refraction
            && !ui.settings.theme.reduce_transparency
            && !canvas.accessibility.solid
            && !canvas.accessibility.high_contrast;
        let backdrop_dirty = surface.poll_desktop_dirty(want_live);

        if dirty || ui.wants_animation() {
            dirty = false;
            canvas.accessibility = crate::native::read_accessibility();
            canvas.window_active = focused;
            canvas.live_desktop = surface.live_desktop_ready(want_live);
            canvas.set_viewport(wpx as u32, hpx as u32, scale);

            let draw_act = ui.draw(&mut canvas, &snapshot, inp, true);
            if draw_act != UiAction::None && action == UiAction::None {
                action = draw_act;
            }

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
        }

        // Apply live settings edits (debounced writes to daemon + immediate window chrome sync)
        if ui.settings != applied_settings {
            if ui.settings.theme != applied_settings.theme {
                surface.apply_frame_chrome(ui.settings.theme);
            }
            if ui.settings.ui_scale != applied_settings.ui_scale {
                surface.resize_for_scale(ui.settings.ui_scale);
            }
            if ui.settings.override_mode != applied_settings.override_mode {
                let _ = bridge.set_override(ui.settings.override_mode);
            }
            applied_settings = ui.settings.clone();
            settings_save_due = Some(now + Duration::from_millis(120));
            dirty = true;
        }
        if let Some(due) = settings_save_due
            && now >= due
            && ui.drag_slider.is_none()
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
                let res = if cur { startup::unregister() } else { startup::register() };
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
                dirty = true;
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
                dirty = true;
            }
            UiAction::CalibrateOffHead => {
                let _ = bridge.calibrate_off_head();
                ui.set_notice("Calibrated off-head proximity baseline", now);
                next_poll = now;
                dirty = true;
            }
            UiAction::ResetFactoryThreshold => {
                let _ = bridge.reset_factory_threshold();
                ui.set_notice("Reset threshold to factory calibration", now);
                next_poll = now;
                dirty = true;
            }
            UiAction::RestoreAudioNow => {
                let _ = bridge.restore_audio_now();
                ui.set_notice("Restored headset audio endpoints", now);
                next_poll = now;
                dirty = true;
            }
            UiAction::RefreshAudio => {
                let _ = bridge.refresh_now();
                ui.set_notice("Refreshed Windows audio endpoints", now);
                next_poll = now;
                dirty = true;
            }
            UiAction::ClearLogs => {
                let _ = bridge.clear_logs();
                next_poll = now;
                dirty = true;
            }
            UiAction::CopyDiagnostics => {
                let txt = snapshot.diagnostics_text(ui.offset_secs);
                if arboard::Clipboard::new().and_then(|mut c| c.set_text(txt)).is_ok() {
                    ui.set_notice("Copied diagnostics to clipboard", now);
                }
                dirty = true;
            }
            UiAction::CopyScreenshot => {
                match surface.copy_screenshot_to_clipboard() {
                    Ok(()) => ui.set_notice("Copied window screenshot to clipboard", now),
                    Err(e) => ui.set_notice(format!("Screenshot failed: {e}"), now),
                }
                dirty = true;
            }
            UiAction::OpenSettingsFolder => {
                if let Ok(dir) = crate::config::data_dir() {
                    let _ = std::fs::create_dir_all(&dir);
                    let _ = std::process::Command::new("explorer.exe").arg(&dir).spawn();
                    ui.set_notice("Opened settings folder", now);
                }
                dirty = true;
            }
            UiAction::CopyExePath => {
                let exe = startup::current_exe_display();
                if arboard::Clipboard::new().and_then(|mut c| c.set_text(exe)).is_ok() {
                    ui.set_notice("Copied executable path to clipboard", now);
                }
                dirty = true;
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
    let _ = LOGICAL_H;
    Ok(())
}

/// Offline preview renderer for automated multi-theme / modal visual verification.
pub fn render_previews(dir: &std::path::Path) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let mut cfg = Settings::default();
    let mut sensor = crate::sensor::SensorEngine::new(&cfg);
    // Give HID worker ~1.2s to capture real live packets if headset is connected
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

    let mut cv = Canvas::new()?;
    let now = Instant::now();
    let inp = crate::native::InputState {
        mx: -999.0,
        my: -999.0,
        pressed: false,
        down: false,
        clicked: false,
        wheel: 0.0,
        ctrl: false,
        now,
    };

    let render_one = |cv: &mut Canvas, settings: Settings, page: crate::ui::Page, overlay: crate::ui::Overlay, file: &str| -> Result<(), String> {
        let mut ui = UiState::new(settings, startup::local_utc_offset_secs());
        ui.page = page;
        ui.lens_y = page.nav_y();
        ui.overlay = overlay;
        ui.win_startup = Startup::Enabled(true);
        ui.steamvr_startup = Startup::Enabled(false);
        cv.window_active = true;
        cv.live_desktop = false;
        cv.set_viewport(LOGICAL_W as u32, LOGICAL_H as u32, 1.0);
        // Settle springs in 2 passes with Reduce Motion temporarily off/settled
        ui.draw(cv, &snap, inp, true);
        ui.draw(cv, &snap, inp, true);
        let bg = ui.settings.theme.resolved_colors()[0];
        cv.save_png(&dir.join(file), bg)
    };

    // 1. Dark Overview
    cfg.theme = crate::theme::Theme::default();
    render_one(&mut cv, cfg.clone(), crate::ui::Page::Overview, crate::ui::Overlay::None, "preview-dark-overview.png")?;
    // 2. Dark Audio Routing
    render_one(&mut cv, cfg.clone(), crate::ui::Page::Audio, crate::ui::Overlay::None, "preview-dark-audio.png")?;
    // 3. Dark Proximity Sensor
    render_one(&mut cv, cfg.clone(), crate::ui::Page::Sensor, crate::ui::Overlay::None, "preview-dark-sensor.png")?;
    // 3b. Dark Startup & App
    render_one(&mut cv, cfg.clone(), crate::ui::Page::Startup, crate::ui::Overlay::None, "preview-dark-startup.png")?;
    // 4. Appearance Modal over Dark
    render_one(&mut cv, cfg.clone(), crate::ui::Page::Overview, crate::ui::Overlay::Appearance, "preview-dark-appearance.png")?;
    // 5. Light Overview
    let mut light = cfg.clone();
    light.theme.apply_preset(1);
    render_one(&mut cv, light, crate::ui::Page::Overview, crate::ui::Overlay::None, "preview-light-overview.png")?;
    // 6. Hue Shift (+115°) on Dark
    let mut hued = cfg.clone();
    hued.theme.hue_shift = 115;
    render_one(&mut cv, hued, crate::ui::Page::Overview, crate::ui::Overlay::None, "preview-hue-shift.png")?;
    // 7. Reduce Transparency opaque fallback
    let mut solid = cfg;
    solid.theme.reduce_transparency = true;
    render_one(&mut cv, solid, crate::ui::Page::Overview, crate::ui::Overlay::None, "preview-reduce-transparency.png")?;

    Ok(())
}
