//! HiDPI native raster canvas with OS typography (Segoe UI + BeyondSymbols DejaVu),
//! separate scene / surface / semantic-ink planes for Liquid Glass, and anti-aliased primitives.

use ab_glyph::{Font as _, FontRef, GlyphId, ScaleFont, point};
use std::cell::RefCell;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Font {
    Regular = 0,
    Semibold = 1,
    Bold = 2,
    Mono = 4,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub const fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }

    pub fn inflate(self, delta: f32) -> Self {
        Self::new(
            self.x - delta,
            self.y - delta,
            self.w + 2. * delta,
            self.h + 2. * delta,
        )
    }

    pub fn contains(self, px: f32, py: f32) -> bool {
        px >= self.x && px <= self.x + self.w && py >= self.y && py <= self.y + self.h
    }
}

/// Transient OS rendering constraints from Windows Accessibility & UISettings.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Accessibility {
    pub solid: bool,
    pub still: bool,
    pub high_contrast: bool,
}

pub const MAX_GLASS_ELEMENTS: usize = 128;

/// Apple continuous curvature corner type matching `MasterKPG/rust-glass`.
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GlassCorner {
    /// Continuous squircle (`n = 2.83`, `want = r * 1.35`).
    Squircle = 0,
    /// Continuous capsule (`n = 2.18`, `want = half_min * 1.16`).
    Capsule = 1,
    /// Pure circular lens (`n = 2.0`).
    Circle = 2,
}

/// Optical Liquid Glass material profile matching `MasterKPG/rust-glass` v0.4.0 presets.
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GlassKind {
    Card = 0,
    Sidebar = 1,
    ActiveBlob = 2,
    Capsule = 3,
    Button = 4,
    PrimaryBtn = 5,
    Segment = 6,
    Input = 7,
    Toggle = 8,
    Modal = 9,
    Loupe = 10,
}

/// 64-byte GPU-aligned optical glass element uploaded to D3D11 `StructuredBuffer<GlassElement>`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct GlassElement {
    /// Logical `(x, y, w, h)`.
    pub rect: [f32; 4],
    /// `(corner_radius, corner_kind, material_kind, z_layer)`.
    pub shape: [f32; 4],
    /// Normalized sRGB tint `(r, g, b, tint_strength 0..1)`.
    pub tint: [f32; 4],
    /// `(hover 0..1, pressed 0..1, active 0..1, bevel_scale)`.
    pub state: [f32; 4],
}

const TILE_SHIFT: usize = 6; // 64x64 physical pixel tiles
pub const TILE_SIZE: usize = 1 << TILE_SHIFT;

#[inline(always)]
pub(crate) fn valid_tile_row_mask(tile_cols: usize) -> u64 {
    if tile_cols >= 64 {
        !0u64
    } else if tile_cols == 0 {
        0
    } else {
        (1u64 << tile_cols) - 1
    }
}

#[derive(Clone, Copy)]
struct CachedGlyph {
    advance: f32,
    left: i32,
    top: i32,
    w: u16,
    h: u16,
    alpha_off: u32,
}

struct FontSizeCache {
    font_slot: u8,
    key_px: u32,
    ascent_plus_descent: f32,
    ascii: [Option<CachedGlyph>; 96],
    extra: Vec<(char, CachedGlyph)>,
}

impl FontSizeCache {
    fn new(font_slot: u8, key_px: u32, ascent_plus_descent: f32) -> Self {
        Self {
            font_slot,
            key_px,
            ascent_plus_descent,
            ascii: [None; 96],
            extra: Vec::new(),
        }
    }
}

struct GlyphAtlas {
    tables: Vec<FontSizeCache>,
    alpha_data: Vec<u8>,
}

impl GlyphAtlas {
    fn new() -> Self {
        Self {
            tables: Vec::with_capacity(24),
            alpha_data: Vec::with_capacity(64 * 1024),
        }
    }

    fn clear(&mut self) {
        self.tables.clear();
        self.alpha_data.clear();
    }

    fn table_index(&mut self, fonts: &[FontRef<'static>; 5], font_slot: u8, key_px: u32, spx: f32) -> usize {
        if let Some(idx) = self
            .tables
            .iter()
            .position(|t| t.font_slot == font_slot && t.key_px == key_px)
        {
            return idx;
        }
        let f_main = &fonts[usize::from(font_slot)];
        let primary = f_main.as_scaled(em(f_main, spx));
        let idx = self.tables.len();
        self.tables.push(FontSizeCache::new(
            font_slot,
            key_px,
            primary.ascent() + primary.descent(),
        ));
        idx
    }

    #[inline(always)]
    fn get_or_rasterize(
        &mut self,
        fonts: &[FontRef<'static>; 5],
        table_idx: usize,
        font_slot: u8,
        spx: f32,
        ch: char,
    ) -> CachedGlyph {
        let b = ch as u32;
        if (32..128).contains(&b) {
            if let Some(g) = self.tables[table_idx].ascii[(b - 32) as usize] {
                return g;
            }
        } else if let Some(&(_, g)) = self.tables[table_idx].extra.iter().find(|&&(c, _)| c == ch) {
            return g;
        }

        let main = usize::from(font_slot);
        let f_main = &fonts[main];
        let f_sym = &fonts[3];
        let primary = f_main.as_scaled(em(f_main, spx));
        let gid = primary.glyph_id(ch);
        let (fidx, fb_ref, use_gid, advance) = if gid.0 != 0 {
            (main, None, gid, primary.h_advance(gid))
        } else {
            let symbols = f_sym.as_scaled(em(f_sym, spx));
            let sg = symbols.glyph_id(ch);
            if sg.0 != 0 {
                (3, None, sg, symbols.h_advance(sg))
            } else if let Some((fi, fb, fg)) = resolve_fallback(ch) {
                (fi, Some(fb), fg, fb.as_scaled(em(fb, spx)).h_advance(fg))
            } else {
                let sp = primary.glyph_id(' ');
                (main, None, sp, primary.h_advance(sp))
            }
        };

        let cg = if let Some(fb_font) = fb_ref {
            rasterize_glyph_into(fb_font, use_gid, spx, advance, &mut self.alpha_data)
        } else {
            rasterize_glyph_into(&fonts[fidx], use_gid, spx, advance, &mut self.alpha_data)
        };

        if (32..128).contains(&b) {
            self.tables[table_idx].ascii[(b - 32) as usize] = Some(cg);
        } else {
            self.tables[table_idx].extra.push((ch, cg));
        }
        cg
    }
}

pub const FONT_SYMBOLS: &[u8] = include_bytes!("../assets/BeyondSymbols.ttf");

fn windows_fonts_dir() -> std::path::PathBuf {
    std::env::var_os("SystemRoot")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| std::path::PathBuf::from(r"C:\Windows"))
        .join("Fonts")
}

// Licensed through the user's OS; never embed proprietary Windows font files.
fn system_font(slot: usize) -> &'static [u8] {
    use std::sync::OnceLock;
    static REG: OnceLock<Vec<u8>> = OnceLock::new();
    static SEMI: OnceLock<Vec<u8>> = OnceLock::new();
    static BOLD: OnceLock<Vec<u8>> = OnceLock::new();
    static MONO: OnceLock<Vec<u8>> = OnceLock::new();
    let (cell, files): (&OnceLock<Vec<u8>>, &[&str]) = match slot {
        1 => (&SEMI, &["seguisb.ttf", "segoeuib.ttf", "arialbd.ttf"]),
        2 => (&BOLD, &["segoeuib.ttf", "seguisb.ttf", "arialbd.ttf"]),
        4 => (&MONO, &["consola.ttf", "CascadiaMono.ttf", "lucon.ttf", "segoeui.ttf"]),
        _ => (&REG, &["segoeui.ttf", "arial.ttf", "tahoma.ttf"]),
    };
    cell.get_or_init(|| {
        let dir = windows_fonts_dir();
        files
            .iter()
            .find_map(|f| std::fs::read(dir.join(f)).ok())
            .unwrap_or_default()
    })
}

fn fallback_fonts() -> &'static [FontRef<'static>] {
    use std::sync::OnceLock;
    static DATA: OnceLock<Vec<Vec<u8>>> = OnceLock::new();
    static REFS: OnceLock<Vec<FontRef<'static>>> = OnceLock::new();
    REFS.get_or_init(|| {
        let blobs = DATA.get_or_init(|| {
            let dir = windows_fonts_dir();
            let groups: [&[&str]; 4] = [
                &["segoeui.ttf", "arial.ttf", "consola.ttf"],
                &["YuGothM.ttc", "YuGothR.ttc", "meiryo.ttc"],
                &["msyh.ttc", "simhei.ttf"],
                &["malgun.ttf"],
            ];
            let mut out = Vec::new();
            for group in groups {
                if let Some(bytes) = group.iter().find_map(|f| std::fs::read(dir.join(f)).ok()) {
                    out.push(bytes);
                }
            }
            out
        });
        blobs
            .iter()
            .filter_map(|b| {
                FontRef::try_from_slice_and_index(b, 0)
                    .or_else(|_| FontRef::try_from_slice(b))
                    .ok()
            })
            .collect()
    })
}

fn resolve_fallback(ch: char) -> Option<(usize, &'static FontRef<'static>, GlyphId)> {
    for (i, f) in fallback_fonts().iter().enumerate() {
        let g = f.glyph_id(ch);
        if g.0 != 0 {
            return Some((100 + i, f, g));
        }
    }
    None
}

fn em<F: ab_glyph::Font>(face: &F, px: f32) -> f32 {
    px * face.height_unscaled() / face.units_per_em().unwrap_or(1000.0)
}

