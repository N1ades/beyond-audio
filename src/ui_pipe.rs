//! Framed stdin/stdout IPC between the background tray daemon and `--window-child`.

use crate::audio::AudioDeviceInfo;
use crate::config::{OverrideMode, Settings};
use crate::gate::PendingTransition;
use crate::runtime::{AppSnapshot, LogEntry, Runtime, RuntimeCommand};
use crate::sensor::{FactoryCalibration, OpenVrActivity};
use std::io::{self, Read, Write};
use std::sync::atomic::{AtomicBool, Ordering};

const MAX_PACKET: usize = 2 * 1024 * 1024;
static STARTUP_CHANGED: AtomicBool = AtomicBool::new(false);

pub fn startup_changed() {
    STARTUP_CHANGED.store(true, Ordering::Relaxed);
}

fn invalid(msg: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, msg)
}

fn write_frame(out: &mut impl Write, data: &[u8]) -> io::Result<()> {
    if data.len() > MAX_PACKET {
        return Err(invalid("IPC frame exceeds limit"));
    }
    out.write_all(&(data.len() as u32).to_le_bytes())?;
    out.write_all(data)?;
    out.flush()
}

fn read_frame(input: &mut impl Read) -> io::Result<Vec<u8>> {
    let mut len_buf = [0u8; 4];
    input.read_exact(&mut len_buf)?;
    let len = u32::from_le_bytes(len_buf) as usize;
    if len > MAX_PACKET {
        return Err(invalid("IPC frame length invalid"));
    }
    let mut data = vec![0u8; len];
    input.read_exact(&mut data)?;
    Ok(data)
}

fn clean(s: &str) -> String {
    s.replace(['\t', '\n', '\r'], " ")
}

fn encode_opt_bool(b: Option<bool>) -> i8 {
    match b {
        None => -1,
        Some(false) => 0,
        Some(true) => 1,
    }
}

fn decode_opt_bool(s: &str) -> Option<bool> {
    match s.parse::<i8>().ok()? {
        0 => Some(false),
        1 => Some(true),
        _ => None,
    }
}

fn encode_opt_f32(v: Option<f32>) -> String {
    match v {
        Some(x) if x.is_finite() => format!("{x:.2}"),
        _ => "-".into(),
    }
}

fn decode_opt_f32(s: &str) -> Option<f32> {
    if s == "-" {
        None
    } else {
        s.parse::<f32>().ok().filter(|v| v.is_finite())
    }
}

