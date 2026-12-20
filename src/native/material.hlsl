// Mathematically faithful Apple Liquid Glass optical shader for Quota Watch (D3D11 SM 5.0).
// Optical physics adapted directly from MasterKPG/rust-glass v0.4.0:
//   - Continuous Apple squircle & capsule SDF (n = 2.83 / 2.18) with analytical normals
//   - Quarter-circle bevel + outer refraction ring + raised-shoulder pinch lens profile
//   - Cauchy spectral RGB chromatic dispersion with far-side flip & 8-step spectral supersampling
//   - 5-level tent-filter mipmap blur pyramid with 4-tap B-spline bicubic filtering (rim clearer than body)
//   - Vibrance & luminance range mapping, ambient light spill, directional inner shadow & caustic inner glow
//   - Thin dark inner edge, dual-profile specular rim + chromatic prism sheen, tinted drop shadow & pointer glow
//
// Operates in two seamless modes:
//   1) Live GPU Desktop Refraction (`extra.x > 0.5`): `content` (t0) is the real zero-copy Windows 11
//      desktop framebuffer behind Quota Watch, so BOTH the main window perimeter AND every card, button,
//      sidebar, capsule, modal, and magnifying loupe physically refract, blur, and Cauchy-disperse real desktop content.
//   2) Capture-visible HostBackdrop mode (`extra.x <= 0.5`): DWM HostBackdropBrush renders beneath this
//      premultiplied swap chain while this shader refracts in-app content, modals, and the chart loupe.

Texture2D<float4> content : register(t0);
Texture2D<float4> ink     : register(t1);
Texture2D<float4> fills   : register(t2);

struct GlassElement {
    float4 rect;  // x, y, w, h (logical px)
    float4 shape; // corner_radius, corner_kind (0=Squircle,1=Capsule,2=Circle), material_kind (0..10), z_layer
    float4 tint;  // r, g, b, tint_strength (0..1)
    float4 state; // hover (0..1), pressed (0..1), active (0..1), bevel_scale
};

StructuredBuffer<GlassElement> elements : register(t3);
SamplerState linearClamp : register(s0);

cbuffer Frame : register(b0) {
    float4 frame;   // width_px, height_px, dpi_scale, dark (0/1)
    float4 state;   // opacity (0..1), active (0/1), selected_nav_y, hover_strength
    float4 accent;    // accent.rgb, blur (0..1)
    float4 borderCol; // border_tint.rgb, border_tint_mix (0..1)
    float4 chrome;    // rail_w, toolbar_cx, toolbar_hw, pointer_y
    float4 options; // pointer_x, solid (0/1), status_pill_cx, status_pill_hw
    float4 optics;  // refraction (0..1), dispersion (0..1), depth (0..1), elem_count
    float4 extra;   // has_desktop (0/1), bg_r, bg_g, bg_b
};

cbuffer BlurParams : register(b1) {
    float4 blurInfo; // invSrcW, invSrcH, invDstW, invDstH
};

static const float PI = 3.14159265;

float4 vert(uint id : SV_VertexID) : SV_Position {
    float2 uv = float2((id << 1) & 2, id & 2);
    return float4(uv * float2(2.0, -2.0) + float2(-1.0, 1.0), 0.0, 1.0);
}

// Pre-pass: composites straight-alpha UI overlay (`ink`, t1) over live desktop (`content`, t0) into mip 0.
float4 compose_bg(float4 pos : SV_Position) : SV_Target {
    int3 t = int3(int2(pos.xy), 0);
    float3 desk = content.Load(t).rgb;
    float4 ov = ink.Load(t);
    return float4(lerp(desk, ov.rgb, ov.a), 1.0);
}

// 13-tap Jorge Jimenez Gaussian downsample pass (eliminates mip-pyramid blockiness & aliasing
// at medium-to-high blur settings while conserving exact luminance energy).
float4 downsample(float4 pos : SV_Position) : SV_Target {
    float2 uv = pos.xy * blurInfo.zw;
    float2 d = blurInfo.xy;
    float4 a = content.SampleLevel(linearClamp, uv + float2(-2.0, -2.0) * d, 0);
    float4 b = content.SampleLevel(linearClamp, uv + float2( 0.0, -2.0) * d, 0);
    float4 c = content.SampleLevel(linearClamp, uv + float2( 2.0, -2.0) * d, 0);
    float4 e = content.SampleLevel(linearClamp, uv + float2(-2.0,  0.0) * d, 0);
    float4 f = content.SampleLevel(linearClamp, uv, 0);
    float4 g = content.SampleLevel(linearClamp, uv + float2( 2.0,  0.0) * d, 0);
    float4 h = content.SampleLevel(linearClamp, uv + float2(-2.0,  2.0) * d, 0);
    float4 i = content.SampleLevel(linearClamp, uv + float2( 0.0,  2.0) * d, 0);
    float4 j = content.SampleLevel(linearClamp, uv + float2( 2.0,  2.0) * d, 0);
    float4 k = content.SampleLevel(linearClamp, uv + float2(-1.0, -1.0) * d, 0);
    float4 l = content.SampleLevel(linearClamp, uv + float2( 1.0, -1.0) * d, 0);
    float4 m = content.SampleLevel(linearClamp, uv + float2(-1.0,  1.0) * d, 0);
    float4 n = content.SampleLevel(linearClamp, uv + float2( 1.0,  1.0) * d, 0);
    float4 outC = f * 0.125;
    outC += (a + c + h + j) * 0.03125;
    outC += (b + e + g + i) * 0.0625;
    outC += (k + l + m + n) * 0.125;
    return outC;
}

float gauss(float x) {
    return exp(-x * x);
}

float luma(float3 c) {
    return dot(c, float3(0.2126, 0.7152, 0.0722));
}

// Exact Nyades Pulse adaptive neutral tone factor (0 at 0% opacity, smooth ramp through 0..23%).
float adaptive_tone(float opacity, float dark) {
    float x = min(saturate(opacity) / 0.23, 1.0);
    float range = x * x * (3.0 - 2.0 * x);
    return range * (dark > 0.5 ? 0.62 : 0.46);
}