pub struct Canvas {
    w: u32,
    h: u32,
    buf_w: u32,
    buf_h: u32,
    scale: f32,
    pub origin_x: f32,
    pub origin_y: f32,
    /// Foreground semantic ink plane (straight-alpha BGRA: 0xAARRGGBB).
    pub pixels: Vec<u32>,
    /// Underlay scene plane (chart traces, gradients, opaque base).
    pub content: Vec<u32>,
    /// Matte surface plane for cards/controls modulated once by background opacity.
    pub surfaces: Vec<u32>,
    pub split_planes: bool,
    /// True when D3D11 live desktop refraction is active (allows skipping unused CPU content/surfaces).
    pub live_desktop: bool,
    /// When true, `rounded()` on split planes skips CPU rasterization into `surfaces`.
    pub skip_surfaces: bool,
    pub window_active: bool,
    pub accessibility: Accessibility,
    /// Shader uniform block `[f32; 32]` shared with DirectComposition + D3D11 Liquid Glass.
    pub glass: [f32; 32],
    /// Optional straight-alpha overlay plane composited over live Windows 11 desktop texture
    /// before building the 5-level mipmap pyramid (used for modal refraction & chart loupe).
    pub overlay_bg: Vec<u32>,
    pub has_overlay_bg: bool,
    /// Tight physical bounding rect `(x0, y0, x1, y1)` of `overlay_bg` written on this frame.
    pub overlay_rect: Option<(usize, usize, usize, usize)>,
    /// Monotonic generation bumped only when `overlay_bg` pixels actually change.
    pub overlay_gen: u64,
    /// Minimum z-layer added to elements pushed while rendering an elevated modal sheet.
    pub glass_z_boost: u8,
    /// Optical Liquid Glass UI elements evaluated by the D3D11 `rust-glass` shader.
    pub glass_elements: Vec<GlassElement>,
    pub controls: Vec<Rect>,
    /// Additional discrete enter/leave hover zones (table rows, pool pairs, cards in solid mode).
    pub hover_zones: Vec<Rect>,
    /// Continuous pixel-tracking zones (quota timeline loupe, segmented gauge bars).
    pub continuous_zones: Vec<Rect>,
    /// Optional physical pixel clip rect `(x0, y0, x1, y1)` restricting `surfaces` writes
    /// strictly to an open modal's backdrop region when `live_desktop` is active.
    pub surface_clip: Option<(usize, usize, usize, usize)>,
    /// 64x64 tile bitmasks & per-tile draw-command hashes for O(1) GPU dirty detection.
    pub tile_cols: usize,
    pub tile_rows: usize,
    pub ink_tiles: Vec<u64>,
    pub prev_ink_tiles: Vec<u64>,
    pub ink_tile_hashes: Vec<u64>,
    pub ink_all_dirty: bool,
    surf_tiles: Vec<u64>,
    prev_surf_tiles: Vec<u64>,
    surf_all_dirty: bool,
    writing_surfaces: bool,
    dirty_overlay_rect: Option<(usize, usize, usize, usize)>,
    overlay_cleared_this_frame: bool,
    in_fast_ink_frame: bool,
    fonts: [FontRef<'static>; 5],
    atlas: RefCell<GlyphAtlas>,
}

impl Canvas {
    pub fn new() -> Result<Self, String> {
        let load =
            |bytes: &'static [u8]| FontRef::try_from_slice(bytes).map_err(|e| format!("Font: {e}"));
        let reg = load(system_font(0))?;
        let semi = load(system_font(1)).unwrap_or(reg.clone());
        let bold = load(system_font(2)).unwrap_or(semi.clone());
        let sym = load(FONT_SYMBOLS)?;
        let mono = load(system_font(4)).unwrap_or(reg.clone());
        Ok(Self {
            w: 1,
            h: 1,
            buf_w: 1,
            buf_h: 1,
            scale: 1.0,
            origin_x: 0.0,
            origin_y: 0.0,
            pixels: vec![0],
            content: vec![0],
            surfaces: vec![0],
            split_planes: false,
            live_desktop: false,
            skip_surfaces: false,
            window_active: true,
            accessibility: Accessibility::default(),
            glass: [0.0; 32],
            overlay_bg: Vec::new(),
            has_overlay_bg: false,
            overlay_rect: None,
            overlay_gen: 0,
            glass_z_boost: 0,
            glass_elements: Vec::with_capacity(64),
            controls: Vec::new(),
            hover_zones: Vec::new(),
            continuous_zones: Vec::new(),
            surface_clip: None,
            tile_cols: 1,
            tile_rows: 1,
            ink_tiles: vec![0],
            prev_ink_tiles: vec![1],
            ink_tile_hashes: vec![0],
            ink_all_dirty: true,
            surf_tiles: vec![0],
            prev_surf_tiles: vec![1],
            surf_all_dirty: true,
            writing_surfaces: false,
            dirty_overlay_rect: None,
            overlay_cleared_this_frame: false,
            in_fast_ink_frame: false,
            fonts: [reg, semi, bold, sym, mono],
            atlas: RefCell::new(GlyphAtlas::new()),
        })
    }

    /// Updates target viewport dimensions & HiDPI scale without clearing backing pixel buffers.
    pub fn set_viewport(&mut self, w: u32, h: u32, scale: f32) {
        self.w = w.max(1);
        self.h = h.max(1);
        let sc = scale.clamp(0.5, 4.0);
        if (sc - self.scale).abs() > 0.005 {
            self.scale = sc;
            self.atlas.borrow_mut().clear();
        }
    }

    #[inline(always)]
    fn mark_ink_rect_cmd(&mut self, x0: usize, y0: usize, x1: usize, y1: usize, cmd_hash: u64) {
        if x0 >= x1 || y0 >= y1 {
            return;
        }
        if self.tile_cols > 64 || self.tile_cols == 0 || self.tile_rows == 0 {
            self.ink_all_dirty = true;
            return;
        }
        let max_tx = self.tile_cols - 1;
        let max_ty = self.tile_rows - 1;
        let tx0 = (x0 >> TILE_SHIFT).min(max_tx);
        let tx1 = ((x1 - 1) >> TILE_SHIFT).min(max_tx);
        let ty0 = (y0 >> TILE_SHIFT).min(max_ty);
        let ty1 = ((y1 - 1) >> TILE_SHIFT).min(max_ty);
        if tx0 > tx1 || ty0 > ty1 {
            return;
        }
        let count = tx1 - tx0 + 1;
        let mask = (if count >= 64 {
            !0u64
        } else {
            ((1u64 << count) - 1) << tx0
        }) & valid_tile_row_mask(self.tile_cols);
        for slot in &mut self.ink_tiles[ty0..=ty1] {
            *slot |= mask;
        }
        if !self.writing_surfaces {
            let tcols = self.tile_cols;
            let mix = cmd_hash | 1;
            for ty in ty0..=ty1 {
                let row = ty * tcols;
                for tx in tx0..=tx1 {
                    let h = &mut self.ink_tile_hashes[row + tx];
                    *h = (*h ^ mix).wrapping_mul(0x94d0_49bb_1331_11eb) ^ (*h >> 29);
                    *h |= 1;
                }
            }
        }
    }

    /// Reuses the previously snapshotted `overlay_bg` buffer without re-compositing or re-uploading
    /// to GPU VRAM (used when an open modal's underlying dashboard has not changed).
    pub fn reuse_cached_overlay_bg(&mut self) -> bool {
        let len = (self.w as usize) * (self.h as usize);
        if self.overlay_bg.len() == len && self.dirty_overlay_rect.is_some() {
            self.overlay_rect = self.dirty_overlay_rect;
            self.has_overlay_bg = true;
            self.overlay_cleared_this_frame = true;
            true
        } else {
            false
        }
    }

    fn clear_tiled_plane(
        buf: &mut [u32],
        w: usize,
        h: usize,
        tile_cols: usize,
        tiles: &[u64],
        all_dirty: bool,
    ) {
        if all_dirty || tile_cols > 64 {
            buf.fill(0);
            return;
        }
        let valid_mask = valid_tile_row_mask(tile_cols);
        for (ty, &row_bits) in tiles.iter().enumerate() {
            let mut bits = row_bits & valid_mask;
            if bits == 0 {
                continue;
            }
            let y0 = ty << TILE_SHIFT;
            let y1 = (y0 + TILE_SIZE).min(h);
            while bits != 0 {
                let tx0 = bits.trailing_zeros() as usize;
                let run = (bits >> tx0).trailing_ones() as usize;
                let run_mask = if run >= 64 {
                    !0u64
                } else {
                    ((1u64 << run) - 1) << tx0
                };
                bits &= !run_mask;
                let x0 = tx0 << TILE_SHIFT;
                let x1 = ((tx0 + run) << TILE_SHIFT).min(w);
                if x0 < x1 {
                    for y in y0..y1 {
                        let base = y * w;
                        buf[base + x0..base + x1].fill(0);
                    }
                }
            }
        }
    }

    fn reset_tile_grid(&mut self, w: usize, h: usize) {
        self.tile_cols = w.div_ceil(TILE_SIZE).max(1);
        self.tile_rows = h.div_ceil(TILE_SIZE).max(1);
        self.ink_tiles.resize(self.tile_rows, 0);
        self.ink_tiles.fill(0);
        self.prev_ink_tiles.resize(self.tile_rows, 0);
        self.prev_ink_tiles.fill(0);
        self.ink_tile_hashes.resize(self.tile_cols * self.tile_rows, 0);
        self.ink_tile_hashes.fill(0);
        self.surf_tiles.resize(self.tile_rows, 0);
        self.surf_tiles.fill(0);
        self.prev_surf_tiles.resize(self.tile_rows, 0);
        self.prev_surf_tiles.fill(0);
        self.ink_all_dirty = true;
        self.surf_all_dirty = true;
        self.dirty_overlay_rect = None;
    }

    pub fn begin(&mut self, w: u32, h: u32, scale: f32, bg: u32) {
        self.begin_frame(w, h, scale, bg, true, true);
    }

    /// Starts a new frame, clearing ONLY the planes actually read by the active compositor mode
    /// and ONLY the 64x64 tiles touched by the previous frame.
    pub fn begin_frame(
        &mut self,
        w: u32,
        h: u32,
        scale: f32,
        bg: u32,
        need_content: bool,
        need_surfaces: bool,
    ) {
        let w = w.max(1);
        let h = h.max(1);
        let resized = self.buf_w != w || self.buf_h != h;
        self.w = w;
        self.h = h;
        self.buf_w = w;
        self.buf_h = h;
        let sc = scale.clamp(0.5, 4.0);
        if (sc - self.scale).abs() > 0.005 {
            self.scale = sc;
            self.atlas.borrow_mut().clear();
        }
        self.origin_x = 0.0;
        self.origin_y = 0.0;
        self.glass = [0.0; 32];
        self.has_overlay_bg = false;
        self.overlay_rect = None;
        self.overlay_cleared_this_frame = false;
        self.glass_z_boost = 0;
        self.glass_elements.clear();
        self.controls.clear();
        self.hover_zones.clear();
        self.continuous_zones.clear();
        self.surface_clip = None;

        let (wu, hu) = (w as usize, h as usize);
        let len = wu * hu;
        if resized || self.pixels.len() != len {
            self.pixels.resize(len, 0);
            self.reset_tile_grid(wu, hu);
        }

        if need_content {
            self.in_fast_ink_frame = false;
            self.split_planes = false;
            self.skip_surfaces = false;
            self.pixels.fill(bg | 0xFF00_0000);
            if self.content.len() != len {
                self.content.resize(len, bg | 0xFF00_0000);
            }
            self.content.fill(bg | 0xFF00_0000);
            if self.surfaces.len() != len {
                self.surfaces.resize(len, 0);
                self.surf_all_dirty = true;
            }
            Self::clear_tiled_plane(
                &mut self.surfaces,
                wu,
                hu,
                self.tile_cols,
                &self.surf_tiles,
                self.surf_all_dirty,
            );
            self.surf_tiles.fill(0);
            self.prev_surf_tiles.fill(0);
            self.surf_all_dirty = false;
            self.ink_all_dirty = true;
        } else {
            // Fast live-desktop path: `content` is never uploaded to GPU; clear ONLY dirty ink tiles!
            self.in_fast_ink_frame = true;
            self.split_planes = true;
            self.skip_surfaces = !need_surfaces;

            std::mem::swap(&mut self.prev_ink_tiles, &mut self.ink_tiles);
            Self::clear_tiled_plane(
                &mut self.pixels,
                wu,
                hu,
                self.tile_cols,
                &self.prev_ink_tiles,
                self.ink_all_dirty,
            );
            // Reset tile command hashes ONLY on previously drawn tiles (~0.1 us)
            if self.ink_all_dirty || self.tile_cols > 64 {
                self.ink_tile_hashes.fill(0);
            } else {
                let tcols = self.tile_cols;
                let valid_mask = valid_tile_row_mask(tcols);
                for (ty, &row_bits) in self.prev_ink_tiles.iter().enumerate() {
                    let mut bits = row_bits & valid_mask;
                    while bits != 0 {
                        let tx = bits.trailing_zeros() as usize;
                        bits &= bits - 1;
                        self.ink_tile_hashes[ty * tcols + tx] = 0;
                    }
                }
            }
            self.ink_tiles.fill(0);
            self.ink_all_dirty = self.tile_cols > 64;

            if need_surfaces {
                if self.surfaces.len() != len {
                    self.surfaces.resize(len, 0);
                    self.surf_all_dirty = true;
                }
                std::mem::swap(&mut self.prev_surf_tiles, &mut self.surf_tiles);
                Self::clear_tiled_plane(
                    &mut self.surfaces,
                    wu,
                    hu,
                    self.tile_cols,
                    &self.prev_surf_tiles,
                    self.surf_all_dirty,
                );
                self.surf_tiles.fill(0);
                self.surf_all_dirty = self.tile_cols > 64;
            }
        }
    }