fn encode_snapshot(snap: &AppSnapshot, settings: &Settings, startup_changed: bool) -> String {
    let mut s = String::with_capacity(4096);
    let sn = &snap.sensor;
    let fc = &sn.factory_cal;
    let au = &snap.audio;
    let (pt_act, pt_rem, pt_prog) = match snap.pending {
        Some(p) => (i8::from(p.target_active), p.remaining_secs, p.progress),
        None => (-1, 0.0, 0.0),
    };
    s.push_str(&format!(
        "H\t{}\t{}\t{}\t{}\t{:.3}\t{:.3}\t{}\t{}\n",
        u8::from(startup_changed),
        encode_opt_bool(snap.desired_active),
        snap.override_mode as u8,
        pt_act,
        pt_rem,
        pt_prog,
        snap.updated_ts,
        clean(sn.active_source),
    ));
    s.push_str(&format!(
        "S\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{:.2}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\n",
        u8::from(sn.hid_connected),
        u8::from(sn.hid_streaming),
        encode_opt_bool(sn.hid_worn),
        sn.raw_prox,
        sn.avg_prox,
        sn.eff_thresh,
        sn.eff_hyst,
        sn.hid_rate_hz,
        sn.hid_samples,
        sn.fan_duty,
        encode_opt_f32(sn.mainboard_c),
        encode_opt_f32(sn.disp_left_c),
        encode_opt_f32(sn.disp_right_c),
        sn.fw_state,
        u8::from(sn.openvr_connected),
        sn.openvr_activity as u8,
        encode_opt_bool(sn.openvr_worn),
        encode_opt_bool(sn.effective_worn),
        clean(&sn.hmd_model),
        clean(&sn.hmd_serial),
    ));
    s.push_str(&format!(
        "F\t{}\t{}\t{}\t{}\t{}\t{}\t{}\n",
        u8::from(fc.loaded_from_disk),
        fc.cal,
        fc.thresh,
        fc.hyst,
        fc.trim,
        fc.prox_offset,
        clean(&fc.serial),
    ));
    let hist: String = sn
        .history
        .iter()
        .map(u16::to_string)
        .collect::<Vec<_>>()
        .join(",");
    s.push_str(&format!("P\t{hist}\n"));
    s.push_str(&format!(
        "A\t{}\t{}\t{}\t{}\t{}\t{}\t{}\n",
        clean(au.resolved_output_id.as_deref().unwrap_or("")),
        clean(&au.resolved_output_name),
        clean(au.resolved_input_id.as_deref().unwrap_or("")),
        clean(&au.resolved_input_name),
        u8::from(au.output_gated),
        u8::from(au.input_gated),
        clean(au.last_error.as_deref().unwrap_or("")),
    ));
    for d in &au.outputs {
        s.push_str(&format!(
            "O\t{}\t{}\t{}\t{}\t{}\t{}\t{:.3}\t{:.3}\t{}\n",
            clean(&d.id),
            clean(&d.name),
            u8::from(d.disabled),
            u8::from(d.is_default_console),
            u8::from(d.is_default_comms),
            u8::from(d.muted),
            d.volume,
            d.peak,
            u8::from(d.is_beyond),
        ));
    }
    for d in &au.inputs {
        s.push_str(&format!(
            "I\t{}\t{}\t{}\t{}\t{}\t{}\t{:.3}\t{:.3}\t{}\n",
            clean(&d.id),
            clean(&d.name),
            u8::from(d.disabled),
            u8::from(d.is_default_console),
            u8::from(d.is_default_comms),
            u8::from(d.muted),
            d.volume,
            d.peak,
            u8::from(d.is_beyond),
        ));
    }
    for e in &snap.logs {
        s.push_str(&format!("L\t{}\t{}\t{}\n", e.ts, e.level, clean(&e.message)));
    }
    // Single-line compact settings JSON so UI stays synced with tray popup / calibration edits
    let cfg_one_line = settings.to_json().replace(['\n', '\r'], " ");
    s.push_str(&format!("C\t{cfg_one_line}\n"));
    s
}

fn decode_activity(v: u8) -> OpenVrActivity {
    match v {
        1 => OpenVrActivity::Unknown,
        2 => OpenVrActivity::Idle,
        3 => OpenVrActivity::UserInteraction,
        4 => OpenVrActivity::UserInteractionTimeout,
        5 => OpenVrActivity::Standby,
        6 => OpenVrActivity::IdleTimeout,
        _ => OpenVrActivity::Disconnected,
    }
}

