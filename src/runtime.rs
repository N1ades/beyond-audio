//! Background runtime coordinator linking `SensorEngine`, `GateController`, and `AudioController`.

use crate::audio::{AudioController, AudioSnapshot};
use crate::config::{AudioAction, OverrideMode, Settings, ThresholdMode};
use crate::gate::{GateController, PendingTransition};
use crate::sensor::{SensorEngine, SensorSnapshot};
use crate::startup;
use std::collections::VecDeque;
use std::io::Write as _;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, AtomicU64, Ordering},
};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

const MAX_LOG_ENTRIES: usize = 80;
const MAX_LOG_FILE_BYTES: u64 = 256 * 1024;

#[derive(Clone, Debug)]
pub struct LogEntry {
    pub ts: u64,
    pub level: u8, // 0 = info, 1 = ok, 2 = warn, 3 = err
    pub message: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum TrayIconKind {
    Worn = 1,
    Muted = 2,
    Override = 3,
}

#[derive(Clone, Debug)]
pub struct AppSnapshot {
    pub sensor: SensorSnapshot,
    pub audio: AudioSnapshot,
    pub desired_active: Option<bool>,
    pub pending: Option<PendingTransition>,
    pub override_mode: OverrideMode,
    pub logs: Vec<LogEntry>,
    pub updated_ts: u64,
}

impl Default for AppSnapshot {
    fn default() -> Self {
        Self {
            sensor: SensorSnapshot::default(),
            audio: AudioSnapshot::default(),
            desired_active: None,
            pending: None,
            override_mode: OverrideMode::Auto,
            logs: Vec::new(),
            updated_ts: startup::now_unix_secs(),
        }
    }
}

impl AppSnapshot {
    pub fn tray_icon(&self) -> TrayIconKind {
        match self.override_mode {
            OverrideMode::ForceOn | OverrideMode::ForceOff | OverrideMode::Paused => {
                TrayIconKind::Override
            }
            OverrideMode::Auto => match self.desired_active {
                Some(true) => TrayIconKind::Worn,
                _ => TrayIconKind::Muted,
            },
        }
    }

    pub fn tray_tooltip(&self) -> String {
        let state = match self.override_mode {
            OverrideMode::ForceOn => "Force On",
            OverrideMode::ForceOff => "Force Off",
            OverrideMode::Paused => "Paused",
            OverrideMode::Auto => match self.desired_active {
                Some(true) => "Worn · Audio Active",
                Some(false) => "Off-Head · Audio Gated",
                None => "Waiting for Beyond",
            },
        };
        if self.sensor.hid_streaming {
            format!(
                "Beyond Audio — {state} (prox {} / {})",
                self.sensor.avg_prox, self.sensor.eff_thresh
            )
        } else if self.sensor.openvr_connected {
            format!(
                "Beyond Audio — {state} (SteamVR: {})",
                self.sensor.openvr_activity.label()
            )
        } else {
            format!("Beyond Audio — {state}")
        }
    }

    pub fn diagnostics_text(&self, offset_secs: i64) -> String {
        let mut s = String::new();
        s.push_str(&format!(
            "Beyond Audio v{}\n",
            env!("CARGO_PKG_VERSION")
        ));
        s.push_str(&format!(
            "Sensor source: {} | HID connected: {} | streaming: {} ({:.1} Hz)\n",
            self.sensor.active_source,
            self.sensor.hid_connected,
            self.sensor.hid_streaming,
            self.sensor.hid_rate_hz
        ));
        s.push_str(&format!(
            "Proximity: raw={} avg={} thresh={} hyst={} | factory(cal={} thresh={} hyst={} trim={} offset={})\n",
            self.sensor.raw_prox,
            self.sensor.avg_prox,
            self.sensor.eff_thresh,
            self.sensor.eff_hyst,
            self.sensor.factory_cal.cal,
            self.sensor.factory_cal.thresh,
            self.sensor.factory_cal.hyst,
            self.sensor.factory_cal.trim,
            self.sensor.factory_cal.prox_offset,
        ));
        s.push_str(&format!(
            "SteamVR connected: {} | activity: {} | HMD: {} ({})\n",
            self.sensor.openvr_connected,
            self.sensor.openvr_activity.label(),
            self.sensor.hmd_model,
            self.sensor.hmd_serial
        ));
        s.push_str(&format!(
            "Output target: {} (gated={})\nInput target: {} (gated={})\n",
            self.audio.resolved_output_name,
            self.audio.output_gated,
            self.audio.resolved_input_name,
            self.audio.input_gated
        ));
        s.push_str("\nRecent log:\n");
        for e in self.logs.iter().rev().take(25) {
            s.push_str(&format!(
                "[{}] {}\n",
                startup::format_local_hms(e.ts, offset_secs),
                e.message
            ));
        }
        s
    }
}

pub enum RuntimeCommand {
    UpdateSettings(Settings),
    SetOverride(OverrideMode),
    CalibrateOffHead,
    ResetFactoryThreshold,
    ClearLogs,
    RestoreAudioNow,
    RefreshNow,
}

pub struct Runtime {
    stop: Arc<AtomicBool>,
    snapshot: Arc<Mutex<AppSnapshot>>,
    settings: Arc<Mutex<Settings>>,
    commands: Arc<Mutex<VecDeque<RuntimeCommand>>>,
    generation: Arc<AtomicU64>,
    thread: Option<JoinHandle<()>>,
}

impl Runtime {
    pub fn start(
        initial_settings: Settings,
        on_tray_update: impl Fn(TrayIconKind, String) + Send + 'static,
    ) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let snapshot = Arc::new(Mutex::new(AppSnapshot::default()));
        let settings = Arc::new(Mutex::new(initial_settings.clone()));
        let commands = Arc::new(Mutex::new(VecDeque::new()));
        let generation = Arc::new(AtomicU64::new(1));