    /// Restricts subsequent `surfaces` writes (`rounded()` on split planes) to logical rect `r`.
    pub fn set_surface_clip(&mut self, r: Rect) {
        let x0 = self.sx(r.x + self.origin_x).clamp(0, self.w as i32) as usize;
        let y0 = self.sx(r.y + self.origin_y).clamp(0, self.h as i32) as usize;
        let x1 = self
            .sx(r.x + r.w + self.origin_x)
            .clamp(0, self.w as i32) as usize;
        let y1 = self
            .sx(r.y + r.h + self.origin_y)
            .clamp(0, self.h as i32) as usize;
        self.surface_clip = Some((x0, y0, x1, y1));
    }

    /// Disables further CPU writes into `surfaces` for the remainder of the current frame
    /// (called right after `snapshot_backdrop_region` when `live_desktop` is active).
    pub fn disable_surfaces(&mut self) {
        self.skip_surfaces = true;
        self.surface_clip = None;
    }

    /// Snapshots the underlay (`pixels` -> `content`) and starts the translucent surface + crisp ink pass.
    pub fn begin_ink_layer(&mut self, split: bool) {
        if self.in_fast_ink_frame {
            self.split_planes = split;
            return;
        }
        let len = (self.w as usize) * (self.h as usize);
        if self.content.len() != len {
            self.content.resize(len, 0);
        }
        std::mem::swap(&mut self.content, &mut self.pixels);
        self.pixels.fill(0);
        self.ink_tiles.fill(0);
        self.prev_ink_tiles.fill(valid_tile_row_mask(self.tile_cols));
        self.ink_all_dirty = true;
        if self.surfaces.len() == len {
            Self::clear_tiled_plane(
                &mut self.surfaces,
                self.w as usize,
                self.h as usize,
                self.tile_cols,
                &self.surf_tiles,
                self.surf_all_dirty,
            );
            self.surf_tiles.fill(0);
            self.surf_all_dirty = false;
        }
        self.split_planes = split;
    }

    pub fn size(&self) -> (usize, usize) {
        (self.w as usize, self.h as usize)
    }

    pub fn scale(&self) -> f32 {
        self.scale
    }

    pub fn register(&mut self, r: Rect) {
        self.controls.push(Rect::new(
            r.x + self.origin_x,
            r.y + self.origin_y,
            r.w,
            r.h,
        ));
    }

    pub fn register_hover_zone(&mut self, r: Rect) {
        self.hover_zones.push(Rect::new(
            r.x + self.origin_x,
            r.y + self.origin_y,
            r.w,
            r.h,
        ));
    }

    pub fn register_continuous_zone(&mut self, r: Rect) {
        self.continuous_zones.push(Rect::new(
            r.x + self.origin_x,
            r.y + self.origin_y,
            r.w,
            r.h,
        ));
    }

    /// Computes a compact 64-bit fingerprint of which interactive/hoverable UI elements contain
    /// `(mx, my)`. When two cursor positions share the exact same signature, no CPU redraw is
    /// required (only the ~1.5 us GPU pointer-light uniform update!).
    pub fn hover_signature(&self, mx: f32, my: f32, rail_w: f32, header_h: f32) -> u64 {
        let lw = self.w as f32 / self.scale.max(0.5);
        let lh = self.h as f32 / self.scale.max(0.5);
        if mx < 0.0 || my < 0.0 || mx > lw || my > lh {
            return 0;
        }
        let mut h = 0xcbf2_9ce4_8422_2325u64;
        let mut mix = |v: u64| {
            h = (h ^ v).wrapping_mul(0x94d0_49bb_1331_11eb) ^ (h >> 29);
        };
        let in_rail = u64::from(mx <= rail_w);
        let in_hdr = u64::from(my < header_h);
        mix(1 | (in_rail << 1) | (in_hdr << 2));
        for (i, r) in self.controls.iter().enumerate() {
            if r.contains(mx, my) {
                mix(0x1000_0000 | i as u64);
            }
        }
        for (i, r) in self.hover_zones.iter().enumerate() {
            if r.contains(mx, my) {
                mix(0x2000_0000 | i as u64);
            }
        }
        for (i, el) in self.glass_elements.iter().enumerate() {
            let [x, y, w, hh] = el.rect;
            if mx >= x && mx <= x + w && my >= y && my <= y + hh {
                mix(0x3000_0000 | i as u64);
            }
        }
        for (i, r) in self.continuous_zones.iter().enumerate() {
            if r.contains(mx, my) {
                mix(0x4000_0000
                    | ((i as u64) << 40)
                    | (((mx.round() as i32 as u32) as u64) << 20)
                    | (my.round() as i32 as u32) as u64);
            }
        }
        h | 1
    }

    /// Registers an interactive or structural UI surface for `MasterKPG/rust-glass` D3D11 optics.
    #[allow(clippy::too_many_arguments)]
    pub fn push_glass(
        &mut self,
        r: Rect,
        radius: f32,
        corner: GlassCorner,
        kind: GlassKind,
        z_layer: u8,
        tint_rgb: u32,
        tint_strength: f32,
        hover: f32,
        pressed: f32,
        active: f32,
        bevel_scale: f32,
    ) {
        if r.w <= 1.0 || r.h <= 1.0 || self.glass_elements.len() >= MAX_GLASS_ELEMENTS {
            return;
        }
        let ch = |shift: u32| f32::from(((tint_rgb >> shift) & 0xFF) as u8) / 255.0;
        self.glass_elements.push(GlassElement {
            rect: [r.x + self.origin_x, r.y + self.origin_y, r.w, r.h],
            shape: [
                radius.max(0.0),
                f32::from(corner as u8),
                f32::from(kind as u8),
                f32::from(z_layer.saturating_add(self.glass_z_boost)),
            ],
            tint: [ch(16), ch(8), ch(0), tint_strength.clamp(0.0, 1.0)],
            state: [
                hover.clamp(0.0, 1.0),
                pressed.clamp(0.0, 1.0),
                active.clamp(0.0, 1.0),
                bevel_scale.clamp(0.25, 2.5),
            ],
        });
    }

    fn prepare_overlay_bg(
        &mut self,
        x0: usize,
        y0: usize,
        x1: usize,
        y1: usize,
        overwrites_all: bool,
    ) {
        let w = self.w as usize;
        let h = self.h as usize;
        let len = w * h;
        if self.overlay_bg.len() != len {
            self.overlay_bg.resize(len, 0);
            self.overlay_bg.fill(0);
            self.dirty_overlay_rect = None;
            self.overlay_cleared_this_frame = true;
        } else if !self.overlay_cleared_this_frame {
            if let Some((dx0, dy0, dx1, dy1)) = self.dirty_overlay_rect {
                let fully_covered =
                    overwrites_all && x0 <= dx0 && y0 <= dy0 && x1 >= dx1 && y1 >= dy1;
                if !fully_covered {
                    let cy0 = dy0.min(h);
                    let cy1 = dy1.min(h);
                    let cx0 = dx0.min(w);
                    let cx1 = dx1.min(w);
                    if cx0 < cx1 {
                        for y in cy0..cy1 {
                            let base = y * w;
                            self.overlay_bg[base + cx0..base + cx1].fill(0);
                        }
                    }
                }
            }
            self.dirty_overlay_rect = None;
            self.overlay_cleared_this_frame = true;
        }
        if x0 < x1 && y0 < y1 {
            self.overlay_rect = Some(match self.overlay_rect {
                Some((ox0, oy0, ox1, oy1)) => (ox0.min(x0), oy0.min(y0), ox1.max(x1), oy1.max(y1)),
                None => (x0, y0, x1, y1),
            });
            self.dirty_overlay_rect = self.overlay_rect;
        }
        self.has_overlay_bg = true;
        self.overlay_gen = self.overlay_gen.wrapping_add(1).max(1);
    }