fn decode_snapshot(text: &str) -> (AppSnapshot, Option<Settings>, bool) {
    let mut snap = AppSnapshot::default();
    let mut startup_changed = false;
    let mut cfg: Option<Settings> = None;

    for line in text.lines() {
        let mut p = line.split('\t');
        match p.next() {
            Some("H") => {
                startup_changed = p.next() == Some("1");
                snap.desired_active = p.next().and_then(decode_opt_bool);
                snap.override_mode = p
                    .next()
                    .and_then(|v| v.parse::<u8>().ok())
                    .map(OverrideMode::from_u8)
                    .unwrap_or(OverrideMode::Auto);
                let pt_act = p.next().and_then(|v| v.parse::<i8>().ok()).unwrap_or(-1);
                let pt_rem = p.next().and_then(|v| v.parse::<f32>().ok()).unwrap_or(0.0);
                let pt_prog = p.next().and_then(|v| v.parse::<f32>().ok()).unwrap_or(0.0);
                snap.pending = if pt_act >= 0 {
                    Some(PendingTransition {
                        target_active: pt_act != 0,
                        remaining_secs: pt_rem,
                        progress: pt_prog,
                    })
                } else {
                    None
                };
                snap.updated_ts = p.next().and_then(|v| v.parse().ok()).unwrap_or(0);
                snap.sensor.active_source = match p.next().unwrap_or("") {
                    "Direct HID" => "Direct HID",
                    "SteamVR" => "SteamVR",
                    "HID (waiting)" => "HID (waiting)",
                    "HID Offline" => "HID Offline",
                    "SteamVR Offline" => "SteamVR Offline",
                    "Disconnected" => "Disconnected",
                    _ => "Waiting",
                };
            }
            Some("S") => {
                let sn = &mut snap.sensor;
                sn.hid_connected = p.next() == Some("1");
                sn.hid_streaming = p.next() == Some("1");
                sn.hid_worn = p.next().and_then(decode_opt_bool);
                sn.raw_prox = p.next().and_then(|v| v.parse().ok()).unwrap_or(0);
                sn.avg_prox = p.next().and_then(|v| v.parse().ok()).unwrap_or(0);
                sn.eff_thresh = p.next().and_then(|v| v.parse().ok()).unwrap_or(1500);
                sn.eff_hyst = p.next().and_then(|v| v.parse().ok()).unwrap_or(100);
                sn.hid_rate_hz = p.next().and_then(|v| v.parse().ok()).unwrap_or(0.0);
                sn.hid_samples = p.next().and_then(|v| v.parse().ok()).unwrap_or(0);
                sn.fan_duty = p.next().and_then(|v| v.parse().ok()).unwrap_or(0);
                sn.mainboard_c = p.next().and_then(decode_opt_f32);
                sn.disp_left_c = p.next().and_then(decode_opt_f32);
                sn.disp_right_c = p.next().and_then(decode_opt_f32);
                sn.fw_state = p.next().and_then(|v| v.parse().ok()).unwrap_or(0);
                sn.openvr_connected = p.next() == Some("1");
                sn.openvr_activity = p
                    .next()
                    .and_then(|v| v.parse::<u8>().ok())
                    .map(decode_activity)
                    .unwrap_or(OpenVrActivity::Disconnected);
                sn.openvr_worn = p.next().and_then(decode_opt_bool);
                sn.effective_worn = p.next().and_then(decode_opt_bool);
                sn.hmd_model = p.next().unwrap_or("").to_owned();
                sn.hmd_serial = p.next().unwrap_or("").to_owned();
            }
            Some("F") => {
                snap.sensor.factory_cal = FactoryCalibration {
                    loaded_from_disk: p.next() == Some("1"),
                    cal: p.next().and_then(|v| v.parse().ok()).unwrap_or(0),
                    thresh: p.next().and_then(|v| v.parse().ok()).unwrap_or(1500),
                    hyst: p.next().and_then(|v| v.parse().ok()).unwrap_or(100),
                    trim: p.next().and_then(|v| v.parse().ok()).unwrap_or(0),
                    prox_offset: p.next().and_then(|v| v.parse().ok()).unwrap_or(0),
                    serial: p.next().unwrap_or("").to_owned(),
                };
            }
            Some("P") => {
                if let Some(csv) = p.next()
                    && !csv.is_empty()
                {
                    snap.sensor.history = csv
                        .split(',')
                        .filter_map(|v| v.parse::<u16>().ok())
                        .collect();
                }
            }
            Some("A") => {
                let out_id = p.next().unwrap_or("");
                snap.audio.resolved_output_id = (!out_id.is_empty()).then(|| out_id.to_owned());
                snap.audio.resolved_output_name = p.next().unwrap_or("").to_owned();
                let in_id = p.next().unwrap_or("");
                snap.audio.resolved_input_id = (!in_id.is_empty()).then(|| in_id.to_owned());
                snap.audio.resolved_input_name = p.next().unwrap_or("").to_owned();
                snap.audio.output_gated = p.next() == Some("1");
                snap.audio.input_gated = p.next() == Some("1");
                let err = p.next().unwrap_or("");
                snap.audio.last_error = (!err.is_empty()).then(|| err.to_owned());
            }
            Some(kind @ ("O" | "I")) => {
                let dev = AudioDeviceInfo {
                    id: p.next().unwrap_or("").to_owned(),
                    name: p.next().unwrap_or("").to_owned(),
                    disabled: p.next() == Some("1"),
                    is_default_console: p.next() == Some("1"),
                    is_default_comms: p.next() == Some("1"),
                    muted: p.next() == Some("1"),
                    volume: p.next().and_then(|v| v.parse().ok()).unwrap_or(1.0),
                    peak: p.next().and_then(|v| v.parse().ok()).unwrap_or(0.0),
                    is_beyond: p.next() == Some("1"),
                };
                if kind == "O" {
                    snap.audio.outputs.push(dev);
                } else {
                    snap.audio.inputs.push(dev);
                }
            }
            Some("L") => {
                snap.logs.push(LogEntry {
                    ts: p.next().and_then(|v| v.parse().ok()).unwrap_or(0),
                    level: p.next().and_then(|v| v.parse().ok()).unwrap_or(0),
                    message: p.next().unwrap_or("").to_owned(),
                });
            }
            Some("C") => {
                if let Some(json_str) = p.next() {
                    cfg = Some(Settings::from_json(json_str));
                }
            }
            _ => {}
        }
    }
    (snap, cfg, startup_changed)
}