        let stop_bg = Arc::clone(&stop);
        let snap_bg = Arc::clone(&snapshot);
        let set_bg = Arc::clone(&settings);
        let cmd_bg = Arc::clone(&commands);
        let gen_bg = Arc::clone(&generation);

        let thread = thread::Builder::new()
            .name("beyond-audio-runtime".into())
            .spawn(move || {
                runtime_loop(
                    initial_settings,
                    stop_bg,
                    snap_bg,
                    set_bg,
                    cmd_bg,
                    gen_bg,
                    on_tray_update,
                )
            })
            .ok();

        Self {
            stop,
            snapshot,
            settings,
            commands,
            generation,
            thread,
        }
    }

    pub fn generation(&self) -> u64 {
        self.generation.load(Ordering::Acquire)
    }

    pub fn snapshot(&self) -> AppSnapshot {
        self.snapshot
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    pub fn settings(&self) -> Settings {
        self.settings
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    pub fn send(&self, cmd: RuntimeCommand) {
        if let Ok(mut q) = self.commands.lock() {
            q.push_back(cmd);
        }
    }

    pub fn shutdown(mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(h) = self.thread.take() {
            let _ = h.join();
        }
    }
}

fn append_disk_log(ts: u64, level: u8, message: &str) {
    let Ok(dir) = crate::config::data_dir() else {
        return;
    };
    let path = dir.join("activity.log");
    let _ = std::fs::create_dir_all(&dir);
    if let Ok(meta) = std::fs::metadata(&path)
        && meta.len() > MAX_LOG_FILE_BYTES
        && let Ok(text) = std::fs::read_to_string(&path)
    {
        let keep_from = text.len() / 2;
        let trimmed = text[keep_from..]
            .find('\n')
            .map(|i| &text[keep_from + i + 1..])
            .unwrap_or("");
        let _ = std::fs::write(&path, trimmed);
    }
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
    {
        let lvl = match level {
            1 => "OK  ",
            2 => "WARN",
            3 => "ERR ",
            _ => "INFO",
        };
        let off = startup::local_utc_offset_secs();
        let hms = startup::format_local_hms(ts, off);
        let _ = writeln!(f, "[{hms}] [{lvl}] {message}");
    }
}

fn push_log(logs: &mut VecDeque<LogEntry>, level: u8, message: String) {
    let ts = startup::now_unix_secs();
    append_disk_log(ts, level, &message);
    if logs.len() >= MAX_LOG_ENTRIES {
        logs.pop_front();
    }
    logs.push_back(LogEntry { ts, level, message });
}

fn runtime_loop(
    mut cfg: Settings,
    stop: Arc<AtomicBool>,
    snapshot_out: Arc<Mutex<AppSnapshot>>,
    settings_out: Arc<Mutex<Settings>>,
    commands: Arc<Mutex<VecDeque<RuntimeCommand>>>,
    generation: Arc<AtomicU64>,
    on_tray_update: impl Fn(TrayIconKind, String),
) {
    let mut sensor = SensorEngine::new(&cfg);
    let mut gate = GateController::new();
    let mut audio = AudioController::new();
    let mut logs: VecDeque<LogEntry> = VecDeque::with_capacity(MAX_LOG_ENTRIES);

    let fc = sensor.factory_calibration().clone();
    if fc.loaded_from_disk {
        push_log(
            &mut logs,
            1,
            format!(
                "Loaded Beyond {} factory calibration (thresh={}, hyst={}, cal={} -> eff={})",
                fc.serial,
                fc.thresh,
                fc.hyst,
                fc.cal,
                fc.effective_threshold(cfg.sensitivity_offset)
            ),
        );
    } else {
        push_log(
            &mut logs,
            0,
            "Started Beyond Audio (default proximity threshold 1500)".into(),
        );
    }

    let started_at = Instant::now();
    let mut last_tray_icon = TrayIconKind::Muted;
    let mut last_tray_tip = String::new();
    let mut last_audio_enum = Instant::now() - Duration::from_secs(10);
    let mut last_drift_fix = Instant::now() - Duration::from_secs(10);
    let mut cached_audio = audio.enumerate(&cfg.output, &cfg.input);

    while !stop.load(Ordering::Relaxed) {
        let now = Instant::now();
        let mut force_reapply = false;

        // Drain UI / tray commands
        let pending_cmds: Vec<RuntimeCommand> = {
            let mut q = commands
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            q.drain(..).collect()
        };
        for cmd in pending_cmds {
            match cmd {
                RuntimeCommand::UpdateSettings(next) => {
                    let audio_changed = next.output != cfg.output
                        || next.input != cfg.input
                        || next.override_mode != cfg.override_mode
                        || next.sensor_source != cfg.sensor_source
                        || next.disconnect_behavior != cfg.disconnect_behavior;
                    cfg = next;
                    if let Ok(mut s) = settings_out.lock() {
                        *s = cfg.clone();
                    }
                    let _ = cfg.save();
                    if audio_changed {
                        gate.invalidate();
                        force_reapply = true;
                        last_audio_enum = now - Duration::from_secs(10);
                    }
                }
                RuntimeCommand::SetOverride(mode) => {
                    if cfg.override_mode != mode {
                        cfg.override_mode = mode;
                        if let Ok(mut s) = settings_out.lock() {
                            *s = cfg.clone();
                        }
                        let _ = cfg.save();
                        push_log(
                            &mut logs,
                            2,
                            format!("Override changed -> {}", mode.label()),
                        );
                        gate.invalidate();
                        force_reapply = true;
                    }
                }
                RuntimeCommand::CalibrateOffHead => {
                    let cur_snap = sensor.poll(&cfg, now);
                    if cur_snap.hid_streaming && cur_snap.raw_prox > 0 {
                        let base = cur_snap.avg_prox.max(cur_snap.raw_prox);
                        let new_thresh = base.saturating_add(700).clamp(200, 15000);
                        cfg.threshold_mode = ThresholdMode::Custom;
                        cfg.custom_threshold = new_thresh;
                        if let Ok(mut s) = settings_out.lock() {
                            *s = cfg.clone();
                        }
                        let _ = cfg.save();
                        push_log(
                            &mut logs,
                            1,
                            format!(
                                "Calibrated off-head baseline ({base}) -> custom threshold {new_thresh}"
                            ),
                        );
                    } else {
                        push_log(
                            &mut logs,
                            2,
                            "Cannot calibrate: waiting for live Beyond HID proximity stream".into(),
                        );
                    }
                }
                RuntimeCommand::ResetFactoryThreshold => {
                    cfg.threshold_mode = ThresholdMode::Factory;
                    cfg.sensitivity_offset = 0;
                    cfg.hysteresis = sensor.factory_calibration().hyst.clamp(25, 1000);
                    if let Ok(mut s) = settings_out.lock() {
                        *s = cfg.clone();
                    }
                    let _ = cfg.save();
                    push_log(&mut logs, 0, "Reset proximity threshold to factory calibration".into());
                }
                RuntimeCommand::ClearLogs => {
                    logs.clear();
                    push_log(&mut logs, 0, "Cleared activity log".into());
                }
                RuntimeCommand::RestoreAudioNow => {
                    for msg in audio.restore_all_force(&cfg.output, &cfg.input) {
                        push_log(&mut logs, 1, msg);
                    }
                    last_audio_enum = now - Duration::from_secs(10);
                }
                RuntimeCommand::RefreshNow => {
                    last_audio_enum = now - Duration::from_secs(10);
                }
            }
        }

        let sensor_snap = sensor.poll(&cfg, now);
        // On fresh startup while HID is connected and waiting for the very first 1 Hz status packet,
        // avoid committing a premature Off-Head gate (which would briefly drop VR audio on restart).
        let startup_hid_wait = cfg.override_mode == OverrideMode::Auto
            && gate.committed_active().is_none()
            && sensor_snap.effective_worn.is_none()
            && sensor_snap.hid_connected
            && now.saturating_duration_since(started_at) < Duration::from_secs(4);
        let tick = if startup_hid_wait {
            crate::gate::GateTick {
                desired_active: None,
                changed: false,
                pending: None,
            }
        } else {
            gate.update(sensor_snap.effective_worn, &cfg, now)
        };

        if (tick.changed || force_reapply)
            && let Some(active) = tick.desired_active
        {
            let reason = match cfg.override_mode {
                OverrideMode::ForceOn => "Manual override: Force On".to_string(),
                OverrideMode::ForceOff => "Manual override: Force Off".to_string(),
                _ if active => format!(
                    "Headset worn ({} · prox {})",
                    sensor_snap.active_source, sensor_snap.avg_prox
                ),
                _ => format!(
                    "Headset off-head ({} · prox {})",
                    sensor_snap.active_source, sensor_snap.avg_prox
                ),
            };
            push_log(&mut logs, if active { 1 } else { 0 }, reason);
            for msg in audio.apply_gate(active, &cfg.output, &cfg.input, cfg.fade_ms) {
                let lvl = if msg.contains("error:") || msg.contains("denied") {
                    3
                } else {
                    1
                };
                push_log(&mut logs, lvl, msg);
            }
            last_audio_enum = now - Duration::from_secs(10);
        }

        // Refresh audio endpoint states & peak meters every ~350ms (or immediately after gate change)
        if now.saturating_duration_since(last_audio_enum) >= Duration::from_millis(350) {
            cached_audio = audio.enumerate(&cfg.output, &cfg.input);
            last_audio_enum = now;

            // Enforce DisableDevice state if USB reconnect / PC wake re-activated the endpoint while off-head
            if cfg.override_mode != OverrideMode::Paused
                && tick.pending.is_none()
                && let Some(active) = tick.desired_active
                && now.saturating_duration_since(last_drift_fix) >= Duration::from_secs(2)
            {
                let out_drifted = cfg.output.enabled
                    && cfg.output.action == AudioAction::DisableDevice
                    && cached_audio
                        .resolved_output_id
                        .as_deref()
                        .and_then(|id| cached_audio.outputs.iter().find(|d| d.id == id))
                        .is_some_and(|d| d.disabled == active);
                let in_drifted = cfg.input.enabled
                    && cfg.input.action == AudioAction::DisableDevice
                    && cached_audio
                        .resolved_input_id
                        .as_deref()
                        .and_then(|id| cached_audio.inputs.iter().find(|d| d.id == id))
                        .is_some_and(|d| d.disabled == active);
                if out_drifted || in_drifted {
                    last_drift_fix = now;
                    for msg in audio.apply_gate(active, &cfg.output, &cfg.input, cfg.fade_ms) {
                        let lvl = if msg.contains("error:") || msg.contains("denied") {
                            3
                        } else {
                            1
                        };
                        push_log(&mut logs, lvl, msg);
                    }
                    cached_audio = audio.enumerate(&cfg.output, &cfg.input);
                }
            }
        }

        let next_snap = AppSnapshot {
            sensor: sensor_snap,
            audio: cached_audio.clone(),
            desired_active: tick.desired_active,
            pending: tick.pending,
            override_mode: cfg.override_mode,
            logs: logs.iter().cloned().collect(),
            updated_ts: startup::now_unix_secs(),
        };

        let icon = next_snap.tray_icon();
        let tip = next_snap.tray_tooltip();
        if icon != last_tray_icon || tip != last_tray_tip {
            last_tray_icon = icon;
            last_tray_tip = tip.clone();
            on_tray_update(icon, tip);
        }

        if let Ok(mut out) = snapshot_out.lock() {
            *out = next_snap;
        }
        generation.fetch_add(1, Ordering::Release);

        thread::sleep(Duration::from_millis(160));
    }

    if cfg.restore_on_exit {
        let _ = audio.restore_all(&cfg.output, &cfg.input);
    }
}