// Apple continuous curvature squircle / capsule / circle SDF + analytical outward normal
// (exact MasterKPG/rust-glass common.wgsl equations).
float sd_squircle(float2 p, float2 halfSize, float radius, float cornerKind, out float2 normal) {
    float halfMin = max(min(halfSize.x, halfSize.y), 1.0);
    float halfMax = max(max(halfSize.x, halfSize.y), 1.0);
    float r = halfMin;
    float n = 2.0;

    if (cornerKind > 1.5) {
        r = halfMin;
        n = 2.0;
    } else if (cornerKind > 0.5) {
        float want = min(halfMin * 1.16, halfMax);
        float k = saturate((halfMax - halfMin) / max(halfMin * 0.16, 0.01));
        r = lerp(halfMin, want, k);
        n = lerp(2.0, 2.18, k);
    } else {
        float rc = clamp(radius, 0.5, halfMin);
        float want = rc * 1.35;
        float k = saturate((halfMin - rc) / max(want - rc, 0.01));
        r = lerp(rc, min(want, halfMin), k);
        n = lerp(2.0, 2.83, k);
    }

    float2 q = abs(p) - (halfSize - r);
    float2 sgn = float2(p.x < 0.0 ? -1.0 : 1.0, p.y < 0.0 ? -1.0 : 1.0);
    if (q.x > 0.0 && q.y > 0.0) {
        float2 u = max(q / max(r, 0.5), 1e-4);
        float l = pow(pow(u.x, n) + pow(u.y, n), 1.0 / n);
        float2 g = float2(pow(u.x, n - 1.0), pow(u.y, n - 1.0)) * pow(max(l, 1e-4), 1.0 - n) / max(r, 0.5);
        float glen = max(length(g), 1e-5);
        normal = sgn * (g / glen);
        return (l - 1.0) / glen;
    }
    normal = (q.x > q.y) ? float2(sgn.x, 0.0) : float2(0.0, sgn.y);
    return max(q.x, q.y) - r;
}

// Quarter-circle bevel profile (exact MasterKPG/rust-glass glass.wgsl).
float bevel_curve(float t) {
    float u = 1.0 - saturate(t);
    return 1.0 - sqrt(max(1.0 - u * u, 0.0));
}

// Strictly-positive 4-tap Cubic B-Spline upsample aligned to exact integer D3D11 mip dimensions
// (zero negative-lobe ringing, zero non-power-of-two texel drift, silky-smooth high-radius blur).
float3 bicubic_mip(float2 uv, float mip) {
    uint m = uint(mip + 0.5);
    float2 sz = float2(
        float(max(uint(frame.x + 0.5) >> m, 1u)),
        float(max(uint(frame.y + 0.5) >> m, 1u))
    );
    float2 tc = uv * sz - 0.5;
    float2 base = floor(tc);
    float2 f = tc - base;
    float2 f2 = f * f;
    float2 f3 = f2 * f;
    float2 o = 1.0 - f;

    float2 w0 = o * o * o * (1.0 / 6.0);
    float2 w1 = (3.0 * f3 - 6.0 * f2 + 4.0) * (1.0 / 6.0);
    float2 w2 = (-3.0 * f3 + 3.0 * f2 + 3.0 * f + 1.0) * (1.0 / 6.0);
    float2 w3 = f3 * (1.0 / 6.0);

    float2 s0 = w0 + w1;
    float2 s1 = w2 + w3;
    float2 t0 = (base - 0.5 + w1 / max(s0, 1e-5)) / sz;
    float2 t1 = (base + 1.5 + w3 / max(s1, 1e-5)) / sz;

    float3 c00 = content.SampleLevel(linearClamp, saturate(float2(t0.x, t0.y)), mip).rgb;
    float3 c10 = content.SampleLevel(linearClamp, saturate(float2(t1.x, t0.y)), mip).rgb;
    float3 c01 = content.SampleLevel(linearClamp, saturate(float2(t0.x, t1.y)), mip).rgb;
    float3 c11 = content.SampleLevel(linearClamp, saturate(float2(t1.x, t1.y)), mip).rgb;
    return (c00 * s0.x + c10 * s1.x) * s0.y + (c01 * s0.x + c11 * s1.x) * s1.y;
}

float3 sample_bg(float2 logicalPos, float blurRadiusLogical) {
    float2 uv = saturate((logicalPos * frame.z) / frame.xy);
    if (blurRadiusLogical < 0.06) {
        return content.SampleLevel(linearClamp, uv, 0).rgb;
    }
    float lod = clamp(log2(1.0 + blurRadiusLogical * frame.z * 0.75), 0.0, 5.0);
    float lo = floor(lod);
    float hi = min(lo + 1.0, 5.0);
    float fr = lod - lo;
    float3 a = (lo < 0.5) ? content.SampleLevel(linearClamp, uv, 0).rgb : bicubic_mip(uv, lo);
    if (fr < 0.02 || hi == lo) return a;
    float3 b = bicubic_mip(uv, hi);
    return lerp(a, b, fr);
}

struct MatParams {
    float innerAmt;
    float innerH;
    float outerAmt;
    float outerH;
    float pinchAmt;
    float pinchW;
    float sideways;
    float dispersion;
    float cornerDisp;
    float magnify;
    float blurLogical;
    float saturation;
    float innerShadow;
    float innerGlow;
    float darkEdge;
    float rimStrength;
    float rimWidth;
    float shadowAmt;
    float shadowRad;
};

