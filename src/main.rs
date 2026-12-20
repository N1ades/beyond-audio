#![windows_subsystem = "windows"]
#![allow(dead_code)]

mod audio;
mod canvas;
mod config;
mod gate;
mod json;
mod native;
mod popup;
mod runtime;
mod sensor;
mod startup;
mod theme;
mod tray;
mod ui;
mod ui_pipe;
mod window;

use std::path::PathBuf;
use std::time::{Duration, Instant};

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let command = args.get(1).map(String::as_str);
    let result = match command {
        Some("--register") => startup::register(),
        Some("--unregister") => startup::unregister(),
        Some("--status") => match startup::status() {
            Ok(true) => Ok(()),
            Ok(false) => std::process::exit(2),
            Err(e) => Err(e),
        },
        Some("--register-steamvr") => startup::set_steamvr_autolaunch(true),
        Some("--unregister-steamvr") => startup::set_steamvr_autolaunch(false),
        Some("--status-steamvr") => match startup::steamvr_status() {
            Ok(true) => Ok(()),
            Ok(false) => std::process::exit(2),
            Err(e) => Err(e),
        },
        Some("--background") => tray::run(true),
        Some("--window-child") => ui_pipe::run_window_child(),
        Some("--menu-child") => popup::run_child().map(|action| std::process::exit(action as i32)),
        Some("--probe") => run_probe(),
        Some("--render-preview") => match args.get(2) {
            Some(dir) => window::render_previews(&PathBuf::from(dir)),
            None => Err("Usage: --render-preview <output-dir>".into()),
        },
        None => tray::run(false),
        _ => Err(
            "Available commands: --background, --register, --unregister, --status, --register-steamvr, --unregister-steamvr, --status-steamvr, --probe".into(),
        ),
    };
    if let Err(message) = result {
        if matches!(command, None | Some("--background" | "--window-child" | "--menu-child")) {
            tray::error(&message);
        } else {
            eprintln!("{message}");
        }
        std::process::exit(1);
    }
}

/// Strictly read-only diagnostic check: samples live Bigscreen Beyond HID proximity,
/// SteamVR activity, and Windows audio endpoints, writing a report to `%LOCALAPPDATA%\Beyond Audio\last-probe.txt`.
fn run_probe() -> Result<(), String> {
    let cfg = config::Settings::load();
    let mut sensor = sensor::SensorEngine::new(&cfg);
    // Allow up to 1.6s for passive HID 0x23 status packet arrival
    let start = Instant::now();
    let mut sn = sensor.poll(&cfg, start);
    while !sn.hid_streaming && start.elapsed() < Duration::from_millis(1600) {
        std::thread::sleep(Duration::from_millis(100));
        sn = sensor.poll(&cfg, Instant::now());
    }
    let mut audio = audio::AudioController::new();
    let au = audio.enumerate(&cfg.output, &cfg.input);

    let mut report = String::new();
    report.push_str(&format!("Beyond Audio v{} — Hardware Probe\n", env!("CARGO_PKG_VERSION")));
    report.push_str(&format!(
        "Factory calibration: loaded={} serial={} cal={} thresh={} hyst={} trim={} offset={}\n",
        sn.factory_cal.loaded_from_disk,
        sn.factory_cal.serial,
        sn.factory_cal.cal,
        sn.factory_cal.thresh,
        sn.factory_cal.hyst,
        sn.factory_cal.trim,
        sn.factory_cal.prox_offset,
    ));
    report.push_str(&format!(
        "HID: connected={} streaming={} rate={:.2}Hz raw_prox={} avg_prox={} eff_thresh={} hyst={} worn={:?}\n",
        sn.hid_connected,
        sn.hid_streaming,
        sn.hid_rate_hz,
        sn.raw_prox,
        sn.avg_prox,
        sn.eff_thresh,
        sn.eff_hyst,
        sn.hid_worn,
    ));
    report.push_str(&format!(
        "HID Telemetry: fan_duty={} mainboard={:?}C dispL={:?}C dispR={:?}C fw_state=0x{:02X}\n",
        sn.fan_duty, sn.mainboard_c, sn.disp_left_c, sn.disp_right_c, sn.fw_state,
    ));
    report.push_str(&format!(
        "OpenVR: connected={} model='{}' serial='{}' activity={} worn={:?}\n",
        sn.openvr_connected,
        sn.hmd_model,
        sn.hmd_serial,
        sn.openvr_activity.label(),
        sn.openvr_worn,
    ));
    report.push_str(&format!(
        "Fused: source='{}' effective_worn={:?}\n\n",
        sn.active_source, sn.effective_worn
    ));
    report.push_str(&format!(
        "Resolved Output: {} ({:?})\n",
        au.resolved_output_name, au.resolved_output_id
    ));
    for d in &au.outputs {
        report.push_str(&format!(
            "  [OUT] beyond={} def={} dis={} mute={} vol={:.0}% peak={:.2} | {} ({})\n",
            d.is_beyond,
            d.is_default_console,
            d.disabled,
            d.muted,
            d.volume * 100.0,
            d.peak,
            d.name,
            d.id
        ));
    }
    report.push_str(&format!(
        "Resolved Input: {} ({:?})\n",
        au.resolved_input_name, au.resolved_input_id
    ));
    for d in &au.inputs {
        report.push_str(&format!(
            "  [IN ] beyond={} def={} dis={} mute={} vol={:.0}% peak={:.2} | {} ({})\n",
            d.is_beyond,
            d.is_default_console,
            d.disabled,
            d.muted,
            d.volume * 100.0,
            d.peak,
            d.name,
            d.id
        ));
    }

    if let Ok(dir) = config::data_dir() {
        let _ = std::fs::create_dir_all(&dir);
        let _ = std::fs::write(dir.join("last-probe.txt"), &report);
    }
    Ok(())
}
