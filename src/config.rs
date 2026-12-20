//! Atomic JSON settings persistence for Beyond Audio (`%LOCALAPPDATA%\Beyond Audio\settings.json`).

use crate::json::Json;
use crate::theme::{self, COLOR_SLOT_COUNT, Theme};
use std::path::PathBuf;

pub const UI_SCALE_STOPS: [u16; 7] = [75, 85, 95, 100, 110, 125, 150];

pub fn clamp_ui_scale(scale: u16) -> u16 {
    scale.clamp(UI_SCALE_STOPS[0], UI_SCALE_STOPS[UI_SCALE_STOPS.len() - 1])
}

pub fn step_ui_scale(current: u16, dir: i32) -> u16 {
    let cur = clamp_ui_scale(current);
    let idx = UI_SCALE_STOPS
        .iter()
        .enumerate()
        .min_by_key(|(_, s)| (**s as i32 - cur as i32).abs())
        .map(|(i, _)| i)
        .unwrap_or(3);
    let next = (idx as i32 + dir.signum()).clamp(0, (UI_SCALE_STOPS.len() - 1) as i32) as usize;
    UI_SCALE_STOPS[next]
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum SensorSource {
    Auto = 0,
    DirectHid = 1,
    OpenVr = 2,
}

impl SensorSource {
    pub fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::DirectHid,
            2 => Self::OpenVr,
            _ => Self::Auto,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "Auto (HID + SteamVR)",
            Self::DirectHid => "Direct HID",
            Self::OpenVr => "SteamVR",
        }
    }
    pub fn short_label(self) -> &'static str {
        match self {
            Self::Auto => "Auto",
            Self::DirectHid => "HID",
            Self::OpenVr => "SteamVR",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum ThresholdMode {
    Factory = 0,
    Custom = 1,
}

impl ThresholdMode {
    pub fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::Custom,
            _ => Self::Factory,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum AudioAction {
    Mute = 0,
    SwitchDefault = 1,
    DisableDevice = 2,
}

impl AudioAction {
    pub fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::SwitchDefault,
            2 => Self::DisableDevice,
            _ => Self::Mute,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Mute => "Mute / Unmute",
            Self::SwitchDefault => "Switch Default",
            Self::DisableDevice => "Hide / Disable Device",
        }
    }
    pub fn short_label(self) -> &'static str {
        match self {
            Self::Mute => "Mute",
            Self::SwitchDefault => "Switch",
            Self::DisableDevice => "Hidden",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum OverrideMode {
    Auto = 0,
    ForceOn = 1,
    ForceOff = 2,
    Paused = 3,
}

impl OverrideMode {
    pub fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::ForceOn,
            2 => Self::ForceOff,
            3 => Self::Paused,
            _ => Self::Auto,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "Auto",
            Self::ForceOn => "Force On",
            Self::ForceOff => "Force Off",
            Self::Paused => "Paused",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum DisconnectBehavior {
    TreatOffHead = 0,
    LeaveUnchanged = 1,
}

impl DisconnectBehavior {
    pub fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::LeaveUnchanged,
            _ => Self::TreatOffHead,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChannelConfig {
    pub enabled: bool,
    pub action: AudioAction,
    /// Empty string means auto-detect Bigscreen Beyond audio endpoint.
    pub target_id: String,
    /// Empty string means auto-remember previous default device when switching.
    pub fallback_id: String,
    pub also_mute_on_switch: bool,
    pub include_comms_role: bool,
    /// In `DisableDevice` mode, automatically make the headset the Windows default when worn.
    pub set_default_on_enable: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Settings {
    pub theme: Theme,
    pub ui_scale: u16,

    // Proximity sensor
    pub sensor_source: SensorSource,
    pub threshold_mode: ThresholdMode,
    pub sensitivity_offset: i32,
    pub custom_threshold: u16,
    pub hysteresis: u16,
    pub moving_avg_samples: u8,
    pub treat_timeout_as_worn: bool,
    pub disconnect_behavior: DisconnectBehavior,

    // Timing & override
    pub put_on_delay_ms: u32,
    pub take_off_delay_ms: u32,
    pub override_mode: OverrideMode,
    pub fade_ms: u16,

    // Audio channels
    pub output: ChannelConfig,
    pub input: ChannelConfig,

    // Lifecycle
    pub restore_on_exit: bool,
    pub start_minimized: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            theme: Theme::default(),
            ui_scale: 100,
            sensor_source: SensorSource::Auto,
            threshold_mode: ThresholdMode::Factory,
            sensitivity_offset: 0,
            custom_threshold: 1500,
            hysteresis: 100,
            moving_avg_samples: 3,
            treat_timeout_as_worn: false,
            disconnect_behavior: DisconnectBehavior::TreatOffHead,
            put_on_delay_ms: 0,
            take_off_delay_ms: 2000,
            override_mode: OverrideMode::Auto,
            fade_ms: 180,
            output: ChannelConfig {
                enabled: true,
                action: AudioAction::DisableDevice,
                target_id: String::new(),
                fallback_id: String::new(),
                also_mute_on_switch: true,
                include_comms_role: true,
                set_default_on_enable: true,
            },
            input: ChannelConfig {
                enabled: false,
                action: AudioAction::DisableDevice,
                target_id: String::new(),
                fallback_id: String::new(),
                also_mute_on_switch: true,
                include_comms_role: true,
                set_default_on_enable: true,
            },
            restore_on_exit: true,
            start_minimized: false,
        }
    }
}

pub fn data_dir() -> Result<PathBuf, String> {
    if let Ok(local) = std::env::var("LOCALAPPDATA")
        && !local.trim().is_empty()
    {
        return Ok(PathBuf::from(local).join("Beyond Audio"));
    }
    if let Ok(profile) = std::env::var("USERPROFILE")
        && !profile.trim().is_empty()
    {
        return Ok(PathBuf::from(profile)
            .join("AppData")
            .join("Local")
            .join("Beyond Audio"));
    }
    Err("Could not determine LOCALAPPDATA directory".into())
}

pub fn settings_path() -> Result<PathBuf, String> {
    Ok(data_dir()?.join("settings.json"))
}

pub fn write_atomic(path: &std::path::Path, body: &str) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let tmp = path.with_extension(format!("json.{}.tmp", std::process::id()));
    std::fs::write(&tmp, body).map_err(|e| e.to_string())?;
    if let Err(e) = std::fs::rename(&tmp, path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e.to_string());
    }
    Ok(())
}

fn json_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push(' '),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

impl Settings {
    pub fn load() -> Self {
        let Ok(path) = settings_path() else {
            return Self::default();
        };
        let Ok(raw) = std::fs::read_to_string(path) else {
            return Self::default();
        };
        Self::from_json(&raw)
    }

    pub fn save(&self) -> Result<(), String> {
        let path = settings_path()?;
        write_atomic(&path, &self.to_json())
    }

    pub fn to_json(&self) -> String {
        let t = self.theme;
        let ch_json = |c: &ChannelConfig| {
            format!(
                concat!(
                    "{{",
                    "\"enabled\":{},",
                    "\"action\":{},",
                    "\"target_id\":{},",
                    "\"fallback_id\":{},",
                    "\"also_mute_on_switch\":{},",
                    "\"include_comms_role\":{},",
                    "\"set_default_on_enable\":{}",
                    "}}"
                ),
                c.enabled,
                c.action as u8,
                json_escape(&c.target_id),
                json_escape(&c.fallback_id),
                c.also_mute_on_switch,
                c.include_comms_role,
                c.set_default_on_enable,
            )
        };
        format!(
            concat!(
                "{{\n",
                "  \"version\": 1,\n",
                "  \"ui_scale\": {},\n",
                "  \"theme\": {{\n",
                "    \"index\": {},\n",
                "    \"hue_shift\": {},\n",
                "    \"background_opacity\": {},\n",
                "    \"background_blur\": {},\n",
                "    \"glass_refraction\": {},\n",
                "    \"glass_dispersion\": {},\n",
                "    \"glass_depth\": {},\n",
                "    \"live_desktop_refraction\": {},\n",
                "    \"reduce_motion\": {},\n",
                "    \"reduce_transparency\": {},\n",
                "    \"custom\": [{}, {}, {}, {}],\n",
                "    \"custom_ext\": [{}, {}, {}, {}],\n",
                "    \"custom_ext_mask\": {}\n",
                "  }},\n",
                "  \"sensor\": {{\n",
                "    \"source\": {},\n",
                "    \"threshold_mode\": {},\n",
                "    \"sensitivity_offset\": {},\n",
                "    \"custom_threshold\": {},\n",
                "    \"hysteresis\": {},\n",
                "    \"moving_avg_samples\": {},\n",
                "    \"treat_timeout_as_worn\": {},\n",
                "    \"disconnect_behavior\": {}\n",
                "  }},\n",
                "  \"timing\": {{\n",
                "    \"put_on_delay_ms\": {},\n",
                "    \"take_off_delay_ms\": {},\n",
                "    \"override_mode\": {},\n",
                "    \"fade_ms\": {}\n",
                "  }},\n",
                "  \"output\": {},\n",
                "  \"input\": {},\n",
                "  \"restore_on_exit\": {},\n",
                "  \"start_minimized\": {}\n",
                "}}\n"
            ),
            clamp_ui_scale(self.ui_scale),
            t.index,
            t.hue_shift.clamp(-180, 180),
            t.background_opacity.min(100),
            t.background_blur.min(100),
            t.glass_refraction.min(100),
            t.glass_dispersion.min(100),
            t.glass_depth.min(100),
            t.live_desktop_refraction,
            t.reduce_motion,
            t.reduce_transparency,
            t.custom[0],
            t.custom[1],
            t.custom[2],
            t.custom[3],
            t.custom_ext[0],
            t.custom_ext[1],
            t.custom_ext[2],
            t.custom_ext[3],
            t.custom_ext_mask,
            self.sensor_source as u8,
            self.threshold_mode as u8,
            self.sensitivity_offset.clamp(-2500, 2500),
            self.custom_threshold.clamp(200, 15000),
            self.hysteresis.clamp(25, 1000),
            self.moving_avg_samples.clamp(1, 10),
            self.treat_timeout_as_worn,
            self.disconnect_behavior as u8,
            self.put_on_delay_ms.min(5000),
            self.take_off_delay_ms.min(30000),
            self.override_mode as u8,
            self.fade_ms.min(1000),
            ch_json(&self.output),
            ch_json(&self.input),
            self.restore_on_exit,
            self.start_minimized,
        )
    }

    pub fn from_json(raw: &str) -> Self {
        let mut s = Self::default();
        let Ok(root) = Json::parse(raw.trim_start_matches('\u{feff}')) else {
            return s;
        };
        if let Some(v) = root.get("ui_scale").and_then(Json::as_u64) {
            s.ui_scale = clamp_ui_scale(v.min(u16::MAX as u64) as u16);
        }
        if let Some(t) = root.get("theme") {
            if let Some(v) = t.get("index").and_then(Json::as_u64) {
                s.theme.index = v.min(6) as u8;
            }
            if let Some(v) = t.get("hue_shift").and_then(Json::as_f64)
                && v.is_finite()
            {
                s.theme.hue_shift = (v.round() as i32).clamp(-180, 180) as i16;
            }
            if let Some(v) = t.get("background_opacity").and_then(Json::as_u64) {
                s.theme.background_opacity = v.min(100) as u8;
            }
            if let Some(v) = t.get("background_blur").and_then(Json::as_u64) {
                s.theme.background_blur = v.min(100) as u8;
            }
            if let Some(v) = t.get("glass_refraction").and_then(Json::as_u64) {
                s.theme.glass_refraction = v.min(100) as u8;
            }
            if let Some(v) = t.get("glass_dispersion").and_then(Json::as_u64) {
                s.theme.glass_dispersion = v.min(100) as u8;
            }
            if let Some(v) = t.get("glass_depth").and_then(Json::as_u64) {
                s.theme.glass_depth = v.min(100) as u8;
            }
            if let Some(v) = t.get("live_desktop_refraction").and_then(Json::as_bool) {
                s.theme.live_desktop_refraction = v;
            }
            if let Some(v) = t.get("reduce_motion").and_then(Json::as_bool) {
                s.theme.reduce_motion = v;
            }
            if let Some(v) = t.get("reduce_transparency").and_then(Json::as_bool) {
                s.theme.reduce_transparency = v;
            }
            if let Some(arr) = t.get("custom").and_then(Json::as_array)
                && arr.len() >= 4
            {
                for (dst, item) in s.theme.custom.iter_mut().zip(arr.iter()) {
                    if let Some(c) = item.as_u64() {
                        *dst = (c as u32) & 0x00ff_ffff;
                    }
                }
            }
            if let Some(arr) = t.get("custom_ext").and_then(Json::as_array)
                && arr.len() >= 4
            {
                for (dst, item) in s.theme.custom_ext.iter_mut().zip(arr.iter()) {
                    if let Some(c) = item.as_u64() {
                        *dst = (c as u32) & 0x00ff_ffff;
                    }
                }
            }
            if let Some(v) = t.get("custom_ext_mask").and_then(Json::as_u64) {
                s.theme.custom_ext_mask = (v as u8) & ((1 << (COLOR_SLOT_COUNT - 4)) - 1);
            } else {
                s.theme.custom_ext = theme::derive_ext(s.theme.custom, 0xff_9f5a);
            }
        }
        if let Some(se) = root.get("sensor") {
            if let Some(v) = se.get("source").and_then(Json::as_u64) {
                s.sensor_source = SensorSource::from_u8(v.min(u8::MAX as u64) as u8);
            }
            if let Some(v) = se.get("threshold_mode").and_then(Json::as_u64) {
                s.threshold_mode = ThresholdMode::from_u8(v.min(u8::MAX as u64) as u8);
            }
            if let Some(v) = se.get("sensitivity_offset").and_then(Json::as_f64)
                && v.is_finite()
            {
                s.sensitivity_offset = (v.round() as i32).clamp(-2500, 2500);
            }
            if let Some(v) = se.get("custom_threshold").and_then(Json::as_u64) {
                s.custom_threshold = v.clamp(200, 15000) as u16;
            }
            if let Some(v) = se.get("hysteresis").and_then(Json::as_u64) {
                s.hysteresis = v.clamp(25, 1000) as u16;
            }
            if let Some(v) = se.get("moving_avg_samples").and_then(Json::as_u64) {
                s.moving_avg_samples = v.clamp(1, 10) as u8;
            }
            if let Some(v) = se.get("treat_timeout_as_worn").and_then(Json::as_bool) {
                s.treat_timeout_as_worn = v;
            }
            if let Some(v) = se.get("disconnect_behavior").and_then(Json::as_u64) {
                s.disconnect_behavior = DisconnectBehavior::from_u8(v.min(u8::MAX as u64) as u8);
            }
        }
        if let Some(tm) = root.get("timing") {
            if let Some(v) = tm.get("put_on_delay_ms").and_then(Json::as_u64) {
                s.put_on_delay_ms = v.min(5000) as u32;
            }
            if let Some(v) = tm.get("take_off_delay_ms").and_then(Json::as_u64) {
                s.take_off_delay_ms = v.min(30000) as u32;
            }
            if let Some(v) = tm.get("override_mode").and_then(Json::as_u64) {
                s.override_mode = OverrideMode::from_u8(v.min(u8::MAX as u64) as u8);
            }
            if let Some(v) = tm.get("fade_ms").and_then(Json::as_u64) {
                s.fade_ms = v.min(1000) as u16;
            }
        }
        let parse_ch = |obj: &Json, dst: &mut ChannelConfig| {
            if let Some(v) = obj.get("enabled").and_then(Json::as_bool) {
                dst.enabled = v;
            }
            if let Some(v) = obj.get("action").and_then(Json::as_u64) {
                dst.action = AudioAction::from_u8(v.min(u8::MAX as u64) as u8);
            }
            if let Some(v) = obj.get("target_id").and_then(Json::as_str) {
                dst.target_id = v.to_owned();
            }
            if let Some(v) = obj.get("fallback_id").and_then(Json::as_str) {
                dst.fallback_id = v.to_owned();
            }
            if let Some(v) = obj.get("also_mute_on_switch").and_then(Json::as_bool) {
                dst.also_mute_on_switch = v;
            }
            if let Some(v) = obj.get("include_comms_role").and_then(Json::as_bool) {
                dst.include_comms_role = v;
            }
            if let Some(v) = obj.get("set_default_on_enable").and_then(Json::as_bool) {
                dst.set_default_on_enable = v;
            }
        };
        if let Some(o) = root.get("output") {
            parse_ch(o, &mut s.output);
        }
        if let Some(i) = root.get("input") {
            parse_ch(i, &mut s.input);
        }
        if let Some(v) = root.get("restore_on_exit").and_then(Json::as_bool) {
            s.restore_on_exit = v;
        }
        if let Some(v) = root.get("start_minimized").and_then(Json::as_bool) {
            s.start_minimized = v;
        }
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_round_trip_preserves_all_fields() {
        let mut s = Settings {
            ui_scale: 125,
            sensor_source: SensorSource::DirectHid,
            threshold_mode: ThresholdMode::Custom,
            sensitivity_offset: -320,
            custom_threshold: 3100,
            hysteresis: 175,
            moving_avg_samples: 5,
            put_on_delay_ms: 250,
            take_off_delay_ms: 4500,
            override_mode: OverrideMode::ForceOn,
            fade_ms: 320,
            restore_on_exit: false,
            start_minimized: true,
            ..Settings::default()
        };
        s.theme.index = 2;
        s.theme.hue_shift = -45;
        s.theme.reduce_transparency = true;
        s.output.action = AudioAction::SwitchDefault;
        s.output.target_id = "{0.0.0.00000000}.{abc}".into();
        s.output.fallback_id = "{0.0.0.00000000}.{def}".into();
        s.output.set_default_on_enable = false;
        s.input.enabled = true;
        s.input.action = AudioAction::DisableDevice;
        s.input.set_default_on_enable = true;

        let encoded = s.to_json();
        let decoded = Settings::from_json(&encoded);
        assert_eq!(s, decoded);
    }

    #[test]
    fn malformed_json_falls_back_safely() {
        let s = Settings::from_json("{not valid json");
        assert_eq!(s, Settings::default());
    }

    #[test]
    fn oversized_numbers_clamp_without_truncating_or_wrapping() {
        let raw = r#"{
            "ui_scale": 70000,
            "theme": {
                "index": 258,
                "hue_shift": 9999,
                "background_opacity": 300,
                "background_blur": 999,
                "glass_refraction": 500,
                "glass_dispersion": 500,
                "glass_depth": 500
            },
            "sensor": {
                "source": 257,
                "threshold_mode": 257,
                "sensitivity_offset": -99999,
                "custom_threshold": 70000,
                "hysteresis": 70000,
                "moving_avg_samples": 257,
                "disconnect_behavior": 257
            },
            "timing": {
                "put_on_delay_ms": 5000000000,
                "take_off_delay_ms": 5000000000,
                "override_mode": 257,
                "fade_ms": 70000
            },
            "output": { "action": 257 }
        }"#;
        let s = Settings::from_json(raw);
        assert_eq!(s.ui_scale, 150);
        assert_eq!(s.theme.index, 6);
        assert_eq!(s.theme.hue_shift, 180);
        assert_eq!(s.theme.background_opacity, 100);
        assert_eq!(s.theme.background_blur, 100);
        assert_eq!(s.theme.glass_refraction, 100);
        assert_eq!(s.theme.glass_dispersion, 100);
        assert_eq!(s.theme.glass_depth, 100);
        assert_eq!(s.sensor_source, SensorSource::Auto);
        assert_eq!(s.threshold_mode, ThresholdMode::Factory);
        assert_eq!(s.sensitivity_offset, -2500);
        assert_eq!(s.custom_threshold, 15000);
        assert_eq!(s.hysteresis, 1000);
        assert_eq!(s.moving_avg_samples, 10);
        assert_eq!(s.disconnect_behavior, DisconnectBehavior::TreatOffHead);
        assert_eq!(s.put_on_delay_ms, 5000);
        assert_eq!(s.take_off_delay_ms, 30000);
        assert_eq!(s.override_mode, OverrideMode::Auto);
        assert_eq!(s.fade_ms, 1000);
        assert_eq!(s.output.action, AudioAction::Mute);
    }

    #[test]
    fn bom_prefixed_json_and_ui_scale_steps_work() {
        let mut s = Settings::default();
        s.output.target_id = "dev\"\\line\nend".into();
        let raw = format!("\u{feff}{}", s.to_json());
        assert_eq!(Settings::from_json(&raw).output.target_id, s.output.target_id);
        assert_eq!(step_ui_scale(100, 1), 110);
        assert_eq!(step_ui_scale(150, 1), 150);
        assert_eq!(step_ui_scale(75, -1), 75);
        assert_eq!(step_ui_scale(100, -1), 95);
    }
}
