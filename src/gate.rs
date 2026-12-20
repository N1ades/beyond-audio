//! Asymmetric debounce & override state machine for headset audio gating.

use crate::config::{DisconnectBehavior, OverrideMode, Settings};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PendingTransition {
    pub target_active: bool,
    pub remaining_secs: f32,
    pub progress: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GateTick {
    /// Effective desired headset audio state (`Some(true)` = allow audio, `Some(false)` = gate audio,
    /// `None` = paused / leave Windows audio untouched).
    pub desired_active: Option<bool>,
    /// True only on the tick where `desired_active` transitions to a new `Some(bool)` state.
    pub changed: bool,
    /// Live debounce countdown if a sensor change is waiting out its grace delay.
    pub pending: Option<PendingTransition>,
}

pub struct GateController {
    committed_active: Option<bool>,
    pending_target: Option<bool>,
    pending_since: Option<Instant>,
    pending_total: Duration,
}

impl GateController {
    pub fn new() -> Self {
        Self {
            committed_active: None,
            pending_target: None,
            pending_since: None,
            pending_total: Duration::ZERO,
        }
    }

    pub fn committed_active(&self) -> Option<bool> {
        self.committed_active
    }

    /// Forces the next tick to re-emit `changed = true` (e.g. after user edits action mode or target device).
    pub fn invalidate(&mut self) {
        self.committed_active = None;
    }

    pub fn update(
        &mut self,
        sensor_worn: Option<bool>,
        settings: &Settings,
        now: Instant,
    ) -> GateTick {
        match settings.override_mode {
            OverrideMode::Paused => {
                self.pending_target = None;
                self.pending_since = None;
                return GateTick {
                    desired_active: None,
                    changed: false,
                    pending: None,
                };
            }
            OverrideMode::ForceOn => {
                self.pending_target = None;
                self.pending_since = None;
                let changed = self.committed_active != Some(true);
                self.committed_active = Some(true);
                return GateTick {
                    desired_active: Some(true),
                    changed,
                    pending: None,
                };
            }
            OverrideMode::ForceOff => {
                self.pending_target = None;
                self.pending_since = None;
                let changed = self.committed_active != Some(false);
                self.committed_active = Some(false);
                return GateTick {
                    desired_active: Some(false),
                    changed,
                    pending: None,
                };
            }
            OverrideMode::Auto => {}
        }

        let raw_target = match sensor_worn {
            Some(worn) => Some(worn),
            None => match settings.disconnect_behavior {
                DisconnectBehavior::TreatOffHead => Some(false),
                DisconnectBehavior::LeaveUnchanged => None,
            },
        };

        let Some(target) = raw_target else {
            self.pending_target = None;
            self.pending_since = None;
            return GateTick {
                desired_active: self.committed_active,
                changed: false,
                pending: None,
            };
        };

        // First observation commits immediately so startup matches physical state right away.
        if self.committed_active.is_none() {
            self.committed_active = Some(target);
            self.pending_target = None;
            self.pending_since = None;
            return GateTick {
                desired_active: Some(target),
                changed: true,
                pending: None,
            };
        }

        if self.committed_active == Some(target) {
            self.pending_target = None;
            self.pending_since = None;
            return GateTick {
                desired_active: Some(target),
                changed: false,
                pending: None,
            };
        }

        let delay = if target {
            Duration::from_millis(settings.put_on_delay_ms as u64)
        } else {
            Duration::from_millis(settings.take_off_delay_ms as u64)
        };

        if delay.is_zero() {
            self.committed_active = Some(target);
            self.pending_target = None;
            self.pending_since = None;
            return GateTick {
                desired_active: Some(target),
                changed: true,
                pending: None,
            };
        }

        if self.pending_target != Some(target) {
            self.pending_target = Some(target);
            self.pending_since = Some(now);
            self.pending_total = delay;
        }

        let since = self.pending_since.unwrap_or(now);
        let elapsed = now.saturating_duration_since(since);
        if elapsed >= delay {
            self.committed_active = Some(target);
            self.pending_target = None;
            self.pending_since = None;
            GateTick {
                desired_active: Some(target),
                changed: true,
                pending: None,
            }
        } else {
            let rem = delay.saturating_sub(elapsed).as_secs_f32();
            let prog = (elapsed.as_secs_f32() / delay.as_secs_f32().max(0.001)).clamp(0.0, 1.0);
            GateTick {
                desired_active: self.committed_active,
                changed: false,
                pending: Some(PendingTransition {
                    target_active: target,
                    remaining_secs: rem,
                    progress: prog,
                }),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn asymmetric_debounce_cancels_brief_headset_lift() {
        let mut gate = GateController::new();
        let s = Settings {
            put_on_delay_ms: 0,
            take_off_delay_ms: 2000,
            ..Settings::default()
        };
        let t0 = Instant::now();

        // Initial worn state commits immediately
        let r0 = gate.update(Some(true), &s, t0);
        assert_eq!(r0.desired_active, Some(true));
        assert!(r0.changed);

        // Take off headset -> enters 2.0s grace period
        let r1 = gate.update(Some(false), &s, t0 + Duration::from_millis(100));
        assert_eq!(r1.desired_active, Some(true));
        assert!(!r1.changed);
        assert!(r1.pending.is_some());

        // Still off at 1.5s -> still waiting
        let r2 = gate.update(Some(false), &s, t0 + Duration::from_millis(1600));
        assert_eq!(r2.desired_active, Some(true));
        assert!(!r2.changed);
        assert!(r2.pending.unwrap().remaining_secs > 0.4);

        // User puts headset back on before 2.0s -> cancels countdown!
        let r3 = gate.update(Some(true), &s, t0 + Duration::from_millis(1800));
        assert_eq!(r3.desired_active, Some(true));
        assert!(!r3.changed);
        assert!(r3.pending.is_none());

        // Take off again and wait full 2.1s -> commits Off-Head!
        let _ = gate.update(Some(false), &s, t0 + Duration::from_millis(3000));
        let r4 = gate.update(Some(false), &s, t0 + Duration::from_millis(5100));
        assert_eq!(r4.desired_active, Some(false));
        assert!(r4.changed);
        assert!(r4.pending.is_none());

        // Put headset back on -> instant (0ms put_on_delay_ms)!
        let r5 = gate.update(Some(true), &s, t0 + Duration::from_millis(5200));
        assert_eq!(r5.desired_active, Some(true));
        assert!(r5.changed);
    }

    #[test]
    fn override_modes_bypass_sensor_and_debounce() {
        let mut gate = GateController::new();
        let mut s = Settings::default();
        let t0 = Instant::now();
        let _ = gate.update(Some(false), &s, t0);
        assert_eq!(gate.committed_active(), Some(false));

        s.override_mode = OverrideMode::ForceOn;
        let r = gate.update(Some(false), &s, t0 + Duration::from_millis(50));
        assert_eq!(r.desired_active, Some(true));
        assert!(r.changed);

        s.override_mode = OverrideMode::Paused;
        let r2 = gate.update(Some(false), &s, t0 + Duration::from_millis(100));
        assert_eq!(r2.desired_active, None);
        assert!(!r2.changed);
    }

    #[test]
    fn disconnect_behavior_and_invalidate_work_as_configured() {
        let mut gate = GateController::new();
        let mut s = Settings {
            take_off_delay_ms: 0,
            ..Settings::default()
        };
        let t0 = Instant::now();

        let _ = gate.update(Some(true), &s, t0);
        s.disconnect_behavior = DisconnectBehavior::LeaveUnchanged;
        let hold = gate.update(None, &s, t0 + Duration::from_millis(50));
        assert_eq!(hold.desired_active, Some(true));
        assert!(!hold.changed);

        s.disconnect_behavior = DisconnectBehavior::TreatOffHead;
        let gate_off = gate.update(None, &s, t0 + Duration::from_millis(100));
        assert_eq!(gate_off.desired_active, Some(false));
        assert!(gate_off.changed);

        gate.invalidate();
        let re_emit = gate.update(Some(false), &s, t0 + Duration::from_millis(150));
        assert_eq!(re_emit.desired_active, Some(false));
        assert!(re_emit.changed);
    }
}
