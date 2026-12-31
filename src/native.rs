//! Frameless Win32 Liquid Glass window host adapter powered by `liquid-glass-win`.

use std::ops::{Deref, DerefMut};

pub use liquid_glass_win::window::{InputState, Key, WindowConfig, WindowSurface};

pub const LOGICAL_W: f32 = 1040.0;
pub const LOGICAL_H: f32 = 680.0;
pub const TITLE: &str = "Beyond Audio";
const CLASS_NAME: &str = "Nyades.BeyondAudio.Liquid";

pub struct Surface(pub WindowSurface);

impl Surface {
    pub fn new(ui_scale: u16) -> Result<Self, String> {
        let mut cfg = WindowConfig::fixed(TITLE, CLASS_NAME, LOGICAL_W, LOGICAL_H);
        cfg.ui_scale_pct = ui_scale.clamp(75, 150);
        cfg.header_h = crate::ui::HEADER_H;
        cfg.icon_resource_id = Some(1);
        cfg.shader_cache_dir = crate::config::data_dir().ok().map(|d| d.join("shaders"));
        WindowSurface::new(cfg)
            .map(Self)
            .map_err(|e| e.to_string())
    }
}

impl Deref for Surface {
    type Target = WindowSurface;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl DerefMut for Surface {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}