// ── Host side (runs inside tray daemon worker thread) ──

pub fn serve_window(
    mut input: impl Read,
    mut output: impl Write,
    runtime: &Runtime,
    on_quit: impl Fn(),
) -> io::Result<()> {
    let init_cfg = runtime.settings().to_json();
    write_frame(&mut output, init_cfg.as_bytes())?;

    loop {
        let req = match read_frame(&mut input) {
            Ok(data) => data,
            Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Ok(()),
            Err(e) => return Err(e),
        };
        if req.is_empty() {
            continue;
        }
        match req[0] {
            b'G' => {
                let last_gen = if req.len() >= 9 {
                    u64::from_le_bytes(req[1..9].try_into().unwrap())
                } else {
                    0
                };
                let cur_gen = runtime.generation();
                let sc = STARTUP_CHANGED.swap(false, Ordering::AcqRel);
                if cur_gen != last_gen || sc {
                    let snap = runtime.snapshot();
                    let cfg = runtime.settings();
                    let body = encode_snapshot(&snap, &cfg, sc);
                    let mut resp = Vec::with_capacity(9 + body.len());
                    resp.push(1);
                    resp.extend_from_slice(&cur_gen.to_le_bytes());
                    resp.extend_from_slice(body.as_bytes());
                    write_frame(&mut output, &resp)?;
                } else {
                    write_frame(&mut output, &[0])?;
                }
            }
            b'S' => {
                if let Ok(json) = std::str::from_utf8(&req[1..]) {
                    let next = Settings::from_json(json);
                    runtime.send(RuntimeCommand::UpdateSettings(next));
                }
                write_frame(&mut output, b"OK")?;
            }
            b'O' => {
                let mode = OverrideMode::from_u8(req.get(1).copied().unwrap_or(0));
                runtime.send(RuntimeCommand::SetOverride(mode));
                write_frame(&mut output, b"OK")?;
            }
            b'K' => {
                runtime.send(RuntimeCommand::CalibrateOffHead);
                write_frame(&mut output, b"OK")?;
            }
            b'F' => {
                runtime.send(RuntimeCommand::ResetFactoryThreshold);
                write_frame(&mut output, b"OK")?;
            }
            b'X' => {
                runtime.send(RuntimeCommand::ClearLogs);
                write_frame(&mut output, b"OK")?;
            }
            b'R' => {
                runtime.send(RuntimeCommand::RestoreAudioNow);
                write_frame(&mut output, b"OK")?;
            }
            b'E' => {
                runtime.send(RuntimeCommand::RefreshNow);
                write_frame(&mut output, b"OK")?;
            }
            b'Q' => {
                let _ = write_frame(&mut output, b"OK");
                on_quit();
                return Ok(());
            }
            _ => {
                write_frame(&mut output, b"OK")?;
            }
        }
    }
}