    /// Fused modal backdrop snapshot + rounded ink cutout in ONE single L1-cache-hot pass.
    /// Snapshots `surfaces` + `pixels` inside `region` into `overlay_bg` (and `content` when not
    /// in fast live-desktop mode), while simultaneously clearing `pixels` inside the rounded rect.
    pub fn snapshot_and_cut_modal(&mut self, region: Rect, radius: f32, do_snapshot: bool) {
        let sc = self.scale;
        let left = (region.x + self.origin_x) * sc;
        let right = (region.x + region.w + self.origin_x) * sc;
        let top = (region.y + self.origin_y) * sc;
        let bottom = (region.y + region.h + self.origin_y) * sc;
        let rad = radius.max(0.0).min(region.h.min(region.w) * 0.5) * sc;
        let rad_sq = rad * rad;
        let bx0 = left.floor().clamp(0.0, self.w as f32) as usize;
        let by0 = top.floor().clamp(0.0, self.h as f32) as usize;
        let bx1 = right.ceil().clamp(0.0, self.w as f32) as usize;
        let by1 = bottom.ceil().clamp(0.0, self.h as f32) as usize;
        if do_snapshot {
            self.prepare_overlay_bg(bx0, by0, bx1, by1, true);
        }
        if bx0 >= bx1 || by0 >= by1 {
            return;
        }
        if !do_snapshot || !self.in_fast_ink_frame {
            if do_snapshot {
                self.snapshot_backdrop_region(region);
            }
            self.cut_ink(region, radius);
            return;
        }

        let ch = cmd_hash4(0x01, bx0, by0, bx1, by1, radius.to_bits(), 0);
        self.mark_ink_rect_cmd(bx0, by0, bx1, by1, ch);
        let w = self.w as usize;
        let len = w * (self.h as usize);
        let has_surf = self.surfaces.len() == len;
        let clear_surf = !self.skip_surfaces && has_surf;
        let surf_alpha_scale = self.glass[4].clamp(0.18, 0.85);
        let scale_q8 = (surf_alpha_scale * 256.0).round() as u32;

        for y in by0..by1 {
            let py = y as f32 + 0.5;
            let dy = (top + rad - py).max(py - bottom + rad).max(0.0);
            let inset = if dy > 0.0 {
                rad - (rad_sq - dy * dy).max(0.0).sqrt()
            } else {
                0.0
            };
            let cx0 = (left + inset).floor().clamp(bx0 as f32, bx1 as f32) as usize;
            let cx1 = (right - inset).ceil().clamp(bx0 as f32, bx1 as f32) as usize;
            let base = y * w;
            let ov_row = &mut self.overlay_bg[base + bx0..base + bx1];
            let px_row = &mut self.pixels[base + bx0..base + bx1];

            if has_surf {
                let sf_row = &mut self.surfaces[base + bx0..base + bx1];
                for ((ov, s), ink) in ov_row.iter_mut().zip(sf_row.iter()).zip(px_row.iter()) {
                    let sv = *s;
                    let iv = *ink;
                    if iv == 0 {
                        if sv == 0 {
                            *ov = 0;
                        } else {
                            let sa = (((sv >> 24) * scale_q8 + 128) >> 8).min(255);
                            *ov = if sa > 0 {
                                (sv & 0x00FF_FFFF) | (sa << 24)
                            } else {
                                0
                            };
                        }
                    } else {
                        let ia = (iv >> 24) as u8;
                        if ia == 255 {
                            *ov = iv;
                        } else {
                            let base_ov = if sv != 0 {
                                let sa = (((sv >> 24) * scale_q8 + 128) >> 8).min(255);
                                if sa > 0 {
                                    (sv & 0x00FF_FFFF) | (sa << 24)
                                } else {
                                    0
                                }
                            } else {
                                0
                            };
                            *ov = blend_px(base_ov, iv, ia);
                        }
                    }
                }
                if cx0 < cx1 {
                    let rx0 = cx0 - bx0;
                    let rx1 = cx1 - bx0;
                    px_row[rx0..rx1].fill(0);
                    if clear_surf {
                        sf_row[rx0..rx1].fill(0);
                    }
                }
            } else {
                ov_row.copy_from_slice(px_row);
                if cx0 < cx1 {
                    px_row[cx0 - bx0..cx1 - bx0].fill(0);
                }
            }
        }
    }

    /// Composites the currently rendered dashboard (`content` + `surfaces` + `pixels`) into `content`
    /// and into straight-alpha `overlay_bg` strictly inside `region` (the elevated modal + refraction
    /// margin) so modals refract both the live dashboard AND desktop without ghosting outside chrome.
    pub fn snapshot_backdrop_region(&mut self, region: Rect) {
        let x0 = self.sx(region.x + self.origin_x).clamp(0, self.w as i32) as usize;
        let y0 = self.sx(region.y + self.origin_y).clamp(0, self.h as i32) as usize;
        let x1 = self
            .sx(region.x + region.w + self.origin_x)
            .clamp(0, self.w as i32) as usize;
        let y1 = self
            .sx(region.y + region.h + self.origin_y)
            .clamp(0, self.h as i32) as usize;
        self.prepare_overlay_bg(x0, y0, x1, y1, true);
        if x0 >= x1 || y0 >= y1 {
            return;
        }
        let w = self.w as usize;
        let len = w * (self.h as usize);
        let has_surf = self.surfaces.len() == len;
        let surf_alpha_scale = self.glass[4].clamp(0.18, 0.85);
        let scale_q8 = (surf_alpha_scale * 256.0).round() as u32;

        if self.in_fast_ink_frame {
            // Live desktop mode: `content` is never read by GPU; write ONLY `overlay_bg`!
            for y in y0..y1 {
                let base = y * w;
                let ov_row = &mut self.overlay_bg[base + x0..base + x1];
                let px_row = &self.pixels[base + x0..base + x1];
                if has_surf {
                    let sf_row = &self.surfaces[base + x0..base + x1];
                    for ((ov, &s), &ink) in ov_row.iter_mut().zip(sf_row).zip(px_row) {
                        if ink == 0 {
                            if s == 0 {
                                *ov = 0;
                            } else {
                                let sa = (((s >> 24) * scale_q8 + 128) >> 8).min(255);
                                *ov = if sa > 0 {
                                    (s & 0x00FF_FFFF) | (sa << 24)
                                } else {
                                    0
                                };
                            }
                        } else {
                            let ia = (ink >> 24) as u8;
                            if ia == 255 {
                                *ov = ink;
                            } else {
                                let base_ov = if s != 0 {
                                    let sa = (((s >> 24) * scale_q8 + 128) >> 8).min(255);
                                    if sa > 0 {
                                        (s & 0x00FF_FFFF) | (sa << 24)
                                    } else {
                                        0
                                    }
                                } else {
                                    0
                                };
                                *ov = blend_px(base_ov, ink, ia);
                            }
                        }
                    }
                } else {
                    ov_row.copy_from_slice(px_row);
                }
            }
            return;
        }

        if self.content.len() != len {
            return;
        }
        for y in y0..y1 {
            let row = y * w;
            for x in x0..x1 {
                let i = row + x;
                let mut c = self.content[i] | 0xFF00_0000;
                let mut ov = 0u32;
                if has_surf {
                    let s = self.surfaces[i];
                    if s != 0 {
                        let sa = ((((s >> 24) * scale_q8 + 128) >> 8).min(255)) as u8;
                        if sa > 0 {
                            c = blend_px(c, s, sa);
                            ov = (s & 0x00FF_FFFF) | (u32::from(sa) << 24);
                        }
                    }
                }
                let ink = self.pixels[i];
                let ia = (ink >> 24) as u8;
                if ia == 255 {
                    c = ink;
                    ov = ink | 0xFF00_0000;
                } else if ia > 0 {
                    c = blend_px(c, ink, ia);
                    ov = blend_px(ov, ink, ia);
                }
                self.content[i] = c | 0xFF00_0000;
                self.overlay_bg[i] = ov;
            }
        }
    }

    /// Composites a rectangular region of `pixels` into `content` and `overlay_bg` so the chart
    /// magnifying loupe refracts and magnifies live curves, drop bars, and grid lines over the desktop.
    pub fn snapshot_rect_to_content(&mut self, r: Rect) {
        let x0 = self.sx(r.x + self.origin_x).clamp(0, self.w as i32) as usize;
        let y0 = self.sx(r.y + self.origin_y).clamp(0, self.h as i32) as usize;
        let x1 = self
            .sx(r.x + r.w + self.origin_x)
            .clamp(0, self.w as i32) as usize;
        let y1 = self
            .sx(r.y + r.h + self.origin_y)
            .clamp(0, self.h as i32) as usize;
        self.prepare_overlay_bg(x0, y0, x1, y1, false);
        if x0 >= x1 || y0 >= y1 {
            return;
        }
        let w = self.w as usize;
        if self.in_fast_ink_frame {
            for y in y0..y1 {
                let base = y * w;
                let ov_row = &mut self.overlay_bg[base + x0..base + x1];
                let px_row = &self.pixels[base + x0..base + x1];
                for (ov, &ink) in ov_row.iter_mut().zip(px_row) {
                    if (ink >> 24) > 0 {
                        *ov = ink;
                    }
                }
            }
            return;
        }
        let len = w * (self.h as usize);
        if self.content.len() != len {
            return;
        }
        for y in y0..y1 {
            let row = y * w;
            for x in x0..x1 {
                let idx = row + x;
                let ink = self.pixels[idx];
                let ia = (ink >> 24) as u8;
                if ia > 0 {
                    let base = self.content[idx] | 0xFF00_0000;
                    self.content[idx] = if ia == 255 {
                        ink | 0xFF00_0000
                    } else {
                        blend_px(base, ink, ia) | 0xFF00_0000
                    };
                    self.overlay_bg[idx] = ink;
                }
            }
        }
    }

    /// Soft ambient luminance glow drawn into the underlay `content` buffer so every curved glass
    /// element has subtle internal light to refract even on quiet dark/light pages.
    pub fn ambient_wash(&mut self, cx: f32, cy: f32, radius: f32, rgb: u32, max_alpha: u8) {
        if radius <= 1.0 || max_alpha == 0 {
            return;
        }
        let sc = self.scale;
        let pcx = (cx + self.origin_x) * sc;
        let pcy = (cy + self.origin_y) * sc;
        let pr = radius * sc;
        let inv_r2 = 1.0 / (pr * pr).max(1.0);
        let x0 = (pcx - pr).floor().clamp(0.0, self.w as f32) as usize;
        let y0 = (pcy - pr).floor().clamp(0.0, self.h as f32) as usize;
        let x1 = (pcx + pr).ceil().clamp(0.0, self.w as f32) as usize;
        let y1 = (pcy + pr).ceil().clamp(0.0, self.h as f32) as usize;
        let w = self.w as usize;
        let a_max = f32::from(max_alpha);
        for y in y0..y1 {
            let dy = (y as f32 + 0.5) - pcy;
            let dy2 = dy * dy;
            let row = y * w;
            for x in x0..x1 {
                let dx = (x as f32 + 0.5) - pcx;
                let d2 = (dx * dx + dy2) * inv_r2;
                if d2 < 1.0 {
                    let f = 1.0 - d2;
                    let a = (f * f * a_max).round() as u8;
                    if a > 0 {
                        self.pixels[row + x] = blend_px(self.pixels[row + x], rgb, a);
                    }
                }
            }
        }
    }

    fn sx(&self, v: f32) -> i32 {
        (v * self.scale).round() as i32
    }

    /// Always draws directly onto the semantic ink plane (for gauge bars, status dots, hairlines).
    pub fn fill_ink(&mut self, r: Rect, rgb: u32, alpha: u8) {
        self.fill_plane(r, rgb, alpha);
    }