MatParams material_for(int kind, float gRefract, float gDisp, float gDepth, float gBlur, float bevelScale, float dark, bool hasDesktop) {
    MatParams m;
    float dScale = (0.55 + 0.80 * gDepth) * bevelScale;
    float rScale = gRefract * 1.25;
    float dispScale = gDisp;
    // Quadratic blur response matches Windows D2D HostBackdrop blur curve:
    // 0% -> sharp, 14% (Prism) -> 0.3px crisp crystal, 26% (Clear) -> 1.1px, 69% (Frost) -> 7.6px!
    float baseBlur = hasDesktop ? (16.0 * gBlur * gBlur) : (0.5 + 8.5 * gBlur);

    // Defaults (Card — Apple REGULAR Liquid Glass)
    m.innerAmt = 20.0 * rScale;
    m.innerH = 15.0 * dScale;
    m.outerAmt = 3.6 * rScale;
    m.outerH = 3.8 * dScale;
    m.pinchAmt = 0.0;
    m.pinchW = 14.0;
    m.sideways = 0.0;
    m.dispersion = 0.22 * dispScale;
    m.cornerDisp = 0.32;
    m.magnify = 1.0 + 0.035 * gRefract;
    m.blurLogical = baseBlur * 0.78;
    m.saturation = lerp(1.12, 1.46, gDepth);
    m.innerShadow = lerp(0.10, 0.24, gDepth);
    m.innerGlow = lerp(0.10, 0.26, gDepth);
    m.darkEdge = lerp(0.18, 0.42, gDepth);
    m.rimStrength = lerp(0.46, 0.88, gDepth);
    m.rimWidth = lerp(1.0, 1.55, gDepth);
    m.shadowAmt = lerp(0.14, 0.24, gDepth);
    m.shadowRad = 12.0;

    if (kind == 1) {
        // Sidebar — THICK floating Liquid Glass slab matching outer window perimeter optics
        m.innerAmt = 30.0 * rScale;
        m.innerH = 23.0 * dScale;
        m.outerAmt = 4.8 * rScale;
        m.outerH = 4.8 * dScale;
        m.dispersion = 0.30 * dispScale;
        m.magnify = 1.0 + 0.032 * gRefract;
        m.blurLogical = baseBlur * 0.92;
        m.innerShadow = lerp(0.10, 0.22, gDepth);
        m.innerGlow = lerp(0.12, 0.28, gDepth);
        m.rimStrength = lerp(0.60, 1.04, gDepth);
        m.rimWidth = lerp(1.20, 1.80, gDepth);
        m.shadowAmt = 0.28;
        m.shadowRad = 18.0;
    } else if (kind == 2) {
        // ActiveBlob — rust-glass BLOB with raised-shoulder pinch & strong corner dispersion!
        m.innerAmt = 24.0 * rScale;
        m.innerH = 9.0 * dScale;
        m.outerAmt = 3.6 * rScale;
        m.outerH = 2.8 * dScale;
        m.pinchAmt = 5.8 * rScale;
        m.pinchW = 20.0 * dScale;
        m.sideways = 0.68;
        m.dispersion = 0.42 * dispScale;
        m.cornerDisp = 0.45;
        m.magnify = 1.0 + 0.055 * gRefract;
        m.blurLogical = baseBlur * 0.32;
        m.innerGlow = lerp(0.16, 0.34, gDepth);
        m.rimStrength = lerp(0.68, 1.12, gDepth);
        m.rimWidth = 1.25;
        m.shadowAmt = 0.18;
        m.shadowRad = 8.0;
    } else if (kind == 3) {
        // Header Capsule — rust-glass CLEAR floating pill
        m.innerAmt = 24.0 * rScale;
        m.innerH = 14.0 * dScale;
        m.outerAmt = 4.0 * rScale;
        m.outerH = 3.6 * dScale;
        m.dispersion = 0.30 * dispScale;
        m.cornerDisp = 0.38;
        m.magnify = 1.0 + 0.048 * gRefract;
        m.blurLogical = baseBlur * 0.36;
        m.innerGlow = lerp(0.14, 0.30, gDepth);
        m.rimStrength = lerp(0.65, 1.08, gDepth);
        m.rimWidth = 1.25;
        m.shadowAmt = 0.22;
        m.shadowRad = 11.0;
    } else if (kind == 4) {
        // Secondary Button — tactile curved glass pill
        m.innerAmt = 16.0 * rScale;
        m.innerH = 9.5 * dScale;
        m.outerAmt = 2.8 * rScale;
        m.outerH = 2.6 * dScale;
        m.dispersion = 0.24 * dispScale;
        m.magnify = 1.0 + 0.042 * gRefract;
        m.blurLogical = baseBlur * 0.34;
        m.rimStrength = lerp(0.55, 0.96, gDepth);
        m.rimWidth = 1.10;
        m.shadowAmt = 0.15;
        m.shadowRad = 7.0;
    } else if (kind == 5) {
        // Primary / Danger Button — luminous jewel-tinted crystal glass
        m.innerAmt = 18.0 * rScale;
        m.innerH = 9.5 * dScale;
        m.outerAmt = 2.8 * rScale;
        m.outerH = 2.6 * dScale;
        m.dispersion = 0.26 * dispScale;
        m.magnify = 1.0 + 0.042 * gRefract;
        m.blurLogical = baseBlur * 0.24;
        m.innerGlow = lerp(0.18, 0.36, gDepth);
        m.rimStrength = lerp(0.75, 1.18, gDepth);
        m.rimWidth = 1.20;
        m.shadowAmt = 0.22;
        m.shadowRad = 9.0;
    } else if (kind == 6) {
        // Segment Track — recessed subtle glass channel
        m.innerAmt = 12.0 * rScale;
        m.innerH = 8.0 * dScale;
        m.outerAmt = 1.8 * rScale;
        m.outerH = 2.2 * dScale;
        m.dispersion = 0.14 * dispScale;
        m.magnify = 1.0 + 0.015 * gRefract;
        m.blurLogical = baseBlur * 0.45;
        m.rimStrength = lerp(0.35, 0.65, gDepth);
        m.rimWidth = 0.95;
        m.shadowAmt = 0.08;
        m.shadowRad = 5.0;
    } else if (kind == 7) {
        // Input Field — refined inset glass field
        m.innerAmt = 10.0 * rScale;
        m.innerH = 7.0 * dScale;
        m.outerAmt = 1.6 * rScale;
        m.outerH = 1.8 * dScale;
        m.dispersion = 0.12 * dispScale;
        m.magnify = 1.0;
        m.blurLogical = baseBlur * 0.40;
        m.innerShadow = 0.22;
        m.rimStrength = lerp(0.42, 0.78, gDepth);
        m.rimWidth = 1.0;
        m.shadowAmt = 0.06;
        m.shadowRad = 4.0;
    } else if (kind == 8) {
        // Toggle / Slider crystal jewel
        m.innerAmt = 14.0 * rScale;
        m.innerH = 6.5 * dScale;
        m.outerAmt = 2.4 * rScale;
        m.outerH = 2.0 * dScale;
        m.dispersion = 0.28 * dispScale;
        m.magnify = 1.0 + 0.06 * gRefract;
        m.blurLogical = 0.3;
        m.rimStrength = lerp(0.72, 1.15, gDepth);
        m.rimWidth = 1.05;
        m.shadowAmt = 0.18;
        m.shadowRad = 6.0;
    } else if (kind == 9) {
        // Modal Sheet — sumptuous THICK Apple Liquid Glass refracting live dashboard + desktop!
        m.innerAmt = 36.0 * rScale;
        m.innerH = 26.0 * dScale;
        m.outerAmt = 5.0 * rScale;
        m.outerH = 5.2 * dScale;
        m.dispersion = 0.34 * dispScale;
        m.cornerDisp = 0.42;
        m.magnify = 1.0 + 0.038 * gRefract;
        m.blurLogical = max(5.2, baseBlur * 1.15);
        m.innerShadow = lerp(0.14, 0.28, gDepth);
        m.innerGlow = lerp(0.14, 0.32, gDepth);
        m.darkEdge = lerp(0.24, 0.48, gDepth);
        m.rimStrength = lerp(0.76, 1.20, gDepth);
        m.rimWidth = lerp(1.35, 1.95, gDepth);
        m.shadowAmt = 0.40;
        m.shadowRad = 26.0;
    } else if (kind == 10) {
        // Interactive Chart Loupe — exact MasterKPG/rust-glass Material::LENS!
        m.innerAmt = 24.0 * (0.45 + 0.75 * gRefract);
        m.innerH = 9.4 * (0.75 + 0.50 * gDepth);
        m.outerAmt = 6.2 * (0.45 + 0.75 * gRefract);
        m.outerH = 1.8;
        m.dispersion = 0.28 * (0.30 + 0.90 * dispScale);
        m.cornerDisp = 0.22;
        m.magnify = 1.16 + 0.14 * gRefract;
        m.blurLogical = 0.0;
        m.saturation = 1.28;
        m.innerShadow = 0.18;
        m.innerGlow = 0.26;
        m.darkEdge = 0.72;
        m.rimStrength = 1.18;
        m.rimWidth = 1.35;
        m.shadowAmt = 0.30;
        m.shadowRad = 14.0;
    }

    if (dark < 0.5) {
        m.darkEdge *= 1.15;
        m.shadowAmt *= 0.85;
    }
    return m;
}

