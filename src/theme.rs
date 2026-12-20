//! Nyades Pulse Liquid Glass theme system: 6 curated presets + Custom,
//! Accent Hue Shift (decorative only, never alters semantic statuses),
//! Background opacity & blur controls, Reduce Transparency & Reduce Motion,
//! and WCAG 2.1 contrast legibility helpers.

pub const NAMES: [&str; 7] = [
    "Dark", "Light", "Violet", "Rose", "Ocean", "Forest", "Custom",
];

pub const PRESETS: [[u32; 4]; 6] = [
    [0x08_080a, 0x18_181c, 0xf6_f6f8, 0x78_b7ff], // Dark · obsidian glass, cool action blue
    [0xfa_fafd, 0xff_ffff, 0x18_1920, 0x06_63cd], // Light · porcelain glass, deep sapphire
    [0x14_0e21, 0x21_172f, 0xf2_eaff, 0xb8_9aff], // Violet
    [0x21_1018, 0x32_1a26, 0xff_eaf2, 0xff_9ac4], // Rose
    [0x0b_1724, 0x14_283b, 0xe6_f4ff, 0x73_caff], // Ocean
    [0x0d_1c16, 0x19_2e24, 0xe8_fff0, 0x89_dbac], // Forest
];

const FAMILY_PRESETS: [u32; 6] = [
    0xff_9f5a, // Dark: warm amber
    0xd9_683f, // Light: terracotta
    0xff_a873, // Violet: peach
    0x7f_d4ff, // Rose: sky cyan
    0xff_a86b, // Ocean: amber
    0xff_a86b, // Forest: amber
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GlassPreset {
    pub name: &'static str,
    pub opacity: u8,
    pub blur: u8,
    pub refraction: u8,
    pub dispersion: u8,
    pub depth: u8,
}

/// Curated Apple Liquid Glass optical profiles (Clear, Frost, Crystal Prism, Subtle).
pub const GLASS_PRESETS: [GlassPreset; 4] = [
    GlassPreset {
        name: "Clear",
        opacity: 8,
        blur: 26,
        refraction: 84,
        dispersion: 60,
        depth: 64,
    },
    GlassPreset {
        name: "Frost",
        opacity: 9,
        blur: 69,
        refraction: 72,
        dispersion: 52,
        depth: 58,
    },
    GlassPreset {
        name: "Prism",
        opacity: 6,
        blur: 14,
        refraction: 96,
        dispersion: 94,
        depth: 76,
    },
    GlassPreset {
        name: "Subtle",
        opacity: 22,
        blur: 78,
        refraction: 32,
        dispersion: 16,
        depth: 36,
    },
];

pub const COLOR_SLOT_COUNT: usize = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Theme {
    pub index: u8,
    pub hue_shift: i16,
    /// `0..=100` (default `9` matching Nyades Pulse clear Liquid Glass translucency).
    pub background_opacity: u8,
    /// `0..=100` (default `69` smooth Windows D2D HostBackdrop Gaussian blur).
    pub background_blur: u8,
    /// `0..=100` (default `72` Apple Liquid Glass curved bevel & lens refraction strength).
    pub glass_refraction: u8,
    /// `0..=100` (default `52` Cauchy RGB spectral chromatic dispersion strength).
    pub glass_dispersion: u8,
    /// `0..=100` (default `58` optical glass thickness, bevel width, caustics & specular rim).
    pub glass_depth: u8,
    /// When true, captures underlying windows via borderless WGC so every card, button,
    /// sidebar, and window edge physically bends & prism-disperses desktop content.
    pub live_desktop_refraction: bool,
    pub reduce_motion: bool,
    pub reduce_transparency: bool,
    /// Base 4 element colors: `[BG, Panel, Text, Accent]` as `0xRRGGBB`.
    pub custom: [u32; 4],
    /// Extended 4 element group colors: `[Sidebar, Controls, Borders, Family]` as `0xRRGGBB`.
    pub custom_ext: [u32; 4],
    /// Bitmask (`bit 0..3`) of which `custom_ext` slots have explicit user overrides.
    pub custom_ext_mask: u8,
}

impl Default for Theme {
    fn default() -> Self {
        let base = PRESETS[0];
        let ext = derive_ext(base, FAMILY_PRESETS[0]);
        Self {
            index: 0,
            hue_shift: 0,
            background_opacity: 9,
            background_blur: 69,
            glass_refraction: 72,
            glass_dispersion: 52,
            glass_depth: 58,
            live_desktop_refraction: true,
            reduce_motion: false,
            reduce_transparency: false,
            custom: base,
            custom_ext: ext,
            custom_ext_mask: 0,
        }
    }
}

pub fn derive_ext(base: [u32; 4], family: u32) -> [u32; 4] {
    let [bg, panel, fg, _accent] = base;
    let dark = is_dark(bg);
    let sidebar = if dark {
        blend(bg, panel, 0.65)
    } else {
        blend(bg, panel, 0.45)
    };
    let controls = if dark {
        blend(panel, fg, 0.085)
    } else {
        blend(panel, bg, 0.45)
    };
    let borders = blend(panel, fg, if dark { 0.34 } else { 0.28 });
    [sidebar, controls, borders, family]
}

impl Theme {
    pub fn apply_glass_preset(&mut self, idx: usize) {
        if let Some(p) = GLASS_PRESETS.get(idx) {
            self.background_opacity = p.opacity;
            self.background_blur = p.blur;
            self.glass_refraction = p.refraction;
            self.glass_dispersion = p.dispersion;
            self.glass_depth = p.depth;
            self.reduce_transparency = false;
        }
    }

    pub fn active_glass_preset(self) -> Option<usize> {
        if self.reduce_transparency {
            return None;
        }
        GLASS_PRESETS.iter().position(|p| {
            p.opacity == self.background_opacity
                && p.blur == self.background_blur
                && p.refraction == self.glass_refraction
                && p.dispersion == self.glass_dispersion
                && p.depth == self.glass_depth
        })
    }
    pub fn original(self) -> [u32; 4] {
        if self.index == 6 {
            self.custom
        } else {
            PRESETS
                .get(usize::from(self.index))
                .copied()
                .unwrap_or(PRESETS[0])
        }
    }

    pub fn palette(self) -> [u32; 4] {
        let [bg, panel, fg, accent] = self.original();
        let dark = is_dark(bg);
        let normalize = |c| {
            let ink = if dark { 0xffffff } else { 0 };
            let anchor = if dark { 0x0b111d } else { 0xf6f8fb };
            let mut out = c;
            if self.index == 6 {
                for step in 1..=16 {
                    if ratio(out, ink) > 8.5 {
                        break;
                    }
                    out = blend(c, anchor, step as f32 / 16.);
                }
            }
            out
        };
        let bg = normalize(bg);
        let panel = normalize(panel);
        [
            bg,
            panel,
            legible(fg, &[panel, bg]),
            hue(accent, self.hue_shift),
        ]
    }

    pub fn apply_preset(&mut self, idx: u8) {
        let i = usize::from(idx.min(5));
        self.index = i as u8;
        self.hue_shift = 0;
        self.custom = PRESETS[i];
        self.custom_ext = derive_ext(PRESETS[i], FAMILY_PRESETS[i]);
        self.custom_ext_mask = 0;
    }

    /// Returns all 8 resolved colors `[BG, Panel, Text, Accent, Sidebar, Controls, Borders, Family]`.
    pub fn resolved_colors(self) -> [u32; COLOR_SLOT_COUNT] {
        let [bg, panel, fg, accent] = self.palette();
        let fam_default = match self.index {
            6 => complementary_accent(panel, accent),
            i => FAMILY_PRESETS
                .get(usize::from(i))
                .copied()
                .unwrap_or(FAMILY_PRESETS[0]),
        };
        let derived = derive_ext([bg, panel, fg, accent], fam_default);
        let mut ext = derived;
        if self.index == 6 {
            for (bit, (dst, src)) in ext.iter_mut().zip(self.custom_ext.iter()).enumerate() {
                if self.custom_ext_mask & (1 << bit) != 0 {
                    *dst = *src;
                }
            }
        }
        [bg, panel, fg, accent, ext[0], ext[1], ext[2], ext[3]]
    }

    pub fn color_slot(self, slot: usize) -> u32 {
        let all = self.resolved_colors();
        all[slot.min(COLOR_SLOT_COUNT - 1)]
    }

    /// Edits any of the 8 element-group colors directly, seamlessly transitioning to Custom mode
    /// while preserving every other element group's current color.
    pub fn set_color_slot(&mut self, slot: usize, rgb: u32) {
        let rgb = rgb & 0x00ff_ffff;
        if self.index != 6 {
            let cur = self.resolved_colors();
            self.custom = [cur[0], cur[1], cur[2], cur[3]];
            self.custom_ext = [cur[4], cur[5], cur[6], cur[7]];
            self.hue_shift = 0;
            self.index = 6;
        }
        match slot {
            0..=3 => self.custom[slot] = rgb,
            4..=7 => {
                let idx = slot - 4;
                self.custom_ext[idx] = rgb;
                self.custom_ext_mask |= 1 << idx;
            }
            _ => {}
        }
    }

    pub fn has_custom_border(self) -> bool {
        self.index == 6 && (self.custom_ext_mask & (1 << 2)) != 0
    }
}

pub fn ratio(a: u32, b: u32) -> f32 {
    let light = |c: u32| {
        let ch = |n: u32| {
            let x = f32::from(((c >> n) & 255) as u8) / 255.;
            if x <= 0.04045 {
                x / 12.92
            } else {
                ((x + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * ch(16) + 0.7152 * ch(8) + 0.0722 * ch(0) + 0.05
    };
    let x = light(a);
    let y = light(b);
    x.max(y) / x.min(y)
}

pub fn ink(fill: u32) -> u32 {
    if ratio(fill, 0) > ratio(fill, 0xffffff) {
        0
    } else {
        0xffffff
    }
}

pub fn legible(color: u32, layers: &[u32]) -> u32 {
    let Some(&first) = layers.first() else {
        return color;
    };
    let text = ink(first);
    for n in 0..=32 {
        let c = blend(color, text, n as f32 / 32.);
        if layers.iter().all(|bg| ratio(*bg, c) >= 4.6) {
            return c;
        }
    }
    text
}

pub fn hue(color: u32, degrees: i16) -> u32 {
    if degrees % 360 == 0 {
        return color;
    }
    let c = |shift: u32| f32::from(((color >> shift) & 255) as u8);
    let (r, g, b) = (c(16), c(8), c(0));
    let hi = r.max(g).max(b);
    let lo = r.min(g).min(b);
    let delta = hi - lo;
    if delta < 1. {
        return hue(0x6ddbd9, degrees);
    }
    let h = if hi == r {
        (g - b) / delta
    } else if hi == g {
        (b - r) / delta + 2.
    } else {
        (r - g) / delta + 4.
    };
    let wheel = (h + f32::from(degrees) / 60.).rem_euclid(6.);
    let x = lo + delta * (1. - (wheel % 2. - 1.).abs());
    let (r, g, b) = match wheel as u8 {
        0 => (hi, x, lo),
        1 => (x, hi, lo),
        2 => (lo, hi, x),
        3 => (lo, x, hi),
        4 => (x, lo, hi),
        _ => (hi, lo, x),
    };
    ((r.round() as u32) << 16) | ((g.round() as u32) << 8) | b.round() as u32
}

pub fn is_dark(rgb: u32) -> bool {
    let r = f32::from(((rgb >> 16) & 0xFF) as u8);
    let g = f32::from(((rgb >> 8) & 0xFF) as u8);
    let b = f32::from((rgb & 0xFF) as u8);
    (0.2126 * r + 0.7152 * g + 0.0722 * b) < 128.0
}

pub fn rgb_to_hsv(rgb: u32) -> (f32, f32, f32) {
    let r = f32::from(((rgb >> 16) & 0xFF) as u8) / 255.0;
    let g = f32::from(((rgb >> 8) & 0xFF) as u8) / 255.0;
    let b = f32::from((rgb & 0xFF) as u8) / 255.0;
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let d = max - min;
    let h = if d < 1e-5 {
        0.0
    } else if (max - r).abs() < 1e-5 {
        60.0 * (((g - b) / d).rem_euclid(6.0))
    } else if (max - g).abs() < 1e-5 {
        60.0 * (((b - r) / d) + 2.0)
    } else {
        60.0 * (((r - g) / d) + 4.0)
    };
    let s = if max < 1e-5 { 0.0 } else { d / max };
    (h.rem_euclid(360.0), s.clamp(0.0, 1.0), max.clamp(0.0, 1.0))
}

pub fn hsv_to_rgb(h_deg: f32, s: f32, v: f32) -> u32 {
    let h = h_deg.rem_euclid(360.0);
    let s = s.clamp(0.0, 1.0);
    let v = v.clamp(0.0, 1.0);
    let c = v * s;
    let x = c * (1.0 - ((h / 60.0) % 2.0 - 1.0).abs());
    let m = v - c;
    let (r1, g1, b1) = match (h / 60.0).floor() as i32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let r = ((r1 + m) * 255.0).round().clamp(0.0, 255.0) as u32;
    let g = ((g1 + m) * 255.0).round().clamp(0.0, 255.0) as u32;
    let b = ((b1 + m) * 255.0).round().clamp(0.0, 255.0) as u32;
    (r << 16) | (g << 8) | b
}

pub fn blend(a: u32, b: u32, t: f32) -> u32 {
    let t = t.clamp(0.0, 1.0);
    let ch = |shift: u32| -> u32 {
        let av = f32::from(((a >> shift) & 0xFF) as u8);
        let bv = f32::from(((b >> shift) & 0xFF) as u8);
        (av + (bv - av) * t).round().clamp(0.0, 255.0) as u32
    };
    (ch(16) << 16) | (ch(8) << 8) | ch(0)
}

fn complementary_accent(panel: u32, accent: u32) -> u32 {
    let dark_panel = is_dark(panel);
    let shifted = hue(accent, 155);
    if shifted == accent {
        return if dark_panel { 0xff9f5a } else { 0xd9683f };
    }
    legible(shifted, &[panel])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hsv_round_trips_colors_cleanly() {
        for rgb in [0x78_b7ff, 0xff_9ac4, 0x06_63cd, 0x18_181c, 0x00_0000, 0xff_ffff, 0x5e_ead4] {
            let (h, s, v) = rgb_to_hsv(rgb);
            let back = hsv_to_rgb(h, s, v);
            for shift in [16, 8, 0] {
                let a = ((rgb >> shift) & 0xFF) as i32;
                let b = ((back >> shift) & 0xFF) as i32;
                assert!((a - b).abs() <= 1, "rgb={rgb:06x} back={back:06x}");
            }
        }
    }
}