    fn fill_plane(&mut self, r: Rect, rgb: u32, alpha: u8) {
        if r.w <= 0.0 || r.h <= 0.0 || alpha == 0 {
            return;
        }
        let x0 = self.sx(r.x + self.origin_x).clamp(0, self.w as i32) as usize;
        let y0 = self.sx(r.y + self.origin_y).clamp(0, self.h as i32) as usize;
        let x1 = self
            .sx(r.x + self.origin_x + r.w)
            .clamp(0, self.w as i32) as usize;
        let y1 = self
            .sx(r.y + self.origin_y + r.h)
            .clamp(0, self.h as i32) as usize;
        if x0 >= x1 || y0 >= y1 {
            return;
        }
        let ch = cmd_hash4(0x02, x0, y0, x1, y1, rgb, u32::from(alpha));
        self.mark_ink_rect_cmd(x0, y0, x1, y1, ch);
        let w = self.w as usize;
        if alpha == 255 {
            let opaque = rgb | 0xFF00_0000;
            for y in y0..y1 {
                self.pixels[y * w + x0..y * w + x1].fill(opaque);
            }
        } else {
            let pre = (rgb & 0x00FF_FFFF) | (u32::from(alpha) << 24);
            for y in y0..y1 {
                for px in &mut self.pixels[y * w + x0..y * w + x1] {
                    *px = if *px == 0 {
                        pre
                    } else {
                        blend_px(*px, rgb, alpha)
                    };
                }
            }
        }
    }

    fn rect_layer(
        &mut self,
        r: Rect,
        radius: f32,
        width: f32,
        rgb: u32,
        alpha: u8,
        clip: Option<(usize, usize, usize, usize)>,
    ) {
        if r.w <= 0.0 || r.h <= 0.0 || alpha == 0 {
            return;
        }
        let sc = self.scale;
        let left = (r.x + self.origin_x) * sc;
        let right = (r.x + r.w + self.origin_x) * sc;
        let top = (r.y + self.origin_y) * sc;
        let bottom = (r.y + r.h + self.origin_y) * sc;
        let rad = radius.max(0.0).min(r.h.min(r.w) * 0.5) * sc;
        let stroke = (width * sc).max(0.0);
        let y0 = top.floor().clamp(0.0, self.h as f32) as usize;
        let y1 = bottom.ceil().clamp(0.0, self.h as f32) as usize;
        let bx0 = left.floor().clamp(0.0, self.w as f32) as usize;
        let bx1 = right.ceil().clamp(0.0, self.w as f32) as usize;
        let (y0, y1, clip_x0, clip_x1) = if let Some((cx0, cy0, cx1, cy1)) = clip {
            (y0.max(cy0), y1.min(cy1), cx0, cx1)
        } else {
            (y0, y1, 0, self.w as usize)
        };
        let bx0 = bx0.max(clip_x0);
        let bx1 = bx1.min(clip_x1);
        if y0 >= y1 || bx0 >= bx1 {
            return;
        }
        let ch = cmd_hash4(
            0x03,
            bx0,
            y0,
            bx1,
            y1,
            rgb ^ radius.to_bits().rotate_left(7),
            u32::from(alpha) | (width.to_bits() << 8),
        );
        self.mark_ink_rect_cmd(bx0, y0, bx1, y1, ch);
        let rad_sq = rad * rad;
        let inner = (rad - stroke).max(0.0);
        let inner_sq = inner * inner;
        let max_rad_stroke = rad.max(stroke);
        let opaque = rgb | 0xFF00_0000;
        let pre = (rgb & 0x00FF_FFFF) | (u32::from(alpha) << 24);
        let a_f = f32::from(alpha);
        let w = self.w as usize;
        for y in y0..y1 {
            let row = y * w;
            let py = y as f32 + 0.5;
            let dy = (top + rad - py).max(py - bottom + rad).max(0.0);
            let inset = if dy > 0.0 {
                rad - (rad_sq - dy * dy).max(0.0).sqrt()
            } else {
                0.0
            };
            let x0 = ((left + inset).floor().clamp(0.0, self.w as f32) as usize).max(clip_x0);
            let x1 = ((right - inset).ceil().clamp(0.0, self.w as f32) as usize).min(clip_x1);
            if x1 <= x0 {
                continue;
            }
            let edge = (py - top).min(bottom - py);
            let hollow = stroke > 0.0 && edge > stroke;
            let cut = if hollow {
                if dy > 0.0 {
                    max_rad_stroke - (inner_sq - dy * dy).max(0.0).sqrt()
                } else {
                    stroke
                }
            } else {
                0.0
            };
            let span = &mut self.pixels[row + x0..row + x1];
            let mut margin = span.len();
            if !hollow && span.len() > 2 && edge >= 0.5 {
                let last = span.len() - 1;
                let full = &mut span[1..last];
                if alpha == 255 {
                    full.fill(opaque);
                } else {
                    for px in full {
                        *px = if *px == 0 {
                            pre
                        } else {
                            blend_px(*px, rgb, alpha)
                        };
                    }
                }
                margin = 1;
            } else if hollow {
                margin = ((cut - inset + 1.5).ceil() as usize).min(span.len());
            }
            let end = span.len().saturating_sub(margin).max(margin);
            for dx in (0..margin).chain(end..span.len()) {
                let x = (x0 + dx) as f32 + 0.5;
                let offset = (x - left).min(right - x);
                let mut cov = (offset - inset + 0.5)
                    .clamp(0.0, 1.0)
                    .min((edge + 0.5).clamp(0.0, 1.0));
                if hollow {
                    cov = cov.min((cut - offset + 0.5).clamp(0.0, 1.0));
                }
                if cov > 0.0 {
                    let a = (cov * a_f + 0.5) as u8;
                    if a == 255 {
                        span[dx] = opaque;
                    } else if a > 0 {
                        span[dx] = blend_px(span[dx], rgb, a);
                    }
                }
            }
        }
    }

    pub fn rounded(&mut self, r: Rect, radius: f32, rgb: u32, alpha: u8) {
        if self.split_planes && r.w.min(r.h) > 2.5 {
            if self.skip_surfaces {
                return;
            }
            let clip = self.surface_clip;
            self.writing_surfaces = true;
            std::mem::swap(&mut self.pixels, &mut self.surfaces);
            std::mem::swap(&mut self.ink_tiles, &mut self.surf_tiles);
            self.rect_layer(r, radius, 0.0, rgb, alpha, clip);
            std::mem::swap(&mut self.pixels, &mut self.surfaces);
            std::mem::swap(&mut self.ink_tiles, &mut self.surf_tiles);
            self.writing_surfaces = false;
            return;
        }
        self.rect_layer(r, radius, 0.0, rgb, alpha, None);
    }

    /// Rounded fill directly onto the semantic ink layer (used for data bars, pills, status badges).
    pub fn rounded_ink(&mut self, r: Rect, radius: f32, rgb: u32, alpha: u8) {
        self.rect_layer(r, radius, 0.0, rgb, alpha, None);
    }

    /// Clears underlying ink & surface pixels inside a rounded modal rectangle so
    /// translucent Liquid Glass popups never have background text bleeding through.
    pub fn cut_ink(&mut self, r: Rect, radius: f32) {
        let sc = self.scale;
        let left = (r.x + self.origin_x) * sc;
        let right = (r.x + r.w + self.origin_x) * sc;
        let top = (r.y + self.origin_y) * sc;
        let bottom = (r.y + r.h + self.origin_y) * sc;
        let rad = radius.max(0.0).min(r.h.min(r.w) * 0.5) * sc;
        let rad_sq = rad * rad;
        let y0 = top.floor().clamp(0.0, self.h as f32) as usize;
        let y1 = bottom.ceil().clamp(0.0, self.h as f32) as usize;
        let bx0 = left.floor().clamp(0.0, self.w as f32) as usize;
        let bx1 = right.ceil().clamp(0.0, self.w as f32) as usize;
        let w = self.w as usize;
        let clear_surf = !self.skip_surfaces && self.surfaces.len() == w * (self.h as usize);
        let tiled_skip = self.in_fast_ink_frame && !self.ink_all_dirty && self.tile_cols <= 64 && !clear_surf;
        for y in y0..y1 {
            let py = y as f32 + 0.5;
            let dy = (top + rad - py).max(py - bottom + rad).max(0.0);
            let inset = if dy > 0.0 {
                rad - (rad_sq - dy * dy).max(0.0).sqrt()
            } else {
                0.0
            };
            let x0 = (left + inset).floor().clamp(0.0, self.w as f32) as usize;
            let x1 = (right - inset).ceil().clamp(0.0, self.w as f32) as usize;
            if x1 > x0 {
                let row = y * w;
                if tiled_skip {
                    let ty = y >> TILE_SHIFT;
                    let valid_mask = valid_tile_row_mask(self.tile_cols);
                    let mut bits = self.ink_tiles[ty] & valid_mask;
                    let tx0 = (x0 >> TILE_SHIFT).min(self.tile_cols.saturating_sub(1));
                    let tx1 = ((x1 - 1) >> TILE_SHIFT).min(self.tile_cols.saturating_sub(1));
                    let cnt = tx1 - tx0 + 1;
                    let rmask = if cnt >= 64 { !0u64 } else { ((1u64 << cnt) - 1) << tx0 };
                    bits &= rmask;
                    while bits != 0 {
                        let t = bits.trailing_zeros() as usize;
                        let run = (bits >> t).trailing_ones() as usize;
                        let m = if run >= 64 { !0u64 } else { ((1u64 << run) - 1) << t };
                        bits &= !m;
                        let sx0 = (t << TILE_SHIFT).max(x0);
                        let sx1 = ((t + run) << TILE_SHIFT).min(x1);
                        if sx0 < sx1 {
                            self.pixels[row + sx0..row + sx1].fill(0);
                        }
                    }
                } else {
                    self.pixels[row + x0..row + x1].fill(0);
                    if clear_surf {
                        self.surfaces[row + x0..row + x1].fill(0);
                    }
                }
            }
        }
        if bx0 < bx1 && y0 < y1 {
            let ch = cmd_hash4(0x04, bx0, y0, bx1, y1, radius.to_bits(), 0);
            self.mark_ink_rect_cmd(bx0, y0, bx1, y1, ch);
        }
    }