// ── Client side (runs inside `--window-child`) ──

pub struct WindowClient<R, W> {
    input: R,
    output: W,
}

pub type SnapshotReply = (u64, AppSnapshot, Option<Settings>, bool);

impl<R: Read, W: Write> WindowClient<R, W> {
    pub fn connect(mut input: R, output: W) -> io::Result<(Self, Settings)> {
        let frame = read_frame(&mut input)?;
        let json = std::str::from_utf8(&frame).map_err(|_| invalid("Invalid UTF-8 settings"))?;
        let settings = Settings::from_json(json);
        Ok((Self { input, output }, settings))
    }

    pub fn snapshot_if_changed(
        &mut self,
        last_gen: u64,
    ) -> io::Result<Option<SnapshotReply>> {
        let mut req = [0u8; 9];
        req[0] = b'G';
        req[1..9].copy_from_slice(&last_gen.to_le_bytes());
        write_frame(&mut self.output, &req)?;
        let resp = read_frame(&mut self.input)?;
        if resp.first() != Some(&1) || resp.len() < 9 {
            return Ok(None);
        }
        let snap_gen = u64::from_le_bytes(resp[1..9].try_into().unwrap());
        let text = std::str::from_utf8(&resp[9..]).map_err(|_| invalid("Invalid UTF-8 snapshot"))?;
        let (snap, cfg, sc) = decode_snapshot(text);
        Ok(Some((snap_gen, snap, cfg, sc)))
    }

    pub fn save_settings(&mut self, settings: &Settings) -> io::Result<()> {
        let json = settings.to_json();
        let mut req = Vec::with_capacity(1 + json.len());
        req.push(b'S');
        req.extend_from_slice(json.as_bytes());
        write_frame(&mut self.output, &req)?;
        let _ = read_frame(&mut self.input)?;
        Ok(())
    }

    pub fn set_override(&mut self, mode: OverrideMode) -> io::Result<()> {
        write_frame(&mut self.output, &[b'O', mode as u8])?;
        let _ = read_frame(&mut self.input)?;
        Ok(())
    }

    pub fn calibrate_off_head(&mut self) -> io::Result<()> {
        write_frame(&mut self.output, b"K")?;
        let _ = read_frame(&mut self.input)?;
        Ok(())
    }

    pub fn reset_factory_threshold(&mut self) -> io::Result<()> {
        write_frame(&mut self.output, b"F")?;
        let _ = read_frame(&mut self.input)?;
        Ok(())
    }

    pub fn clear_logs(&mut self) -> io::Result<()> {
        write_frame(&mut self.output, b"X")?;
        let _ = read_frame(&mut self.input)?;
        Ok(())
    }

    pub fn restore_audio_now(&mut self) -> io::Result<()> {
        write_frame(&mut self.output, b"R")?;
        let _ = read_frame(&mut self.input)?;
        Ok(())
    }

    pub fn refresh_now(&mut self) -> io::Result<()> {
        write_frame(&mut self.output, b"E")?;
        let _ = read_frame(&mut self.input)?;
        Ok(())
    }