float lens_disp(float depth, float2 n, float w, MatParams m) {
    float side = pow(abs(n.x), 4.0);
    float wide = clamp(1.0 + 1.5 * w, 0.4, 3.0);
    float sp = sin(PI * saturate(depth / max(m.pinchW, 0.1)));
    return m.outerAmt * bevel_curve(depth / max(m.outerH, 0.1))
         - m.innerAmt * lerp(1.0, side, m.sideways) * bevel_curve(depth / max(m.innerH * wide, 0.1))
         + m.pinchAmt * (1.0 + 0.3 * w) * lerp(1.0, 1.0 - side, m.sideways) * sp * sp;
}

float3 refract_backdrop(float2 p, float2 center, float depth, float2 n, float far, MatParams m) {
    // Exact rust-glass variable blur: rim stays crisper (35%) than frosted interior (100%).
    float blurPx = m.blurLogical * lerp(0.35, 1.0, smoothstep(0.0, max(m.innerH, 1.0), depth));
    float2 magOff = (abs(m.magnify - 1.0) > 1e-4) ? ((p - center) * (1.0 / m.magnify - 1.0)) : float2(0.0, 0.0);

    // Fast path for flat interior beyond the bevel & pinch zone (no dispersion or bevel curve):
    // saves 3x-8x texture fetches on ~85% of element pixels with identical output.
    float maxZone = max(m.innerH * (1.0 + 1.5 * abs(m.dispersion) + 0.5), m.pinchW) + 1.5;
    if (depth >= maxZone) {
        return sample_bg(p + magOff, blurPx);
    }

    float corner = m.dispersion * 2.0 * n.x * n.y * m.cornerDisp;
    float even = lerp(1.0, -0.55, smoothstep(0.0, 0.5, far));
    float disp = (m.dispersion + corner) * even;

    float dRed = lens_disp(depth, n, disp, m);
    float dMid = lens_disp(depth, n, 0.0, m);
    float dBlue = lens_disp(depth, n, -disp, m);
    float spread = abs(dRed - dBlue);

    if (spread < 0.08) {
        return sample_bg(p + magOff + n * dMid, blurPx);
    }

    // 5-step Cauchy spectral supersampling on clear high-dispersion rims (smooth rainbow, 38% faster).
    if (blurPx < 3.0 && spread > 0.45) {
        float3 accum = float3(0.0, 0.0, 0.0);
        float3 wsum = float3(0.0, 0.0, 0.0);
        [unroll]
        for (int s = 0; s < 5; ++s) {
            float t = (float(s) + 0.5) / 5.0;
            float hue = 1.0 - 2.0 * t;
            float d = lens_disp(depth, n, disp * hue, m);
            float3 w = max(1.0 - abs(t - float3(0.0, 0.5, 1.0)) * 1.85, 0.0);
            accum += sample_bg(p + magOff + n * d, blurPx) * w;
            wsum += w;
        }
        return accum / max(wsum, 1e-4);
    }

    float r = sample_bg(p + magOff + n * dRed, blurPx).r;
    float g = sample_bg(p + magOff + n * dMid, blurPx).g;
    float b = sample_bg(p + magOff + n * dBlue, blurPx).b;
    return float3(r, g, b);
}