    /// Renders a rounded 2D Saturation (x) × Value/Brightness (y) color picker canvas into crisp ink.
    pub fn hsv_square(&mut self, r: Rect, hue_deg: f32, radius: f32) {
        let sc = self.scale;
        let left = (r.x + self.origin_x) * sc;
        let right = (r.x + r.w + self.origin_x) * sc;
        let top = (r.y + self.origin_y) * sc;
        let bottom = (r.y + r.h + self.origin_y) * sc;
        let rad = radius.max(0.0).min(r.h.min(r.w) * 0.5) * sc;
        let y0 = top.floor().clamp(0.0, self.h as f32) as usize;
        let y1 = bottom.ceil().clamp(0.0, self.h as f32) as usize;
        let bx0 = left.floor().clamp(0.0, self.w as f32) as usize;
        let bx1 = right.ceil().clamp(0.0, self.w as f32) as usize;
        let ch = cmd_hash4(0x05, bx0, y0, bx1, y1, hue_deg.to_bits(), radius.to_bits());
        self.mark_ink_rect_cmd(bx0, y0, bx1, y1, ch);
        let w = self.w as usize;
        let span_x = (right - left).max(1.0);
        let span_y = (bottom - top).max(1.0);
        for y in y0..y1 {
            let py = y as f32 + 0.5;
            let dy = (top + rad - py).max(py - bottom + rad).max(0.0);
            let inset = rad - (rad * rad - dy * dy).max(0.0).sqrt();
            let x0 = (left + inset).floor().clamp(0.0, self.w as f32) as usize;
            let x1 = (right - inset).ceil().clamp(0.0, self.w as f32) as usize;
            if x1 <= x0 {
                continue;
            }
            let edge = (py - top).min(bottom - py);
            let val = (1.0 - (py - top) / span_y).clamp(0.0, 1.0);
            let row = y * w;
            for x in x0..x1 {
                let px = x as f32 + 0.5;
                let sat = ((px - left) / span_x).clamp(0.0, 1.0);
                let rgb = crate::theme::hsv_to_rgb(hue_deg, sat, val);
                let offset = (px - left).min(right - px);
                let cov = (offset - inset + 0.5)
                    .clamp(0.0, 1.0)
                    .min((edge + 0.5).clamp(0.0, 1.0));
                if cov >= 0.99 {
                    self.pixels[row + x] = rgb | 0xFF00_0000;
                } else if cov > 0.0 {
                    self.pixels[row + x] =
                        blend_px(self.pixels[row + x], rgb, (cov * 255.0).round() as u8);
                }
            }
        }
    }

    /// Renders a rounded horizontal 0°..360° rainbow Hue spectrum bar into crisp ink.
    pub fn hue_bar(&mut self, r: Rect, radius: f32, start_deg: f32) {
        let sc = self.scale;
        let left = (r.x + self.origin_x) * sc;
        let right = (r.x + r.w + self.origin_x) * sc;
        let top = (r.y + self.origin_y) * sc;
        let bottom = (r.y + r.h + self.origin_y) * sc;
        let rad = radius.max(0.0).min(r.h.min(r.w) * 0.5) * sc;
        let y0 = top.floor().clamp(0.0, self.h as f32) as usize;
        let y1 = bottom.ceil().clamp(0.0, self.h as f32) as usize;
        let bx0 = left.floor().clamp(0.0, self.w as f32) as usize;
        let bx1 = right.ceil().clamp(0.0, self.w as f32) as usize;
        let ch = cmd_hash4(0x06, bx0, y0, bx1, y1, start_deg.to_bits(), radius.to_bits());
        self.mark_ink_rect_cmd(bx0, y0, bx1, y1, ch);
        let w = self.w as usize;
        let span_x = (right - left).max(1.0);
        for y in y0..y1 {
            let py = y as f32 + 0.5;
            let dy = (top + rad - py).max(py - bottom + rad).max(0.0);
            let inset = rad - (rad * rad - dy * dy).max(0.0).sqrt();
            let x0 = (left + inset).floor().clamp(0.0, self.w as f32) as usize;
            let x1 = (right - inset).ceil().clamp(0.0, self.w as f32) as usize;
            if x1 <= x0 {
                continue;
            }
            let edge = (py - top).min(bottom - py);
            let row = y * w;
            for x in x0..x1 {
                let px = x as f32 + 0.5;
                let frac = ((px - left) / span_x).clamp(0.0, 1.0);
                let rgb = crate::theme::hsv_to_rgb(start_deg + frac * 360.0, 0.92, 0.98);
                let offset = (px - left).min(right - px);
                let cov = (offset - inset + 0.5)
                    .clamp(0.0, 1.0)
                    .min((edge + 0.5).clamp(0.0, 1.0));
                if cov >= 0.99 {
                    self.pixels[row + x] = rgb | 0xFF00_0000;
                } else if cov > 0.0 {
                    self.pixels[row + x] =
                        blend_px(self.pixels[row + x], rgb, (cov * 255.0).round() as u8);
                }
            }
        }
    }

    /// Diagonal hatched rounded fill for pre-tracking `Prior` quota spans.
    pub fn hatched_ink(&mut self, r: Rect, base: u32, stripe: u32) {
        self.fill_plane(r, base, 255);
        let sc = self.scale;
        let x0 = self.sx(r.x + self.origin_x).clamp(0, self.w as i32) as usize;
        let y0 = self.sx(r.y + self.origin_y).clamp(0, self.h as i32) as usize;
        let x1 = self
            .sx(r.x + self.origin_x + r.w)
            .clamp(0, self.w as i32) as usize;
        let y1 = self
            .sx(r.y + self.origin_y + r.h)
            .clamp(0, self.h as i32) as usize;
        if x0 >= x1 || y0 >= y1 {
            return;
        }
        let step = (6.0 * sc).round().max(4.0) as usize;
        let w = self.w as usize;
        let px_col = stripe | 0xFF00_0000;
        for (ry, y) in (y0..y1).enumerate() {
            let row = &mut self.pixels[y * w..y * w + w];
            for (px, slot) in row[x0..x1].iter_mut().enumerate() {
                if (x0 + px + ry) % step < 2 {
                    *slot = px_col;
                }
            }
        }
    }

    pub fn ring(&mut self, r: Rect, radius: f32, width: f32, rgb: u32) {
        self.rect_layer(r, radius, width, rgb, 255, None);
    }

    pub fn ring_alpha(&mut self, r: Rect, radius: f32, width: f32, rgb: u32, alpha: u8) {
        self.rect_layer(r, radius, width, rgb, alpha, None);
    }

    pub fn dot(&mut self, cx: f32, cy: f32, radius: f32, rgb: u32) {
        let r = Rect::new(cx - radius, cy - radius, 2.0 * radius, 2.0 * radius);
        self.rect_layer(r, radius, 0.0, rgb, 255, None);
    }

    pub fn line(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, width: f32, rgb: u32) {
        self.polyline(&[(x1, y1), (x2, y2)], width, rgb, false);
    }

    /// Zero-allocation analytical AA capsule segment rasterizer with scanline X-clamping.
    #[allow(clippy::too_many_arguments)]
    fn draw_aa_segment(
        &mut self,
        ax: f32,
        ay: f32,
        bx: f32,
        by: f32,
        hr: f32,
        rgb: u32,
    ) {
        let pad = hr + 1.0;
        let wf = self.w as f32;
        let hf = self.h as f32;
        let y0 = (ay.min(by) - pad).floor().clamp(0.0, hf) as usize;
        let y1 = (ay.max(by) + pad).ceil().clamp(0.0, hf) as usize;
        let x_min = (ax.min(bx) - pad).floor().clamp(0.0, wf);
        let x_max = (ax.max(bx) + pad).ceil().clamp(0.0, wf);
        if y0 >= y1 || x_min >= x_max {
            return;
        }
        let ch = cmd_hash4(
            0x07,
            x_min as usize,
            y0,
            x_max as usize,
            y1,
            rgb ^ ax.to_bits().rotate_left(5) ^ ay.to_bits().rotate_left(13),
            bx.to_bits() ^ by.to_bits().rotate_left(11) ^ hr.to_bits(),
        );
        self.mark_ink_rect_cmd(x_min as usize, y0, x_max as usize, y1, ch);

        let dx = bx - ax;
        let dy = by - ay;
        let len_sq = dx * dx + dy * dy;
        let fg_rgb = rgb & 0x00FF_FFFF;
        let fg_opaque = fg_rgb | 0xFF00_0000;
        let r_outer = hr + 0.5;
        let r_outer_sq = r_outer * r_outer;
        let r_inner = (hr - 0.5).max(0.0);
        let r_inner_sq = r_inner * r_inner;
        let max_cov = (2.0 * hr).min(1.0);
        let w = self.w as usize;

        if len_sq < 1e-4 {
            let rx0 = x_min as usize;
            let rx1 = x_max as usize;
            for y in y0..y1 {
                let vy = (y as f32 + 0.5) - ay;
                let vy2 = vy * vy;
                let row = &mut self.pixels[y * w..y * w + w];
                for (x_off, dst) in row[rx0..rx1].iter_mut().enumerate() {
                    let vx = ((rx0 + x_off) as f32 + 0.5) - ax;
                    let d2 = vx * vx + vy2;
                    if d2 >= r_outer_sq {
                        continue;
                    }
                    if d2 <= r_inner_sq {
                        *dst = fg_opaque;
                    } else {
                        let cov = (r_outer - d2.sqrt()).min(max_cov);
                        let a = (cov * 255.0 + 0.5) as u8;
                        if a == 255 {
                            *dst = fg_opaque;
                        } else if a > 0 {
                            if *dst == 0 {
                                *dst = fg_rgb | (u32::from(a) << 24);
                            } else if (*dst & 0x00FF_FFFF) == fg_rgb {
                                let old_a = (*dst >> 24) as u8;
                                *dst = fg_rgb | (u32::from(old_a.max(a)) << 24);
                            } else {
                                *dst = blend_px(*dst, rgb, a);
                            }
                        }
                    }
                }
            }
            return;
        }

        let inv_len_sq = 1.0 / len_sq;
        let abs_dy = dy.abs();
        let has_slope = abs_dy > 1e-3;
        let slope = if has_slope { dx / dy } else { 0.0 };
        let hx = if has_slope {
            (pad * len_sq.sqrt() / abs_dy).min(x_max - x_min)
        } else {
            x_max - x_min
        };
        let min_y = ay.min(by);
        let max_y = ay.max(by);

        for y in y0..y1 {
            let py = y as f32 + 0.5;
            let (rx0, rx1) = if has_slope {
                let cy = py.clamp(min_y, max_y);
                let xc = ax + (cy - ay) * slope;
                (
                    (xc - hx).floor().max(x_min) as usize,
                    (xc + hx).ceil().min(x_max) as usize,
                )
            } else {
                (x_min as usize, x_max as usize)
            };
            if rx0 >= rx1 {
                continue;
            }
            let vy = py - ay;
            let vy_dy = vy * dy;
            let row = &mut self.pixels[y * w..y * w + w];
            for (x_off, dst) in row[rx0..rx1].iter_mut().enumerate() {
                let vx = ((rx0 + x_off) as f32 + 0.5) - ax;
                let t = ((vx * dx + vy_dy) * inv_len_sq).clamp(0.0, 1.0);
                let ex = vx - dx * t;
                let ey = vy - dy * t;
                let d2 = ex * ex + ey * ey;
                if d2 >= r_outer_sq {
                    continue;
                }
                if d2 <= r_inner_sq {
                    *dst = fg_opaque;
                } else {
                    let cov = (r_outer - d2.sqrt()).min(max_cov);
                    let a = (cov * 255.0 + 0.5) as u8;
                    if a == 255 {
                        *dst = fg_opaque;
                    } else if a > 0 {
                        if *dst == 0 {
                            *dst = fg_rgb | (u32::from(a) << 24);
                        } else if (*dst & 0x00FF_FFFF) == fg_rgb {
                            let old_a = (*dst >> 24) as u8;
                            *dst = fg_rgb | (u32::from(old_a.max(a)) << 24);
                        } else {
                            *dst = blend_px(*dst, rgb, a);
                        }
                    }
                }
            }
        }
    }

