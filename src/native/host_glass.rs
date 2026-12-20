//! Battle-tested, DWM-safe Windows 11 `HostBackdropBrush` optical engine.
//!
//! Uses strictly the two primitives proven stable across Windows 11 builds (including 24H2 26100):
//! - `Backdrop`: `HostBackdropBrush -> GaussianBlur` with animated scalar `StandardDeviation`
//! - `EdgeBands`: static `CreateEffectFactory` (`GaussianBlur(2px) -> AffineTransform2D(dx, dy)`)
//!   clipped via `InsetClip` to the 4 main-window perimeter bevels + floating sidebar shoulder,
//!   modulated dynamically in opacity and bevel width by user `Refraction` and `Glass depth` settings.
//!
//! Never uses animated `InsertMatrix3x2` on `AffineTransform2D` (which triggers `dwmcore.dll`
//! fail-fast `0x8000000b` on Windows 11 26100). All Cauchy RGB chromatic dispersion, continuous
//! Apple squircles, 5-level bicubic mipmap blur, caustics, specular rims, and per-element
//! refraction run safely inside our isolated D3D11 pixel shader (`material.hlsl`).

use std::sync::Mutex;
use windows::Foundation::{IPropertyValue, PropertyValue as P};
use windows::Graphics::Effects::*;
use windows::UI::Composition::{
    CompositionBackdropBrush, CompositionColorBrush, CompositionEffectBrush,
    CompositionEffectSourceParameter, Compositor, SpriteVisual, VisualCollection,
};
use windows::Win32::Foundation::E_INVALIDARG;
use windows::Win32::System::WinRT::Graphics::Direct2D::*;
use windows::core::{GUID, HSTRING, Interface, PCWSTR, Result, implement};

const BLUR: GUID = GUID::from_u128(0x1feb6d69_2fe6_4ac9_8c58_1d7f93e7a6a5);
const AFFINE: GUID = GUID::from_u128(0x6aa97485_6354_4cfc_908c_e4a74f62c96c);

/// Configurable Liquid Glass optical parameters passed from UI settings to DWM host optics.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HostOptics {
    pub opacity: f32,
    pub blur: f32,
    pub refraction: f32,
    pub dispersion: f32,
    pub depth: f32,
    pub scale: f32,
    pub dark: bool,
    pub solid: bool,
}

impl Default for HostOptics {
    fn default() -> Self {
        Self {
            opacity: 0.09,
            blur: 0.69,
            refraction: 0.72,
            dispersion: 0.52,
            depth: 0.58,
            scale: 1.0,
            dark: true,
            solid: false,
        }
    }
}

#[implement(IGraphicsEffect, IGraphicsEffectSource, IGraphicsEffectD2D1Interop)]
struct Node {
    id: GUID,
    name: Mutex<HSTRING>,
    properties: Vec<IPropertyValue>,
    source: IGraphicsEffectSource,
}

impl IGraphicsEffectSource_Impl for Node_Impl {}

impl IGraphicsEffect_Impl for Node_Impl {
    fn Name(&self) -> Result<HSTRING> {
        Ok(self
            .name
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone())
    }
    fn SetName(&self, name: &HSTRING) -> Result<()> {
        *self
            .name
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = name.clone();
        Ok(())
    }
}

impl IGraphicsEffectD2D1Interop_Impl for Node_Impl {
    fn GetEffectId(&self) -> Result<GUID> {
        Ok(self.id)
    }

    fn GetNamedPropertyMapping(
        &self,
        name: &PCWSTR,
        index: *mut u32,
        mapping: *mut GRAPHICS_EFFECT_PROPERTY_MAPPING,
    ) -> Result<()> {
        if self.id != BLUR || name.is_null() || index.is_null() || mapping.is_null() {
            return Err(E_INVALIDARG.into());
        }
        if unsafe { name.to_string() }.ok().as_deref() != Some("StandardDeviation") {
            return Err(E_INVALIDARG.into());
        }
        unsafe {
            index.write(0);
            mapping.write(GRAPHICS_EFFECT_PROPERTY_MAPPING_DIRECT);
        }
        Ok(())
    }

    fn GetPropertyCount(&self) -> Result<u32> {
        Ok(self.properties.len() as u32)
    }

    fn GetProperty(&self, i: u32) -> Result<IPropertyValue> {
        self.properties
            .get(i as usize)
            .cloned()
            .ok_or_else(|| E_INVALIDARG.into())
    }

    fn GetSourceCount(&self) -> Result<u32> {
        Ok(1)
    }