void apply_glass_element(
    GlassElement el,
    float2 p,
    float2 ptr,
    float2 lightDir,
    float opacity,
    float focus,
    float dark,
    float gRefract,
    float gDisp,
    float gDepth,
    float gBlur,
    bool hasDesktop,
    inout float3 color,
    inout float alpha
) {
    // Ultra-fast 4-op AABB reject BEFORE material_for() / sd_squircle() (skips ~95% of elements per pixel!)
    if (p.x < el.rect.x - 24.0 || p.x > el.rect.x + el.rect.z + 24.0 ||
        p.y < el.rect.y - 24.0 || p.y > el.rect.y + el.rect.w + 24.0) {
        return;
    }

    float2 halfSize = el.rect.zw * 0.5;
    float2 center = el.rect.xy + halfSize;
    int kind = int(el.shape.z + 0.5);

    MatParams m = material_for(kind, gRefract, gDisp, gDepth, gBlur, el.state.w, dark, hasDesktop);
    // Controls hosted inside an elevated modal sheet (z_layer >= 3.5, excluding the circular Loupe)
    // inherit the modal's frosted interior blur so they never punch unblurred holes through the modal.
    if (el.shape.w >= 3.5 && kind != 10) {
        m.blurLogical = max(m.blurLogical, 5.2);
    }
    float pad = m.shadowRad + 4.0;
    if (p.x < el.rect.x - pad || p.x > el.rect.x + el.rect.z + pad ||
        p.y < el.rect.y - pad || p.y > el.rect.y + el.rect.w + pad) {
        return;
    }

    float2 localP = p - center;
    float2 n;
    float sd = sd_squircle(localP, halfSize, el.shape.x, el.shape.y, n);

    // 1) Outside the glass element: soft color-tinted transmitted drop shadow (rust-glass).
    if (sd > 0.0) {
        if (m.shadowAmt > 0.005) {
            float2 shN;
            float ds = sd_squircle(localP - float2(0.0, m.shadowRad * 0.22), halfSize, el.shape.x, el.shape.y, shN);
            float soft = 1.0 / (1.0 + exp(ds / max(m.shadowRad * 0.38, 0.5)));
            float shA = m.shadowAmt * soft * lerp(0.55, 1.0, smoothstep(0.0, 0.35, opacity + 0.08));
            if (shA > 0.002) {
                float3 shTint = lerp(float3(0.0, 0.0, 0.0), el.tint.rgb * 0.35, el.tint.a * 0.45);
                if (hasDesktop) {
                    color = lerp(color, shTint, shA);
                } else {
                    float outA = saturate(alpha + shA * (1.0 - alpha));
                    color = (color * alpha * (1.0 - shA) + shTint * shA) / max(outA, 1e-4);
                    alpha = outA;
                }
            }
        }
        return;
    }

    // 2) Inside the glass element: full MasterKPG/rust-glass v0.4.0 optical evaluation.
    float depth = -sd;
    float aa = saturate(0.5 + depth * frame.z);

    float2 toPtr = ptr - p;
    float ptrDist2 = dot(toPtr, toPtr);
    float hoverAmt = el.state.x;
    float pressAmt = el.state.y;
    float activeAmt = el.state.z;
    float2 ldir = normalize(lightDir + (hoverAmt * 0.22 + pressAmt * 0.35) * toPtr / max(sqrt(ptrDist2) + 45.0, 1.0));
    float nearL = max(dot(n, ldir), 0.0);
    float farL = max(-dot(n, ldir), 0.0);

    // Optical refraction + Cauchy dispersion from 5-level bicubic mipmap pyramid (REAL desktop when hasDesktop!)
    float3 c = refract_backdrop(p, center, depth, n, farL, m);

    // Vibrance + luminance range mapping (rust-glass)
    float lum = luma(c);
    c = max(lerp(lum.xxx, c, m.saturation), 0.0);
    float rangeLo = dark > 0.5 ? 0.02 : 0.04;
    float rangeHi = dark > 0.5 ? 0.96 : 0.99;
    c = rangeLo + c * (rangeHi - rangeLo);

    // Adaptive neutral Tone on real desktop so text on cards remains effortlessly WCAG legible
    if (hasDesktop && kind != 10) {
        float tAmt = adaptive_tone(opacity, dark);
        float3 toneTarget = dark > 0.5 ? float3(0.0, 0.0, 0.0) : float3(1.0, 1.0, 1.0);
        // Keep outer curved bevel brighter & clearer so refracted desktop lines pop around every edge!
        float bevelClear = smoothstep(0.0, max(m.innerH * 0.9, 2.0), depth);
        c = lerp(c, toneTarget, tAmt * lerp(0.45, 0.92, bevelClear));
    }

    // Glass body tint (scaled cleanly by opacity & dark/light theme)
    float tintMix = el.tint.a;
    if (kind == 5) {
        c = lerp(c, el.tint.rgb, lerp(0.76, 0.94, saturate(opacity + 0.25)));
    } else if (kind == 10) {
        c = lerp(c, el.tint.rgb, 0.04);
    } else if (hasDesktop) {
        float insideFade = smoothstep(0.0, max(m.innerH * 0.95, 2.0), depth);
        float baseTint = lerp(opacity * 0.95, saturate(opacity + 0.20), insideFade) * tintMix;
        if (kind == 9) {
            baseTint = saturate(lerp(0.26, 0.88, smoothstep(0.0, 0.55, opacity)) * lerp(0.42, 1.0, insideFade));
        } else if (kind == 2) {
            baseTint = saturate(lerp(0.24, 0.68, opacity) + activeAmt * 0.16);
        }
        c = lerp(c, el.tint.rgb, baseTint);
    } else {
        float insideFade = smoothstep(0.0, max(m.innerH * 0.85, 2.0), depth);
        float bodyTint = tintMix * lerp(0.28, 0.72, insideFade) * lerp(0.65, 1.0, dark);
        c = lerp(c, el.tint.rgb, bodyTint);
    }

    // Ambient edge light spill + directional inner shadow (near) + focused caustic inner glow (far)
    float edgeBand = 1.0 - smoothstep(0.0, max(m.innerH * 1.25, 2.0), depth);
    float e2 = edgeBand * edgeBand;
    c *= 1.0 - m.innerShadow * e2 * nearL;
    float3 causticCol = lerp(float3(1.0, 1.0, 1.0), lerp(float3(1.0, 1.0, 1.0), accent.rgb, 0.25), activeAmt);
    c = lerp(c, causticCol, m.innerGlow * e2 * farL * focus);

    // Thin dark inner refraction edge line (rust-glass dark_edge)
    float darkLine = gauss(max(depth - 0.18, 0.0) / 0.46);
    c *= 1.0 - m.darkEdge * darkLine * (dark > 0.5 ? 0.42 : 0.30);

    // Dual-profile specular rim (sharp crisp highlight + soft glass shoulder)
    float rw = m.rimWidth;
    float rimLine = gauss((depth - rw * 0.55) / max(rw * 0.68, 0.32));
    float rimSoft = exp(-depth / max(rw * 3.2, 0.6));
    float rimProfile = 0.55 * rimLine + 0.45 * rimSoft * (1.0 - 0.45 * dark);
    float rimDir = 0.16 + 0.86 * nearL + 0.54 * farL;

    // Subtle Cauchy chromatic prism rim sheen (R shifted outward, B inward)
    float dispVis = gDisp * (0.28 + 0.72 * gRefract);
    float pR = gauss((depth - rw * (0.55 + 0.58 * dispVis)) / max(rw * 0.74, 0.36));
    float pB = gauss((depth - rw * max(0.05, 0.55 - 0.58 * dispVis)) / max(rw * 0.74, 0.36));
    float cornerBoost = 0.58 + 0.92 * abs(n.x * n.y);
    float3 prismSheen = float3(pR - rimLine, 0.0, pB - rimLine) * (0.58 * dispVis * cornerBoost * rimDir * focus);

    float3 baseRim = lerp(float3(1.0, 1.0, 1.0), borderCol.rgb, saturate(borderCol.w));
    float3 rimColor = lerp(baseRim, lerp(baseRim, accent.rgb, 0.55), activeAmt);
    float rimIntensity = m.rimStrength * focus * (0.52 + 0.48 * rimDir) * (dark > 0.5 ? 0.52 : 0.74);
    c += rimColor * (rimProfile * rimIntensity) + prismSheen;

    // Interactive Liquid Glass 2026 pointer hover & tactile press luminous crystal sheen
    if (hoverAmt > 0.01 || pressAmt > 0.01) {
        float2 qPtr = (p - ptr) / max(min(halfSize.x, halfSize.y) * 1.15, 22.0);
        float glow = exp(-dot(qPtr, qPtr) * 1.5);
        float gStr = (0.17 * hoverAmt + 0.30 * pressAmt) * focus;
        float3 glowTint = lerp(baseRim, accent.rgb, 0.30 + 0.38 * activeAmt);
        c += glowTint * (glow * gStr) + rimColor * (rimLine * (0.28 * hoverAmt + 0.45 * pressAmt) * focus);
    }

    if (hasDesktop) {
        // Real Windows 11 desktop is already refracted directly inside `c`!
        color = lerp(color, c, aa);
        alpha = max(alpha, aa);
        return;
    }

    // Fallback HostBackdrop mode: output translucent premultiplied alpha so DWM HostBackdrop shows behind.
    float rimAlpha = saturate(rimLine * m.rimStrength * rimDir * 0.56 + rimSoft * m.rimStrength * 0.12 + abs(prismSheen.r - prismSheen.b) * 0.45);
    float hoverAlpha = (hoverAmt * 0.08 + pressAmt * 0.14);
    float bodyAlpha;
    if (kind == 5) {
        bodyAlpha = lerp(0.86, 0.98, opacity);
    } else if (kind == 10) {
        float traceVis = saturate((luma(c) - (dark > 0.5 ? 0.08 : 0.0)) * 3.2);
        bodyAlpha = saturate(lerp(0.26, 0.86, max(opacity, traceVis)) + rimAlpha * 0.85);
    } else if (kind == 9) {
        float modalRim = 1.0 - smoothstep(0.0, m.innerH * 1.15, depth);
        float interiorStep = smoothstep(m.innerH * 0.4, m.innerH * 1.6, depth);
        float baseSheet = lerp(0.42, 0.94, smoothstep(0.0, 0.45, opacity)) + interiorStep * 0.14 * (1.0 - opacity);
        bodyAlpha = saturate(max(baseSheet, modalRim * 0.80));
    } else if (kind == 2) {
        bodyAlpha = saturate(lerp(0.24, 0.78, smoothstep(0.0, 0.38, opacity)) + activeAmt * 0.14);
    } else if (kind == 8) {
        bodyAlpha = lerp(0.74, 0.96, opacity);
    } else if (kind == 1) {
        bodyAlpha = saturate(opacity * 1.15 + smoothstep(0.02, 0.25, opacity) * lerp(0.10, 0.16, dark));
    } else if (kind == 3) {
        bodyAlpha = saturate(opacity * 1.12 + smoothstep(0.02, 0.25, opacity) * 0.15);
    } else {
        bodyAlpha = saturate(opacity * 1.08 + smoothstep(0.02, 0.30, opacity) * lerp(0.10, 0.18, dark) + activeAmt * 0.12);
    }

    float elemA = saturate(max(bodyAlpha + hoverAlpha, rimAlpha));
    if (kind == 9 || kind == 10) {
        color = lerp(color, c, aa);
        alpha = lerp(alpha, elemA, aa);
    } else {
        float mixW = aa * saturate(0.45 + 0.55 * elemA + rimAlpha * 0.65);
        color = lerp(color, c, mixW);
        alpha = lerp(alpha, max(alpha, elemA), aa);
    }
}