    pub fn polyline(&mut self, pts: &[(f32, f32)], width: f32, rgb: u32, dashed: bool) {
        if pts.len() < 2 || width <= 0.0 {
            return;
        }
        let sc = self.scale;
        let ox = self.origin_x;
        let oy = self.origin_y;
        let hr = (width * sc * 0.5).max(0.35);

        if !dashed {
            for pair in pts.windows(2) {
                let (x0, y0) = pair[0];
                let (x1, y1) = pair[1];
                self.draw_aa_segment(
                    (x0 + ox) * sc,
                    (y0 + oy) * sc,
                    (x1 + ox) * sc,
                    (y1 + oy) * sc,
                    hr,
                    rgb,
                );
            }
            return;
        }

        let dash_len = 4.0 * sc;
        let period = 7.0 * sc;
        let mut phase = 0.0f32;
        for pair in pts.windows(2) {
            let ax = (pair[0].0 + ox) * sc;
            let ay = (pair[0].1 + oy) * sc;
            let bx = (pair[1].0 + ox) * sc;
            let by = (pair[1].1 + oy) * sc;
            let dx = bx - ax;
            let dy = by - ay;
            let seg_len = dx.hypot(dy);
            if seg_len < 1e-4 {
                continue;
            }
            let inv_len = 1.0 / seg_len;
            let mut pos = 0.0f32;
            while pos < seg_len {
                let in_cycle = phase % period;
                if in_cycle < dash_len {
                    let take = (dash_len - in_cycle).min(seg_len - pos);
                    let t0 = pos * inv_len;
                    let t1 = (pos + take) * inv_len;
                    self.draw_aa_segment(
                        ax + dx * t0,
                        ay + dy * t0,
                        ax + dx * t1,
                        ay + dy * t1,
                        hr,
                        rgb,
                    );
                    pos += take;
                    phase += take;
                } else {
                    let skip = (period - in_cycle).min(seg_len - pos);
                    pos += skip;
                    phase += skip;
                }
            }
        }
    }

    /// Soft vertical luminance wash under a timeline curve (Nyades Pulse signature).
    pub fn chart_area(&mut self, pts: &[(f32, f32)], baseline: f32, rgb: u32) {
        let s = self.scale;
        let width = self.w as usize;
        let bottom = ((baseline + self.origin_y) * s)
            .round()
            .clamp(0.0, self.h as f32) as usize;
        let fade = (s * 180.0).max(1.0);
        let mut bx0 = usize::MAX;
        let mut bx1 = 0usize;
        let mut by0 = usize::MAX;
        for pair in pts.windows(2) {
            let (x0, y0) = pair[0];
            let (x1, y1) = pair[1];
            let l = (x0 + self.origin_x) * s;
            let r = (x1 + self.origin_x) * s;
            let start = l.round().clamp(0.0, self.w as f32) as usize;
            let end = r.round().clamp(0.0, self.w as f32) as usize;
            if start < end {
                bx0 = bx0.min(start);
                bx1 = bx1.max(end);
            }
            for x in start..end {
                let t = ((x as f32 + 0.5 - l) / (r - l).max(0.001)).clamp(0.0, 1.0);
                let top = (((y0 + (y1 - y0) * t) + self.origin_y) * s)
                    .round()
                    .clamp(0.0, bottom as f32) as usize;
                if top < bottom {
                    by0 = by0.min(top);
                }
                for y in top..bottom {
                    let p = &mut self.pixels[y * width + x];
                    let a = ((bottom - y) as f32 / fade * 62.0).min(74.0) as u8;
                    *p = blend_px(*p, rgb, a);
                }
            }
        }
        if bx0 < bx1 && by0 < bottom {
            let ch = cmd_hash4(0x08, bx0, by0, bx1, bottom, rgb, pts.len() as u32);
            self.mark_ink_rect_cmd(bx0, by0, bx1, bottom, ch);
        }
    }

    fn typeface(&self, font: Font, px: f32) -> Font {
        if self.split_planes && self.glass[4] < 0.36 && matches!(font, Font::Regular) && px <= 13.0
        {
            Font::Semibold
        } else {
            font
        }
    }

    pub fn measure(&self, font: Font, px: f32, text: &str) -> f32 {
        self.run_span(font, px, text, f32::INFINITY, false).1
    }

    pub fn fitting_bytes(&self, font: Font, px: f32, text: &str, width: f32, tail: bool) -> usize {
        self.run_span(font, px, text, width, tail).0
    }

    /// Maps a logical horizontal offset `local_x` relative to the start of `text` to the
    /// nearest UTF-8 byte boundary (snapping at each glyph's midpoint, matching native OS inputs).
    pub fn hit_test_text(&self, font: Font, px: f32, text: &str, local_x: f32) -> usize {
        if local_x <= 0.0 || text.is_empty() {
            return 0;
        }
        let font = self.typeface(font, px);
        let spx = px * self.scale;
        let key_px = (spx * 16.0).round() as u32;
        let font_slot = font as u8;
        let mut atlas = self.atlas.borrow_mut();
        let tidx = atlas.table_index(&self.fonts, font_slot, key_px, spx);
        let target_px = local_x * self.scale;
        let mut cx = 0.0f32;
        for (byte_idx, ch) in text.char_indices() {
            let g = atlas.get_or_rasterize(&self.fonts, tidx, font_slot, spx, ch);
            if target_px < cx + g.advance * 0.5 {
                return byte_idx;
            }
            cx += g.advance;
        }
        text.len()
    }

    fn run_span(&self, font: Font, px: f32, text: &str, width: f32, tail: bool) -> (usize, f32) {
        if text.is_empty() {
            return (0, 0.0);
        }
        let font = self.typeface(font, px);
        let spx = px * self.scale;
        let key_px = (spx * 16.0).round() as u32;
        let font_slot = font as u8;
        let mut atlas = self.atlas.borrow_mut();
        let tidx = atlas.table_index(&self.fonts, font_slot, key_px, spx);
        let max_px = width * self.scale;
        let mut cursor = 0.0f32;
        let mut bytes = 0;
        let mut chars = text.chars();
        while let Some(ch) = if tail { chars.next_back() } else { chars.next() } {
            let adv = atlas
                .get_or_rasterize(&self.fonts, tidx, font_slot, spx, ch)
                .advance;
            if cursor + adv > max_px {
                break;
            }
            cursor += adv;
            bytes += ch.len_utf8();
        }
        (bytes, cursor / self.scale)
    }

    pub fn text(&mut self, font: Font, px: f32, x: f32, y: f32, rgb: u32, text: &str) {
        self.text_clipped_bounds(font, px, x, y, 0, self.w as i32, 0, self.h as i32, rgb, text);
    }

    /// Draws `text` starting at `(x, y)` while hard-clipping all glyph pixels to `clip`
    /// (used for horizontally scrolled text input fields so long strings never overflow).
    #[allow(clippy::too_many_arguments)]
    pub fn text_in_clip(
        &mut self,
        font: Font,
        px: f32,
        x: f32,
        y: f32,
        clip: Rect,
        rgb: u32,
        text: &str,
    ) {
        let sc = self.scale;
        let cx0 = ((clip.x + self.origin_x) * sc).floor().clamp(0.0, self.w as f32) as i32;
        let cx1 = ((clip.x + clip.w + self.origin_x) * sc)
            .ceil()
            .clamp(0.0, self.w as f32) as i32;
        let cy0 = ((clip.y + self.origin_y) * sc).floor().clamp(0.0, self.h as f32) as i32;
        let cy1 = ((clip.y + clip.h + self.origin_y) * sc)
            .ceil()
            .clamp(0.0, self.h as f32) as i32;
        if cx1 <= cx0 || cy1 <= cy0 {
            return;
        }
        self.text_clipped_bounds(font, px, x, y, cx0, cx1, cy0, cy1, rgb, text);
    }

    #[allow(clippy::too_many_arguments)]
    fn text_clipped_bounds(
        &mut self,
        font: Font,
        px: f32,
        x: f32,
        y: f32,
        clip_x0: i32,
        clip_x1: i32,
        clip_y0: i32,
        clip_y1: i32,
        rgb: u32,
        text: &str,
    ) {
        if text.is_empty() || clip_x0 >= clip_x1 || clip_y0 >= clip_y1 {
            return;
        }
        let font = self.typeface(font, px);
        let spx = px * self.scale;
        let key_px = (spx * 16.0).round() as u32;
        let font_slot = font as u8;
        let mut atlas = self.atlas.borrow_mut();
        let tidx = atlas.table_index(&self.fonts, font_slot, key_px, spx);
        let asc_desc = atlas.tables[tidx].ascent_plus_descent;
        let baseline = ((y + self.origin_y) * self.scale + (spx + asc_desc) * 0.5).round() as i32;
        let mut cx = (x + self.origin_x) * self.scale;
        let w = self.w as usize;
        let fg_rgb = rgb & 0x00FF_FFFF;
        let fg_opaque = fg_rgb | 0xFF00_0000;
        let mut dirty_x0 = usize::MAX;
        let mut dirty_y0 = usize::MAX;
        let mut dirty_x1 = 0usize;
        let mut dirty_y1 = 0usize;

        for ch in text.chars() {
            let g = atlas.get_or_rasterize(&self.fonts, tidx, font_slot, spx, ch);
            let gw = usize::from(g.w);
            let gh = usize::from(g.h);
            if gw > 0 && gh > 0 {
                let gx0 = cx.round() as i32 + g.left;
                let gy0 = baseline + g.top;
                let r0 = (clip_y0 - gy0).max(0) as usize;
                let r1 = (clip_y1 - gy0).min(gh as i32).max(0) as usize;
                let c0 = (clip_x0 - gx0).max(0) as usize;
                let c1 = (clip_x1 - gx0).min(gw as i32).max(0) as usize;
                if r0 < r1 && c0 < c1 {
                    let dx0 = (gx0 + c0 as i32) as usize;
                    let dx1 = (gx0 + c1 as i32) as usize;
                    let dy0 = (gy0 + r0 as i32) as usize;
                    let dy1 = (gy0 + r1 as i32) as usize;
                    dirty_x0 = dirty_x0.min(dx0);
                    dirty_y0 = dirty_y0.min(dy0);
                    dirty_x1 = dirty_x1.max(dx1);
                    dirty_y1 = dirty_y1.max(dy1);
                    let alpha_base = g.alpha_off as usize;
                    let alpha_buf = &atlas.alpha_data;
                    for row in r0..r1 {
                        let py = (gy0 + row as i32) as usize;
                        let dst_slice = &mut self.pixels[py * w + dx0..py * w + dx1];
                        let src_start = alpha_base + row * gw + c0;
                        let src_slice = &alpha_buf[src_start..src_start + (c1 - c0)];
                        for (dst, &a) in dst_slice.iter_mut().zip(src_slice) {
                            if a == 0 {
                                continue;
                            }
                            if a == 255 {
                                *dst = fg_opaque;
                            } else if *dst == 0 {
                                *dst = fg_rgb | (u32::from(a) << 24);
                            } else {
                                *dst = blend_px(*dst, rgb, a);
                            }
                        }
                    }
                }
            }
            cx += g.advance;
        }
        drop(atlas);
        if dirty_x0 < dirty_x1 && dirty_y0 < dirty_y1 {
            let mut th = cmd_hash4(
                0x09,
                dirty_x0,
                dirty_y0,
                dirty_x1,
                dirty_y1,
                rgb ^ (u32::from(font_slot) << 24) ^ key_px,
                baseline as u32,
            );
            for b in text.as_bytes() {
                th = (th ^ u64::from(*b)).wrapping_mul(0x0000_0100_0000_01b3);
            }
            self.mark_ink_rect_cmd(dirty_x0, dirty_y0, dirty_x1, dirty_y1, th);
        }
    }

