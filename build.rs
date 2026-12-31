use liquid_glass_win_build::{ResourceBuilder, STANDARD_ICON_SIZES, WinResourceConfig};

#[derive(Clone, Copy)]
enum IconStyle {
    /// Group 1: App & Worn/Active — glowing emerald/cyan Beyond visor + live sound arcs.
    Worn,
    /// Group 2: Off-Head / Gated — dimmed slate visor with crisp mute slash.
    Muted,
    /// Group 3: Manual Override / Paused — warm amber rim + visor.
    Override,
}

fn sd_rounded_box(px: f64, py: f64, bx: f64, by: f64, r: f64) -> f64 {
    let qx = px.abs() - bx + r;
    let qy = py.abs() - by + r;
    qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - r
}

fn sample_beyond_icon(x: f64, y: f64, style: IconStyle) -> Option<[u8; 3]> {
    // Apple squircle outer tile
    let corner = (x.abs() - 0.58).max(0.0).hypot((y.abs() - 0.58).max(0.0));
    if corner > 0.36 {
        return None;
    }
    let sheen = (1.0 - ((x + 0.55).hypot(y + 0.55) / 2.2)).clamp(0.0, 1.0);
    let mut rgb = [
        (12.0 + 20.0 * sheen) as u8,
        (16.0 + 28.0 * sheen) as u8,
        (24.0 + 40.0 * sheen) as u8,
    ];

    // Luminous outer Liquid Glass squircle rim
    if corner > 0.25 {
        let hi = (0.55 + 0.45 * (-x - y).clamp(-1.0, 1.0)).clamp(0.35, 1.0);
        rgb = match style {
            IconStyle::Worn => [
                (48.0 + 68.0 * hi) as u8,
                (192.0 + 52.0 * hi) as u8,
                (200.0 + 50.0 * hi) as u8,
            ],
            IconStyle::Muted => [
                (98.0 + 48.0 * hi) as u8,
                (104.0 + 48.0 * hi) as u8,
                (118.0 + 48.0 * hi) as u8,
            ],
            IconStyle::Override => [
                (225.0 + 28.0 * hi) as u8,
                (162.0 + 52.0 * hi) as u8,
                (52.0 + 48.0 * hi) as u8,
            ],
        };
    }

    // Compact Bigscreen Beyond visor silhouette (sleek slim goggles centered at y = -0.08)
    let vy = y + 0.08;
    let visor = sd_rounded_box(x, vy, 0.58, 0.27, 0.16);
    let nose = x.hypot(vy - 0.30) - 0.15;
    let visor_body = visor.max(-nose);

    if visor_body <= 0.0 {
        let inner = sd_rounded_box(x, vy, 0.46, 0.16, 0.10);
        let is_lens = inner <= 0.0 && nose > 0.04;
        rgb = match style {
            IconStyle::Worn => {
                if is_lens {
                    let g = (0.65 + 0.35 * (1.0 - x.abs())).clamp(0.0, 1.0);
                    [(62.0 * g) as u8, (232.0 * g) as u8, (192.0 * g) as u8]
                } else {
                    [222, 238, 250]
                }
            }
            IconStyle::Muted => {
                if is_lens {
                    [48, 54, 66]
                } else {
                    [148, 156, 170]
                }
            }
            IconStyle::Override => {
                if is_lens {
                    [252, 192, 68]
                } else {
                    [242, 234, 220]
                }
            }
        };
    }

    // Sound wave arcs / indicator below visor
    match style {
        IconStyle::Worn => {
            let d = x.hypot(y - 0.10);
            if y > 0.30 && (d - 0.34).abs() < 0.055 && x.abs() < 0.28 {
                rgb = [104, 240, 198];
            } else if y > 0.44 && (d - 0.49).abs() < 0.052 && x.abs() < 0.40 {
                rgb = [120, 195, 255];
            }
        }
        IconStyle::Muted => {
            let dist_slash = (x - y).abs() * std::f64::consts::FRAC_1_SQRT_2;
            if dist_slash < 0.085 && x.abs() < 0.62 && y.abs() < 0.62 {
                rgb = [248, 113, 113];
            }
        }
        IconStyle::Override => {
            if sd_rounded_box(x, y - 0.46, 0.28, 0.08, 0.07) <= 0.0 {
                rgb = [251, 191, 36];
            }
        }
    }

    Some(rgb)
}

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=Cargo.toml");

    let mut builder = ResourceBuilder::new();
    builder
        .add_icon_group(1, &STANDARD_ICON_SIZES, |x, y| {
            sample_beyond_icon(x, y, IconStyle::Worn)
        })
        .add_icon_group(2, &STANDARD_ICON_SIZES, |x, y| {
            sample_beyond_icon(x, y, IconStyle::Muted)
        })
        .add_icon_group(3, &STANDARD_ICON_SIZES, |x, y| {
            sample_beyond_icon(x, y, IconStyle::Override)
        });

    let mut cfg = WinResourceConfig::new("beyond-audio", "Nyades.BeyondAudio");
    cfg.delayload_dlls = vec![
        "GDI32.dll".into(),
        "dwmapi.dll".into(),
        "d3d11.dll".into(),
        "dxgi.dll".into(),
        "d3dcompiler_47.dll".into(),
    ];
    builder
        .emit_for_bin(&cfg)
        .expect("emit Windows resources for beyond-audio");
}