    fn GetSource(&self, i: u32) -> Result<IGraphicsEffectSource> {
        if i != 0 {
            return Err(E_INVALIDARG.into());
        }
        Ok(self.source.clone())
    }
}

/// Computes `(backdrop_opacity, blur_sigma)` for the Windows 11 host backdrop.
pub fn host_parameters(opacity: f32, blur: f32, scale: f32, solid: bool) -> (f32, f32) {
    let b = blur.clamp(0.0, 1.0);
    if !(0.0..1.0).contains(&opacity) || solid || !b.is_finite() || b <= 0.0 {
        return (0.0, 0.0);
    }
    let amount = 1.0 - (1.0 - b).powi(4);
    let sigma = (2.0 + 28.0 * b * b) * scale.clamp(0.5, 3.0);
    (amount, sigma.max(2.0))
}

/// Computes host backdrop parameters including clear-glass edge refraction when `blur == 0`.
pub fn host_optical_parameters(opt: HostOptics) -> (f32, f32) {
    if !(0.0..1.0).contains(&opt.opacity) || opt.solid {
        return (0.0, 0.0);
    }
    let (mut amount, mut sigma) = host_parameters(opt.opacity, opt.blur, opt.scale, opt.solid);
    if amount <= 0.0 && opt.refraction.clamp(0.0, 1.0) > 0.02 {
        // Clear crystal glass (0% blur, refraction > 0): keep minimal crisp blur so desktop
        // perimeter edge refraction bands remain active without softening the interior.
        amount = 0.0;
        sigma = 0.0;
    }
    (amount, sigma)
}

/// Quarter-circle bevel profile from `MasterKPG/rust-glass`: `1 - sqrt(1 - (1 - t)^2)`.
#[cfg(test)]
pub fn rust_glass_bevel(t: f32) -> f32 {
    let u = 1.0 - t.clamp(0.0, 1.0);
    1.0 - (1.0 - u * u).max(0.0).sqrt()
}

/// Main-window `HostBackdropBrush` Gaussian blur with live animatable `StandardDeviation`.
pub struct Backdrop {
    pub brush: CompositionEffectBrush,
    key: HSTRING,
    sigma: f32,
}

impl Backdrop {
    pub fn new(comp: &Compositor, source: &CompositionBackdropBrush) -> Result<Self> {
        let key: HSTRING = "GlassBlur.StandardDeviation".into();
        let name: HSTRING = "BackdropSrc".into();
        let effect: IGraphicsEffect = Node {
            id: BLUR,
            name: Mutex::new("GlassBlur".into()),
            properties: vec![
                P::CreateSingle(2.0)?.cast()?,
                P::CreateUInt32(1)?.cast()?,
                P::CreateUInt32(1)?.cast()?,
            ],
            source: CompositionEffectSourceParameter::Create(&name)?.cast()?,
        }
        .into();
        let props: windows_collections::IIterable<HSTRING> = vec![key.clone()].into();
        let factory = comp.CreateEffectFactoryWithProperties(&effect, &props)?;
        let brush = factory.CreateBrush()?;
        brush.SetSourceParameter(&name, source)?;
        let mut b = Self {
            brush,
            key,
            sigma: -1.0,
        };
        b.set(2.0)?;
        Ok(b)
    }

    pub fn set(&mut self, sigma: f32) -> Result<()> {
        if (self.sigma - sigma).abs() > 1e-3 {
            self.brush.Properties()?.InsertScalar(&self.key, sigma)?;
            self.sigma = sigma;
        }
        Ok(())
    }
}

/// 5 static, DWM-safe real-desktop refraction bevel strips (Left, Right, Top, Bottom window
/// perimeter + floating sidebar shoulder) using exact Nyades Pulse `Blur(2px) -> Affine(dx, dy)`
/// static effect factories + `InsetClip` geometry modulated by user `Refraction` & `Glass depth`.
pub struct EdgeBands {
    visuals: Vec<SpriteVisual>,
    last_size: (u32, u32),
    last_rail_px: f32,
    last_bevel_px: f32,
    last_opacity: f32,
    visible: bool,
}