    pub fn text_clip(&mut self, font: Font, px: f32, r: Rect, rgb: u32, text: &str, center: bool) {
        let max_w = (r.w - 8.0).max(8.0);
        let (bytes, measured) = self.run_span(font, px, text, max_w, false);
        let shortened;
        let (shown, tw) = if bytes < text.len() {
            let room = (max_w - self.measure(font, px, "…")).max(4.0);
            let n = self.fitting_bytes(font, px, text, room, false);
            shortened = format!("{}…", &text[..n]);
            (shortened.as_str(), self.measure(font, px, &shortened))
        } else {
            (text, measured)
        };
        let x = if center {
            r.x + ((r.w - tw) * 0.5).max(4.0)
        } else {
            r.x
        };
        let y = r.y + (r.h - px) * 0.5 - 1.0;
        self.text(font, px, x, y, rgb, shown);
    }

    pub fn text_right(&mut self, font: Font, px: f32, right_x: f32, y: f32, rgb: u32, text: &str) {
        let tw = self.measure(font, px, text);
        self.text(font, px, right_x - tw, y, rgb, text);
    }

    /// Flattens the 3 Liquid Glass planes (content + translucent surfaces + crisp ink) into opaque
    /// RGB pixels for solid GDI fallback or deterministic offscreen visual audit screenshots.
    pub fn flatten_opaque(&self, bg: u32) -> Vec<u32> {
        let len = self.pixels.len();
        let mut out = Vec::with_capacity(len);
        let op = if self.split_planes {
            self.glass[4].clamp(0.15, 1.0)
        } else {
            1.0
        };
        for i in 0..len {
            let base = if self.content.len() == len {
                self.content[i]
            } else {
                bg | 0xFF00_0000
            };
            let surf = if self.split_planes && self.surfaces.len() == len {
                let s = self.surfaces[i];
                let sa = (((s >> 24) as f32) * op).round().clamp(0.0, 255.0) as u8;
                if sa > 0 {
                    blend_px(base | 0xFF00_0000, s, sa)
                } else {
                    base | 0xFF00_0000
                }
            } else {
                base | 0xFF00_0000
            };
            let ink = self.pixels[i];
            let ia = (ink >> 24) as u8;
            out.push(if ia == 255 {
                ink
            } else if ia == 0 {
                surf
            } else {
                blend_px(surf, ink, ia)
            });
        }
        out
    }

    pub fn save_png(&self, path: &std::path::Path, bg: u32) -> Result<(), String> {
        let flat = self.flatten_opaque(bg);
        write_rgb_png(path, self.w, self.h, &flat)
    }
}

pub fn write_rgb_png(path: &std::path::Path, width: u32, height: u32, pixels: &[u32]) -> Result<(), String> {
    let w = width as usize;
    let h = height as usize;
    let mut raw = Vec::with_capacity(h * (1 + w * 3));
    for y in 0..h {
        raw.push(0); // filter type 0 (None)
        for x in 0..w {
            let px = pixels[y * w + x];
            raw.push(((px >> 16) & 0xFF) as u8);
            raw.push(((px >> 8) & 0xFF) as u8);
            raw.push((px & 0xFF) as u8);
        }
    }
    let mut zlib = Vec::with_capacity(raw.len() + (raw.len() / 65535 + 1) * 5 + 6);
    zlib.push(0x78);
    zlib.push(0x01);
    let mut offset = 0usize;
    while offset < raw.len() {
        let chunk_len = (raw.len() - offset).min(65535);
        let is_last = offset + chunk_len >= raw.len();
        zlib.push(u8::from(is_last));
        zlib.extend_from_slice(&(chunk_len as u16).to_le_bytes());
        zlib.extend_from_slice(&(!(chunk_len as u16)).to_le_bytes());
        zlib.extend_from_slice(&raw[offset..offset + chunk_len]);
        offset += chunk_len;
    }
    let mut a = 1u32;
    let mut b = 0u32;
    for &byte in &raw {
        a = (a + u32::from(byte)) % 65521;
        b = (b + a) % 65521;
    }
    zlib.extend_from_slice(&((b << 16) | a).to_be_bytes());

    fn crc32(kind: &[u8; 4], data: &[u8]) -> u32 {
        let mut crc = 0xFFFF_FFFFu32;
        for &byte in kind.iter().chain(data.iter()) {
            crc ^= u32::from(byte);
            for _ in 0..8 {
                crc = if crc & 1 != 0 {
                    (crc >> 1) ^ 0xEDB8_8320
                } else {
                    crc >> 1
                };
            }
        }
        !crc
    }
    fn push_chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        out.extend_from_slice(kind);
        out.extend_from_slice(data);
        out.extend_from_slice(&crc32(kind, data).to_be_bytes());
    }

    let mut png = Vec::with_capacity(zlib.len() + 64);
    png.extend_from_slice(b"\x89PNG\r\n\x1a\n");
    let mut ihdr = [0u8; 13];
    ihdr[0..4].copy_from_slice(&width.to_be_bytes());
    ihdr[4..8].copy_from_slice(&height.to_be_bytes());
    ihdr[8] = 8; // 8-bit RGB
    ihdr[9] = 2; // truecolor
    push_chunk(&mut png, b"IHDR", &ihdr);
    push_chunk(&mut png, b"IDAT", &zlib);
    push_chunk(&mut png, b"IEND", &[]);
    if let Some(p) = path.parent() {
        let _ = std::fs::create_dir_all(p);
    }
    std::fs::write(path, png).map_err(|e| e.to_string())
}

fn rasterize_glyph_into<F: ab_glyph::Font>(
    fref: &F,
    use_gid: GlyphId,
    spx: f32,
    advance: f32,
    atlas_buf: &mut Vec<u8>,
) -> CachedGlyph {
    let face = fref.as_scaled(em(fref, spx));
    let glyph = use_gid.with_scale_and_position(face.scale(), point(0.0, 0.0));
    if let Some(og) = fref.outline_glyph(glyph) {
        let bb = og.px_bounds();
        let gw = (bb.width().ceil() as usize).max(1);
        let gh = (bb.height().ceil() as usize).max(1);
        let off = atlas_buf.len();
        atlas_buf.resize(off + gw * gh, 0);
        let dst = &mut atlas_buf[off..off + gw * gh];
        og.draw(|gx, gy, cov| {
            if let Some(slot) = dst.get_mut((gy as usize) * gw + (gx as usize)) {
                *slot = (cov * 255.0).round().clamp(0.0, 255.0) as u8;
            }
        });
        CachedGlyph {
            advance,
            left: bb.min.x.floor() as i32,
            top: bb.min.y.floor() as i32,
            w: gw.min(u16::MAX as usize) as u16,
            h: gh.min(u16::MAX as usize) as u16,
            alpha_off: off as u32,
        }
    } else {
        CachedGlyph {
            advance,
            left: 0,
            top: 0,
            w: 0,
            h: 0,
            alpha_off: 0,
        }
    }
}

#[inline(always)]
fn cmd_hash4(tag: u64, x0: usize, y0: usize, x1: usize, y1: usize, a: u32, b: u32) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325u64 ^ tag;
    h = (h ^ ((x0 as u64) | ((y0 as u64) << 16) | ((x1 as u64) << 32) | ((y1 as u64) << 48)))
        .wrapping_mul(0x94d0_49bb_1331_11eb);
    h = (h ^ (u64::from(a) | (u64::from(b) << 32))).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    h ^ (h >> 31)
}

#[inline(always)]
pub fn blend_px(bg: u32, fg: u32, alpha: u8) -> u32 {
    let a = u32::from(alpha);
    if a == 0 {
        return bg;
    }
    if a == 255 {
        return fg | 0xFF00_0000;
    }
    let ba = bg >> 24;
    if ba == 0 {
        return (fg & 0x00FF_FFFF) | (a << 24);
    }
    if ba == 255 {
        let inv = 255 - a;
        let rb = ((bg & 0x00FF_00FF) * inv + (fg & 0x00FF_00FF) * a) + 0x0080_0080;
        let rb = ((rb + ((rb >> 8) & 0x00FF_00FF)) >> 8) & 0x00FF_00FF;
        let g = (((bg >> 8) & 0xFF) * inv + ((fg >> 8) & 0xFF) * a) + 128;
        let g = (g + (g >> 8)) >> 8;
        return 0xFF00_0000 | rb | (g << 8);
    }
    let b = ba * (255 - a);
    let a255 = a * 255;
    let weight = a255 + b;
    if weight == 0 {
        return 0;
    }
    let half = weight >> 1;
    let r = ((((fg >> 16) & 255) * a255 + ((bg >> 16) & 255) * b + half) / weight) << 16;
    let g = ((((fg >> 8) & 255) * a255 + ((bg >> 8) & 255) * b + half) / weight) << 8;
    let bl = ((fg & 255) * a255 + (bg & 255) * b + half) / weight;
    let w128 = weight + 128;
    let out_a = (w128 + (w128 >> 8)) >> 8;
    (out_a << 24) | r | g | bl
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn os_and_symbol_fonts_rasterize_cleanly() {
        let mut c = Canvas::new().unwrap();
        c.begin(260, 48, 1.0, 0x08080a);
        assert!(c.measure(Font::Bold, 22.0, "Quota Watch") > 80.0);
        for ch in "%=−–—≠·(%)←→°…↑↗›".chars() {
            let s = ch.to_string();
            c.text(Font::Regular, 14.0, 4.0, 4.0, 0xffffff, &s);
        }
        assert!(c.pixels.iter().any(|&p| (p & 0xffffff) != 0x08080a));
    }
}