    pub fn quit_app(&mut self) -> io::Result<()> {
        let _ = write_frame(&mut self.output, b"Q");
        let _ = read_frame(&mut self.input);
        Ok(())
    }
}

pub fn run_window_child() -> Result<(), String> {
    let stdin = io::stdin();
    let stdout = io::stdout();
    let (mut client, settings) =
        WindowClient::connect(stdin.lock(), stdout.lock()).map_err(|e| e.to_string())?;
    crate::window::run(settings, &mut client).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_round_trip_and_oversized_rejection() {
        let mut buf = Vec::new();
        let payload = b"H\t1\t0\t2\t-1\t0.000\t0.000\t42\tDirect HID\n";
        write_frame(&mut buf, payload).unwrap();
        let got = read_frame(&mut buf.as_slice()).unwrap();
        assert_eq!(got, payload);

        let oversized = ((MAX_PACKET as u32) + 1).to_le_bytes();
        let err = read_frame(&mut oversized.as_slice()).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
    }

    #[test]
    fn snapshot_encode_decode_preserves_fields_and_sanitizes_delimiters() {
        let mut snap = AppSnapshot {
            desired_active: Some(true),
            override_mode: OverrideMode::ForceOn,
            updated_ts: 1_700_000_000,
            pending: Some(PendingTransition {
                target_active: false,
                remaining_secs: 1.25,
                progress: 0.5,
            }),
            ..AppSnapshot::default()
        };
        snap.sensor.active_source = "Direct HID";
        snap.sensor.hid_connected = true;
        snap.sensor.hid_streaming = true;
        snap.sensor.hid_worn = Some(true);
        snap.sensor.raw_prox = 4200;
        snap.sensor.avg_prox = 4150;
        snap.sensor.mainboard_c = Some(62.5);
        snap.sensor.disp_left_c = None;
        snap.sensor.hmd_model = "Bigscreen\tBeyond\n2e".into();
        snap.sensor.history = vec![100, 200, 4200];
        snap.logs.push(LogEntry {
            ts: 123,
            level: 0,
            message: "ok\ttested\nline".into(),
        });
        let cfg = Settings {
            custom_threshold: 2400,
            ..Settings::default()
        };
        let encoded = encode_snapshot(&snap, &cfg, true);
        let (decoded, decoded_cfg, sc) = decode_snapshot(&encoded);
        assert!(sc);
        assert_eq!(decoded.desired_active, Some(true));
        assert_eq!(decoded.override_mode, OverrideMode::ForceOn);
        assert_eq!(decoded.sensor.active_source, "Direct HID");
        assert_eq!(decoded.sensor.raw_prox, 4200);
        assert_eq!(decoded.sensor.mainboard_c, Some(62.5));
        assert_eq!(decoded.sensor.disp_left_c, None);
        assert_eq!(decoded.sensor.hmd_model, "Bigscreen Beyond 2e");
        assert_eq!(decoded.sensor.history, vec![100, 200, 4200]);
        assert!(!decoded.pending.unwrap().target_active);
        assert_eq!(decoded.logs[0].message, "ok tested line");
        assert_eq!(decoded_cfg.unwrap().custom_threshold, 2400);
    }

    #[test]
    fn decode_helpers_handle_edge_values() {
        assert_eq!(decode_opt_bool("-1"), None);
        assert_eq!(decode_opt_bool("0"), Some(false));
        assert_eq!(decode_opt_bool("1"), Some(true));
        assert_eq!(decode_opt_bool("bad"), None);
        assert_eq!(decode_opt_f32("-"), None);
        assert_eq!(decode_opt_f32("NaN"), None);
        assert_eq!(decode_opt_f32("inf"), None);
        assert_eq!(decode_opt_f32("42.5"), Some(42.5));
        assert_eq!(encode_opt_f32(Some(f32::NAN)), "-");
    }
}