impl EdgeBands {
    pub fn new(
        comp: &Compositor,
        host: &CompositionBackdropBrush,
        children: &VisualCollection,
    ) -> Result<Self> {
        let key = HSTRING::from("BackdropSrc");
        let mut visuals = Vec::with_capacity(5);
        // L, R, T, B main-window curved perimeter bevels + Sidebar right-shoulder bevel
        for (dx, dy) in [
            (-7.5, 0.0),
            (7.5, 0.0),
            (0.0, -7.5),
            (0.0, 7.5),
            (4.5, 0.0),
        ] {
            let blur: IGraphicsEffect = Node {
                id: BLUR,
                name: Mutex::new("RequiredBlur".into()),
                properties: vec![
                    P::CreateSingle(2.0)?.cast()?,
                    P::CreateUInt32(1)?.cast()?,
                    P::CreateUInt32(1)?.cast()?,
                ],
                source: CompositionEffectSourceParameter::Create(&key)?.cast()?,
            }
            .into();
            let transform: IGraphicsEffect = Node {
                id: AFFINE,
                name: Mutex::new("Refraction".into()),
                properties: vec![
                    P::CreateUInt32(1)?.cast()?,
                    P::CreateUInt32(1)?.cast()?,
                    P::CreateSingleArray(&[1.0, 0.0, 0.0, 1.0, dx, dy])?.cast()?,
                    P::CreateSingle(0.0)?.cast()?,
                ],
                source: blur.cast()?,
            }
            .into();
            let factory = comp.CreateEffectFactory(&transform)?;
            let brush = factory.CreateBrush()?;
            brush.SetSourceParameter(&key, host)?;
            let band = comp.CreateSpriteVisual()?;
            band.SetBrush(&brush)?;
            band.SetOpacity(0.0)?;
            band.SetIsVisible(false)?;
            children.InsertAtTop(&band)?;
            visuals.push(band);
        }
        Ok(Self {
            visuals,
            last_size: (0, 0),
            last_rail_px: -1.0,
            last_bevel_px: -1.0,
            last_opacity: -1.0,
            visible: false,
        })
    }

    pub fn update(
        &mut self,
        comp: &Compositor,
        (w, h): (u32, u32),
        rail_logical_w: f32,
        opt: HostOptics,
    ) -> Result<()> {
        let refract = opt.refraction.clamp(0.0, 1.0);
        let depth = opt.depth.clamp(0.0, 1.0);
        let sc = opt.scale.clamp(0.5, 3.0);
        let active = !opt.solid && opt.opacity < 0.999 && refract > 0.02;

        if !active {
            if self.visible {
                for v in &self.visuals {
                    v.SetIsVisible(false)?;
                }
                self.visible = false;
            }
            return Ok(());
        }

        let wf = w as f32;
        let hf = h as f32;
        let bevel_px = ((6.0 + 10.0 * depth) * sc).clamp(6.0, 22.0);
        let rail_px = (rail_logical_w * sc).clamp(40.0, (wf - bevel_px * 2.0).max(40.0));
        let target_op = ((1.0 - opt.opacity) * (0.28 + 0.56 * refract)).clamp(0.0, 0.84);

        if (self.last_opacity - target_op).abs() > 1e-3 || !self.visible {
            for (i, v) in self.visuals.iter().enumerate() {
                v.SetOpacity(if i == 4 { target_op * 0.72 } else { target_op })?;
            }
            self.last_opacity = target_op;
        }

        let need_layout = self.last_size != (w, h)
            || (self.last_bevel_px - bevel_px).abs() > 0.5
            || (self.last_rail_px - rail_px).abs() > 0.5
            || !self.visible;
        if need_layout {
            let mut size = self.visuals[0].Size()?;
            size.X = wf;
            size.Y = hf;
            let bw = bevel_px;
            let sb_w = (bw * 0.65).max(5.0);
            let clips: [(f32, f32, f32, f32); 5] = [
                (0.0, 0.0, (wf - bw).max(0.0), 0.0),                               // Left window bevel
                ((wf - bw).max(0.0), 0.0, 0.0, 0.0),                               // Right window bevel
                (bw, 0.0, bw, (hf - bw).max(0.0)),                                 // Top window bevel
                (bw, (hf - bw).max(0.0), bw, 0.0),                                 // Bottom window bevel
                ((rail_px - sb_w).max(bw), bw, (wf - rail_px).max(0.0), bw),       // Sidebar shoulder
            ];
            for (v, (l, t, r, b)) in self.visuals.iter().zip(clips) {
                v.SetSize(size)?;
                let clip = comp.CreateInsetClipWithInsets(l, t, r, b)?;
                v.SetClip(&clip)?;
                v.SetIsVisible(true)?;
            }
            self.last_size = (w, h);
            self.last_bevel_px = bevel_px;
            self.last_rail_px = rail_px;
            self.visible = true;
        }
        Ok(())
    }
}

