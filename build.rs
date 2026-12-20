use std::{env, fs, path::PathBuf};

fn word(v: &mut Vec<u8>, n: u16) {
    v.extend(n.to_le_bytes());
}
fn dword(v: &mut Vec<u8>, n: u32) {
    v.extend(n.to_le_bytes());
}
fn align(v: &mut Vec<u8>) {
    while !v.len().is_multiple_of(4) {
        v.push(0);
    }
}
fn resource(out: &mut Vec<u8>, ty: u16, id: u16, data: &[u8]) {
    align(out);
    dword(out, data.len() as u32);
    dword(out, 32);
    for n in [0xffff, ty, 0xffff, id] {
        word(out, n);
    }
    dword(out, 0);
    word(out, 0);
    word(out, 0);
    dword(out, 0);
    dword(out, 0);
    out.extend(data);
    align(out);
}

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

fn beyond_icon(size: usize, style: IconStyle) -> Vec<u8> {
    let mut dib = Vec::new();
    for n in [40, size as u32, 2 * size as u32] {
        dword(&mut dib, n);
    }
    word(&mut dib, 1);
    word(&mut dib, 32);
    for n in [0, (size * size * 4) as u32, 0, 0, 0, 0] {
        dword(&mut dib, n);
    }
    for row in (0..size).rev() {
        for col in 0..size {
            let mut sum = [0u32; 4];
            for sy in 0..4 {
                for sx in 0..4 {
                    let x = (col as f64 + (sx as f64 + 0.5) / 4.0) / size as f64 * 2.0 - 1.0;
                    let y = (row as f64 + (sy as f64 + 0.5) / 4.0) / size as f64 * 2.0 - 1.0;

                    // Apple squircle outer tile
                    let corner = (x.abs() - 0.58).max(0.0).hypot((y.abs() - 0.58).max(0.0));
                    if corner > 0.36 {
                        continue;
                    }
                    let sheen = (1.0 - ((x + 0.55).hypot(y + 0.55) / 2.2)).clamp(0.0, 1.0);
                    let mut rgb = [
                        (12.0 + 20.0 * sheen) as u32,
                        (16.0 + 28.0 * sheen) as u32,
                        (24.0 + 40.0 * sheen) as u32,
                    ];

                    // Luminous outer Liquid Glass squircle rim
                    if corner > 0.25 {
                        let hi = (0.55 + 0.45 * (-x - y).clamp(-1.0, 1.0)).clamp(0.35, 1.0);
                        rgb = match style {
                            IconStyle::Worn => [
                                (48.0 + 68.0 * hi) as u32,
                                (192.0 + 52.0 * hi) as u32,
                                (200.0 + 50.0 * hi) as u32,
                            ],
                            IconStyle::Muted => [
                                (98.0 + 48.0 * hi) as u32,
                                (104.0 + 48.0 * hi) as u32,
                                (118.0 + 48.0 * hi) as u32,
                            ],
                            IconStyle::Override => [
                                (225.0 + 28.0 * hi) as u32,
                                (162.0 + 52.0 * hi) as u32,
                                (52.0 + 48.0 * hi) as u32,
                            ],
                        };
                    }

                    // Compact Bigscreen Beyond visor silhouette (sleek slim goggles centered at y = -0.08)
                    let vy = y + 0.08;
                    let visor = sd_rounded_box(x, vy, 0.58, 0.27, 0.16);
                    // Nose bridge notch at bottom center
                    let nose = x.hypot(vy - 0.30) - 0.15;
                    let visor_body = visor.max(-nose);

                    if visor_body <= 0.0 {
                        let inner = sd_rounded_box(x, vy, 0.46, 0.16, 0.10);
                        let is_lens = inner <= 0.0 && nose > 0.04;
                        rgb = match style {
                            IconStyle::Worn => {
                                if is_lens {
                                    // Glowing cyan-emerald active optics
                                    let g = (0.65 + 0.35 * (1.0 - x.abs())).clamp(0.0, 1.0);
                                    [(62.0 * g) as u32, (232.0 * g) as u32, (192.0 * g) as u32]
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

                    // Sound wave bar / indicator below visor (y around +0.44)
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
                            // Crisp diagonal mute slash across visor
                            let dist_slash = (x - y).abs() * std::f64::consts::FRAC_1_SQRT_2;
                            if dist_slash < 0.085 && x.abs() < 0.62 && y.abs() < 0.62 {
                                rgb = [248, 113, 113];
                            }
                        }
                        IconStyle::Override => {
                            // Solid lock/override dot pill below visor
                            if sd_rounded_box(x, y - 0.46, 0.28, 0.08, 0.07) <= 0.0 {
                                rgb = [251, 191, 36];
                            }
                        }
                    }

                    sum[0] += rgb[2];
                    sum[1] += rgb[1];
                    sum[2] += rgb[0];
                    sum[3] += 1;
                }
            }
            let n = sum[3].max(1);
            dib.extend([
                (sum[0] / n) as u8,
                (sum[1] / n) as u8,
                (sum[2] / n) as u8,
                (sum[3] * 255 / 16) as u8,
            ]);
        }
    }
    dib.resize(dib.len() + size.div_ceil(32) * 4 * size, 0);
    dib
}

fn add_icon_group(res: &mut Vec<u8>, group_id: u16, next_img_id: &mut u16, style: IconStyle) {
    let sizes = [16, 24, 32, 48, 64];
    let mut icons = Vec::new();
    word(&mut icons, 0);
    word(&mut icons, 1);
    word(&mut icons, sizes.len() as u16);
    for size in sizes {
        let id = *next_img_id;
        *next_img_id += 1;
        let dib = beyond_icon(size, style);
        resource(res, 3, id, &dib);
        icons.extend([size as u8, size as u8, 0, 0]);
        word(&mut icons, 1);
        word(&mut icons, 32);
        dword(&mut icons, dib.len() as u32);
        word(&mut icons, id);
    }
    resource(res, 14, group_id, &icons);
}

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=Cargo.toml");
    let mut res = Vec::new();
    resource(&mut res, 0, 0, &[]);
    let mut next_img_id = 1u16;
    add_icon_group(&mut res, 1, &mut next_img_id, IconStyle::Worn);
    add_icon_group(&mut res, 2, &mut next_img_id, IconStyle::Muted);
    add_icon_group(&mut res, 3, &mut next_img_id, IconStyle::Override);

    let pkg_ver = env::var("CARGO_PKG_VERSION").unwrap_or_else(|_| "0.1.0".into());
    let manifest = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
<assemblyIdentity name="Nyades.BeyondAudio" version="{pkg_ver}.0" type="win32" processorArchitecture="amd64"/>
<application xmlns="urn:schemas-microsoft-com:asm.v3"><windowsSettings><dpiAware xmlns="http://schemas.microsoft.com/SMI/2005/WindowsSettings">true</dpiAware><dpiAwareness xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">PerMonitorV2</dpiAwareness><heapType xmlns="http://schemas.microsoft.com/SMI/2020/WindowsSettings">SegmentHeap</heapType></windowsSettings></application>
</assembly>"#
    );
    resource(&mut res, 24, 1, manifest.as_bytes());
    let path = PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("beyond-audio.res");
    fs::write(&path, res).unwrap();
    println!("cargo:rustc-link-arg-bin=beyond-audio={}", path.display());
    println!("cargo:rustc-link-arg-bin=beyond-audio=/MANIFEST:NO");
    println!("cargo:rustc-link-arg-bin=beyond-audio=delayimp.lib");
    println!("cargo:rustc-link-arg-bin=beyond-audio=/IGNORE:4199");
    println!("cargo:rustc-link-arg-bin=beyond-audio=/DELAYLOAD:GDI32.dll");
    println!("cargo:rustc-link-arg-bin=beyond-audio=/DELAYLOAD:dwmapi.dll");
    println!("cargo:rustc-link-arg-bin=beyond-audio=/DELAYLOAD:d3d11.dll");
    println!("cargo:rustc-link-arg-bin=beyond-audio=/DELAYLOAD:dxgi.dll");
    println!("cargo:rustc-link-arg-bin=beyond-audio=/DELAYLOAD:d3dcompiler_47.dll");
}