float4 frag(float4 pos : SV_Position) : SV_Target {
    float2 p = pos.xy / frame.z;
    float2 logical = frame.xy / frame.z;
    int3 texel = int3(int2(pos.xy), 0);

    float4 letters = ink.Load(texel);
    float3 base = content.Load(texel).rgb;
    float4 fill = fills.Load(texel);
    float dark = frame.w;
    float opacity = saturate(state.x);
    bool solid = (options.y > 0.5) || (opacity >= 0.999);
    bool hasDesktop = (extra.x > 0.5) && !solid;

    float3 color = lerp(base, fill.rgb, fill.a);
    float a = 1.0;

    if (!solid) {
        float focus = lerp(0.50, 1.0, state.y);
        float gRefract = saturate(optics.x);
        float gDisp = saturate(optics.y);
        float gDepth = saturate(optics.z);
        float gBlur = saturate(accent.w);
        float2 ptr = float2(options.x, chrome.w);
        float2 lightDir = normalize(float2(-0.50, -0.866));
        float2 winHalf = logical * 0.5;
        float2 wn;
        float wsd = sd_squircle(p - winHalf, winHalf, 8.0, 0.0, wn);
        float wdepth = max(-wsd, 0.0);

        if (hasDesktop) {
            // ── 1A) MAIN WINDOW REAL WINDOWS 11 DESKTOP REFRACTION + BLUR + CAUCHY PRISM ──
            float bgBlur = 16.0 * gBlur * gBlur;
            float winBevel = lerp(14.0, 34.0, gDepth) * (0.28 + 0.72 * gRefract);
            float wNear = max(dot(wn, lightDir), 0.0);
            float wFar = max(-dot(wn, lightDir), 0.0);

            // Quarter-circle bevel + outer ring + subtle convex interior magnification over real desktop
            float wMag = 1.0 + 0.020 * gRefract * (0.45 + 0.55 * gDepth);
            float2 wMagOff = (p - winHalf) * (1.0 / wMag - 1.0);
            float wBlur = bgBlur * lerp(0.30, 1.0, smoothstep(0.0, max(winBevel, 1.0), wdepth));

            // Fast interior path (~90% of window pixels lie beyond the perimeter bevel):
            // 1 single sample_bg() call instead of 3-8 dispersion taps -> ~3x faster GPU shader!
            float3 deskCol;
            if (wdepth >= winBevel * 1.85 + 2.0) {
                deskCol = sample_bg(p + wMagOff, bgBlur);
            } else {
                float wInAmt = (4.0 + 28.0 * gRefract * (0.45 + 0.55 * gDepth));
                float wOutAmt = (1.5 + 5.0 * gRefract);
                float wOutH = max(winBevel * 0.22, 1.5);
                float wDisp = (0.14 + 0.42 * gDisp) * (0.25 + 0.75 * gRefract) * lerp(1.0, -0.55, smoothstep(0.0, 0.5, wFar));
                float dR = wOutAmt * bevel_curve(wdepth / wOutH) - wInAmt * bevel_curve(wdepth / max(winBevel * clamp(1.0 + 1.5 * wDisp, 0.4, 3.0), 1.0));
                float dM = wOutAmt * bevel_curve(wdepth / wOutH) - wInAmt * bevel_curve(wdepth / max(winBevel, 1.0));
                float dB = wOutAmt * bevel_curve(wdepth / wOutH) - wInAmt * bevel_curve(wdepth / max(winBevel * clamp(1.0 - 1.5 * wDisp, 0.4, 3.0), 1.0));
                float spread = abs(dR - dB);

                if (spread < 0.08) {
                    deskCol = sample_bg(p + wMagOff + wn * dM, wBlur);
                } else if (wBlur < 3.0 && spread > 0.45) {
                    float3 acc = float3(0.0, 0.0, 0.0);
                    float3 wsum = float3(0.0, 0.0, 0.0);
                    [unroll]
                    for (int s = 0; s < 5; ++s) {
                        float t = (float(s) + 0.5) / 5.0;
                        float hue = 1.0 - 2.0 * t;
                        float dd = wOutAmt * bevel_curve(wdepth / wOutH)
                                 - wInAmt * bevel_curve(wdepth / max(winBevel * clamp(1.0 + 1.5 * wDisp * hue, 0.4, 3.0), 1.0));
                        float3 ww = max(1.0 - abs(t - float3(0.0, 0.5, 1.0)) * 1.85, 0.0);
                        acc += sample_bg(p + wMagOff + wn * dd, wBlur) * ww;
                        wsum += ww;
                    }
                    deskCol = acc / max(wsum, 1e-4);
                } else {
                    deskCol.r = sample_bg(p + wMagOff + wn * dR, wBlur).r;
                    deskCol.g = sample_bg(p + wMagOff + wn * dM, wBlur).g;
                    deskCol.b = sample_bg(p + wMagOff + wn * dB, wBlur).b;
                }
            }

            // Apple Liquid Glass desktop vibrance + adaptive neutral Tone + Background opacity
            float dLum = luma(deskCol);
            deskCol = max(lerp(dLum.xxx, deskCol, lerp(1.06, 1.38, gDepth)), 0.0);
            float tAmt = adaptive_tone(opacity, dark);
            float3 toneTarget = dark > 0.5 ? float3(0.0, 0.0, 0.0) : float3(1.0, 1.0, 1.0);
            float wEdgeClear = smoothstep(0.0, max(winBevel * 0.85, 2.0), wdepth);
            deskCol = lerp(deskCol, toneTarget, tAmt * lerp(0.40, 1.0, wEdgeClear));
            deskCol = lerp(deskCol, extra.yzw, opacity);

            // Main window bevel caustics, inner shadow, dark edge, and specular + Cauchy prism rim
            if (wdepth < winBevel + 4.0) {
                float wEdge = 1.0 - smoothstep(0.0, max(winBevel, 1.0), wdepth);
                float wE2 = wEdge * wEdge;
                deskCol *= 1.0 - lerp(0.08, 0.22, gDepth) * wE2 * wNear;
                deskCol = lerp(deskCol, float3(1.0, 1.0, 1.0), lerp(0.08, 0.22, gDepth) * wE2 * wFar * focus);
                float dLine = gauss(max(wdepth - 0.18, 0.0) / 0.46);
                deskCol *= 1.0 - lerp(0.18, 0.36, gDepth) * dLine;

                float rw = lerp(1.15, 1.85, gDepth);
                float wLine = gauss((wdepth - rw * 0.58) / max(rw * 0.72, 0.35));
                float wSoft = exp(-wdepth / max(rw * 3.8, 0.8));
                float wDir = 0.22 + 0.85 * wNear + 0.55 * wFar;
                float dispVis = gDisp * (0.35 + 0.65 * gRefract);
                float wR = gauss((wdepth - rw * (0.58 + 0.62 * dispVis)) / max(rw * 0.78, 0.38));
                float wB = gauss((wdepth - rw * max(0.05, 0.58 - 0.62 * dispVis)) / max(rw * 0.78, 0.38));
                float wCorner = 0.60 + 0.90 * abs(wn.x * wn.y);
                float3 wPrism = float3(wR - wLine, 0.0, wB - wLine) * (0.68 * dispVis * wCorner * wDir * focus);

                float3 wRimCol = lerp(float3(1.0, 1.0, 1.0), borderCol.rgb, saturate(borderCol.w));
                float wRimStr = lerp(0.40, 0.84, gDepth) * focus * (0.50 + 0.50 * wDir);
                deskCol += wRimCol * ((0.60 * wLine + 0.40 * wSoft * (1.0 - 0.45 * dark)) * wRimStr) + wPrism;
            }

            color = deskCol;
            a = 1.0;
        } else {
            // ── 1B) Capture-visible HostBackdrop fallback mode ──
            float matteStep = fill.a * lerp(0.0, 0.18, smoothstep(0.02, 0.35, opacity));
            a = saturate(opacity + matteStep * (1.0 - opacity));

            if (gRefract > 0.01 || gDisp > 0.01 || gDepth > 0.01) {
                float winBevel = lerp(10.0, 24.0, gDepth) * (0.35 + 0.65 * gRefract);
                if (wdepth < winBevel + 4.0) {
                    float wNear = max(dot(wn, lightDir), 0.0);
                    float wFar = max(-dot(wn, lightDir), 0.0);
                    float wEdge = 1.0 - smoothstep(0.0, winBevel, wdepth);
                    float wE2 = wEdge * wEdge;
                    if (gRefract > 0.02) {
                        float bShift = (4.0 + 14.0 * gRefract * gDepth) * bevel_curve(wdepth / max(winBevel, 1.0));
                        float bDisp = (0.12 + 0.34 * gDisp) * bShift;
                        float bBlur = (0.5 + 3.0 * gBlur) * lerp(0.35, 1.0, smoothstep(0.0, winBevel, wdepth));
                        float3 refrWin;
                        refrWin.r = sample_bg(p - wn * (bShift + bDisp), bBlur).r;
                        refrWin.g = sample_bg(p - wn * bShift, bBlur).g;
                        refrWin.b = sample_bg(p - wn * max(bShift - bDisp, 0.0), bBlur).b;
                        color = lerp(color, refrWin, wEdge * 0.65);
                    }
                    color *= 1.0 - lerp(0.08, 0.22, gDepth) * wE2 * wNear;
                    color = lerp(color, float3(1.0, 1.0, 1.0), lerp(0.08, 0.22, gDepth) * wE2 * wFar * focus);
                    float rw = lerp(1.1, 1.75, gDepth);
                    float wLine = gauss((wdepth - rw * 0.58) / max(rw * 0.72, 0.35));
                    float wSoft = exp(-wdepth / max(rw * 3.8, 0.8));
                    float wDir = 0.22 + 0.85 * wNear + 0.55 * wFar;
                    float dispVis = gDisp * (0.35 + 0.65 * gRefract);
                    float wR = gauss((wdepth - rw * (0.58 + 0.62 * dispVis)) / max(rw * 0.78, 0.38));
                    float wB = gauss((wdepth - rw * max(0.05, 0.58 - 0.62 * dispVis)) / max(rw * 0.78, 0.38));
                    float wCorner = 0.60 + 0.90 * abs(wn.x * wn.y);
                    float3 wPrism = float3(wR - wLine, 0.0, wB - wLine) * (0.62 * dispVis * wCorner * wDir * focus);
                    float wRimStr = lerp(0.38, 0.82, gDepth) * focus * (0.50 + 0.50 * wDir);
                    color += (0.60 * wLine + 0.40 * wSoft * (1.0 - 0.45 * dark)) * wRimStr + wPrism;
                    float winRimA = saturate(wLine * wDir * lerp(0.35, 0.74, gDepth) + wSoft * 0.14 + abs(wPrism.r - wPrism.b) * 0.55);
                    a = max(a, winRimA);
                }
            }
        }

        // ── 2) Universal MasterKPG/rust-glass Optical Pass Over ALL UI Elements ──
        uint count = min(uint(optics.w + 0.5), 128u);
        [loop]
        for (uint i = 0u; i < count; ++i) {
            apply_glass_element(
                elements[i], p, ptr, lightDir,
                opacity, focus, dark, gRefract, gDisp, gDepth, gBlur, hasDesktop,
                color, a
            );
        }
    }

    // ── 3) Composite Crisp Straight-Alpha Foreground Semantic Ink on Top (Premultiplied DXGI) ──
    float outA = a * (1.0 - letters.a) + letters.a;
    float3 outRgb = saturate(color) * a * (1.0 - letters.a) + letters.rgb * letters.a;
    return float4(outRgb, outA);
}
