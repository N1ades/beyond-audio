//! Instant (`< 25 ms`) Apple Liquid Glass 2026 system tray right-click menu (`--menu-child`),
//! powered by `liquid_glass_win::popup`.

use crate::config::OverrideMode;
use crate::startup;
use crate::theme::{self, Theme};
use liquid_glass_win::popup::{PopupIcon, PopupItem, PopupSpec, RowTone, run_popup};
use std::io::{Read, Write};

pub const WIDTH: u32 = 276;
pub const HEIGHT: u32 = 282;
pub const TITLE: &str = "Beyond Audio — Tray";
pub const STARTUP_CHANGED: u8 = b'S';

const CLASS_NAME: &str = "Nyades.BeyondAudio.TrayMenu";
const TOGGLE_STARTUP_ID: i32 = 100;

#[repr(i32)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Dismiss = 0,
    Open = 10,
    Quit = 11,
    ModeAuto = 12,
    ModeForceOn = 13,
    ModeForceOff = 14,
}

impl Action {
    fn from_code(code: i32) -> Self {
        match code {
            10 => Self::Open,
            11 => Self::Quit,
            12 => Self::ModeAuto,
            13 => Self::ModeForceOn,
            14 => Self::ModeForceOff,
            _ => Self::Dismiss,
        }
    }
}

pub fn build_spec(
    theme: Theme,
    override_mode: OverrideMode,
    badge: &str,
    startup_on: bool,
) -> PopupSpec {
    let dark = theme::is_dark(theme.resolved_colors()[0]);
    let ok_col = if dark { 0x34_d399 } else { 0x0f_9d58 };
    let warn_col = if dark { 0xfb_bf24 } else { 0xb4_5309 };

    let is_auto = override_mode == OverrideMode::Auto;
    let is_on = override_mode == OverrideMode::ForceOn;
    let is_off = override_mode == OverrideMode::ForceOff;

    PopupSpec {
        class_name: CLASS_NAME.to_owned(),
        title: TITLE.to_owned(),
        heading: "Beyond Audio".to_owned(),
        badge: if badge.is_empty() {
            "Ready".to_owned()
        } else {
            badge.to_owned()
        },
        width_dip: WIDTH,
        theme,
        items: vec![
            PopupItem::ActionRow {
                id: Action::Open as i32,
                label: "Open Beyond Audio".to_owned(),
                right_label: None,
                icon: PopupIcon::Window,
                tone: RowTone::Normal,
            },
            PopupItem::Separator,
            PopupItem::ActionRow {
                id: Action::ModeAuto as i32,
                label: "Auto (Proximity Sensor)".to_owned(),
                right_label: is_auto.then(|| "ACTIVE".to_owned()),
                icon: PopupIcon::StatusDot {
                    rgb: ok_col,
                    filled: is_auto,
                },
                tone: if is_auto {
                    RowTone::Highlight
                } else {
                    RowTone::Normal
                },
            },
            PopupItem::ActionRow {
                id: Action::ModeForceOn as i32,
                label: "Force Audio On".to_owned(),
                right_label: is_on.then(|| "ACTIVE".to_owned()),
                icon: PopupIcon::StatusDot {
                    rgb: warn_col,
                    filled: is_on,
                },
                tone: if is_on {
                    RowTone::Highlight
                } else {
                    RowTone::Normal
                },
            },
            PopupItem::ActionRow {
                id: Action::ModeForceOff as i32,
                label: "Force Audio Off".to_owned(),
                right_label: is_off.then(|| "ACTIVE".to_owned()),
                icon: PopupIcon::StatusDot {
                    rgb: warn_col,
                    filled: is_off,
                },
                tone: if is_off {
                    RowTone::Highlight
                } else {
                    RowTone::Normal
                },
            },
            PopupItem::Separator,
            PopupItem::ToggleRow {
                id: TOGGLE_STARTUP_ID,
                label: "Start with Windows".to_owned(),
                icon: PopupIcon::Bolt,
                checked: startup_on,
                keep_open: true,
            },
            PopupItem::ActionRow {
                id: Action::Quit as i32,
                label: "Quit Beyond Audio".to_owned(),
                right_label: None,
                icon: PopupIcon::Quit,
                tone: RowTone::Danger,
            },
        ],
    }
}

pub fn run_child() -> Result<Action, String> {
    let mut words = [[0u8; 4]; 6];
    std::io::stdin()
        .read_exact(words.as_flattened_mut())
        .map_err(|e| e.to_string())?;
    let [pid, x, y, dpi, override_u32, badge_len] = words.map(u32::from_le_bytes);
    let mut badge_buf = vec![0u8; (badge_len as usize).min(64)];
    if !badge_buf.is_empty() {
        std::io::stdin()
            .read_exact(&mut badge_buf)
            .map_err(|e| e.to_string())?;
    }
    let badge = String::from_utf8(badge_buf).unwrap_or_default();
    let parent = startup::ProcessWatch::for_pid(pid).map_err(|e| e.to_string())?;
    let settings = crate::config::Settings::load();
    let startup_on = startup::status().unwrap_or(false);
    let spec = build_spec(
        settings.theme,
        OverrideMode::from_u8(override_u32 as u8),
        &badge,
        startup_on,
    );
    let scale = dpi.clamp(48, 384) as f32 / 96.0;
    let code = run_popup(
        spec,
        [x as i32, y as i32],
        scale,
        || parent.exited(),
        |id, next_checked| {
            if id != TOGGLE_STARTUP_ID {
                return false;
            }
            let res = if next_checked {
                startup::register()
            } else {
                startup::unregister()
            };
            if res.is_ok() {
                let _ = std::io::stdout().write_all(&[STARTUP_CHANGED]);
                let _ = std::io::stdout().flush();
                true
            } else {
                false
            }
        },
    )
    .map_err(|e| e.to_string())?;
    Ok(Action::from_code(code.unwrap_or(0)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn popup_height_matches_constant() {
        let spec = build_spec(Theme::default(), OverrideMode::Auto, "Worn · 8,190", true);
        assert_eq!(spec.logical_height(), HEIGHT);
    }
}