pub struct Tone {
    pub visual: SpriteVisual,
    dark: CompositionColorBrush,
    light: CompositionColorBrush,
    state: f32,
}

impl Tone {
    pub fn new(comp: &Compositor, children: &VisualCollection) -> Result<Self> {
        let color = |x| windows::UI::Color {
            A: 255,
            R: x,
            G: x,
            B: x,
        };
        let dark = comp.CreateColorBrushWithColor(color(0))?;
        let light = comp.CreateColorBrushWithColor(color(255))?;
        let visual = comp.CreateSpriteVisual()?;
        visual.SetIsVisible(false)?;
        visual.SetOpacity(0.0)?;
        children.InsertAtTop(&visual)?;
        Ok(Self {
            visual,
            dark,
            light,
            state: 0.0,
        })
    }

    pub fn set(&mut self, alpha: f32, dark: bool) -> Result<()> {
        let next = Self::strength(alpha, dark);
        if (next - self.state).abs() > 1e-4 {
            self.visual
                .SetBrush(if dark { &self.dark } else { &self.light })?;
            self.visual.SetOpacity(next.abs())?;
            self.visual.SetIsVisible(next != 0.0)?;
            self.state = next;
        }
        Ok(())
    }

    fn strength(alpha: f32, dark: bool) -> f32 {
        let a = alpha.clamp(0.0, 1.0);
        if a >= 1.0 {
            return 0.0;
        }
        // Exact Nyades Pulse adaptive neutral tone curve:
        // zero tint at 0% opacity (pure optical glass), smooth ramp through 0..23%.
        let x = (a / 0.23).min(1.0);
        let range = x * x * (3.0 - 2.0 * x);
        range * if dark { -0.717 } else { 0.552 }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_blur_tone_and_bevel_math_are_monotone_and_respect_solid() {
        for dark in [false, true] {
            let mut old = 1.0;
            for i in 0..=100 {
                let a = i as f32 / 100.0;
                let t = Tone::strength(a, dark);
                let transmitted = (1.0 - a) * (1.0 - t.abs());
                assert!(transmitted <= old + 1e-6);
                old = transmitted;
            }
        }
        assert_eq!(host_parameters(1.0, 0.7, 1.0, false), (0.0, 0.0));
        assert_eq!(host_parameters(0.2, 0.7, 1.0, true), (0.0, 0.0));
        assert_eq!(host_parameters(0.2, 0.0, 1.0, false), (0.0, 0.0));
        assert!(host_parameters(0.2, 0.7, 1.25, false).1 > 10.0);

        assert!((rust_glass_bevel(0.0) - 1.0).abs() < 1e-5);
        assert!(rust_glass_bevel(1.0).abs() < 1e-5);
        assert!(rust_glass_bevel(0.2) > rust_glass_bevel(0.6));
        assert_eq!(
            host_optical_parameters(HostOptics {
                solid: true,
                ..Default::default()
            }),
            (0.0, 0.0)
        );
    }

    #[test]
    fn lightweight_dwm_edge_bands_initialize_and_update_cleanly() {
        use windows::Win32::System::WinRT::{
            CreateDispatcherQueueController, DQTAT_COM_STA, DQTYPE_THREAD_CURRENT,
            DispatcherQueueOptions,
        };
        let opts = DispatcherQueueOptions {
            dwSize: size_of::<DispatcherQueueOptions>() as u32,
            threadType: DQTYPE_THREAD_CURRENT,
            apartmentType: DQTAT_COM_STA,
        };
        let _dq = unsafe { CreateDispatcherQueueController(opts) };
        let comp = Compositor::new().expect("Compositor::new");
        let host = comp.CreateHostBackdropBrush().expect("HostBackdropBrush");
        let root = comp.CreateContainerVisual().expect("ContainerVisual");
        let children = root.Children().expect("Children");

        let mut backdrop = Backdrop::new(&comp, &host).expect("Backdrop::new");
        backdrop.set(12.0).expect("Backdrop::set");

        let mut bands = EdgeBands::new(&comp, &host, &children).expect("EdgeBands::new");
        bands
            .update(&comp, (1160, 700), 228.0, HostOptics::default())
            .expect("EdgeBands::update active");
        bands
            .update(
                &comp,
                (1160, 700),
                228.0,
                HostOptics {
                    solid: true,
                    ..Default::default()
                },
            )
            .expect("EdgeBands::update solid");
    }
}
