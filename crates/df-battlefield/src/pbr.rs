//! Shared Physically-Based Rendering (PBR) lighting and HDR Image-Based Lighting (IBL) for the
//! battle engine's rigged figures, weapons, and NeDO cloth garments.
//!
//! Pure lighting math and cubemap prefiltering compile natively for unit tests; the GPU cubemap
//! and bind group live under `cfg(target_arch = "wasm32")`.

use std::f32::consts::PI;

/// Number of specular reflection mip levels in the prefiltered IBL cubemap (128..4).
pub const IBL_MIP_LEVELS: u32 = 6;
/// Base face resolution of the prefiltered specular IBL cubemap (128x128 for crisp
/// metal/clearcoat reflections).
pub const IBL_BASE_SIZE: usize = 128;
/// Byte size of the `PbrLight` uniform buffer shared by `model.wgsl` and `cloth_render.wgsl`.
/// Layout:
/// - `key_dir_intensity: vec4f` (16)
/// - `key_colour_ibl: vec4f` (16)
/// - `fill_dir_intensity: vec4f` (16)
/// - `fill_colour_ao: vec4f` (16)
/// - `overrides: vec4f` (roughness_scale, metallic_bias, normal_scale, env_rotation_rad) (16)
/// - `sweat: vec4f` (intensity, beads, flow_speed, skin_focus) (16)
/// - `cinema: vec4f` (anisotropy, glints, clearcoat, unused) (16)
/// - `sh: array<vec4f, 9>` (144)
///
/// Total = 256 bytes.
pub const PBR_UNIFORM_BYTES: u64 = 256;

/// Runtime PBR lighting controls shared between the battlefield and the Character Creator.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PbrLightSettings {
    /// Sun azimuth in degrees around +Y (0 = +Z, 90 = +X).
    pub sun_azimuth_deg: f32,
    /// Sun elevation above the horizon in degrees (5..88).
    pub sun_elevation_deg: f32,
    /// Linear RGB radiance tint of the key directional sun light.
    pub key_colour: [f32; 3],
    /// Radiance multiplier of the key directional sun light.
    pub key_intensity: f32,
    /// Linear RGB tint of the soft opposite-side fill light.
    pub fill_colour: [f32; 3],
    /// Radiance multiplier of the fill light.
    pub fill_intensity: f32,
    /// Multiplier for diffuse SH irradiance and specular IBL cubemap reflections.
    pub ibl_intensity: f32,
    /// Multiplier for ambient occlusion strength.
    pub ao_strength: f32,
    /// Roughness multiplier (1.0 = authored material).
    pub roughness_scale: f32,
    /// Additive metallic offset (0.0 = authored material).
    pub metallic_bias: f32,
    /// Normal map strength multiplier (1.0 = authored material).
    pub normal_scale: f32,
    /// Environment cubemap rotation around +Y in degrees.
    pub env_rotation_deg: f32,
    /// Character skin sweat / perspiration intensity (`0.0` dry .. `1.0` drenched).
    pub sweat_intensity: f32,
    /// Micro-bead & droplet relief strength (`0.0` sheen film only .. `1.0` heavy beading).
    pub sweat_beads: f32,
    /// Animated gravity rivulet trickle speed (`0.0` frozen .. `1.5` heavy exertion).
    pub sweat_flow: f32,
    /// Anatomical skin-zone & dielectric masking (`1.0` face/neck/chest/arms skin .. `0.0`
    /// full-body wetness).
    pub sweat_skin_focus: f32,
    /// Anisotropic GGX brushed-metal & silk highlight stretch (`0.0` isotropic .. `1.0` brushed).
    pub anisotropy: f32,
    /// Stochastic microfacet glint sparkle intensity (`0.0` off .. `1.5` intense).
    pub glints: f32,
    /// Lacquered / enameled / polished-paint clearcoat on hard/metallic surfaces (`0.0` .. `1.0`).
    pub clearcoat: f32,
}

impl Default for PbrLightSettings {
    fn default() -> Self {
        Self {
            sun_azimuth_deg: 42.0,
            sun_elevation_deg: 56.0,
            key_colour: [1.0, 0.95, 0.87],
            key_intensity: 2.35,
            fill_colour: [0.68, 0.80, 1.0],
            fill_intensity: 0.42,
            ibl_intensity: 1.05,
            ao_strength: 1.0,
            roughness_scale: 1.0,
            metallic_bias: 0.0,
            normal_scale: 1.0,
            env_rotation_deg: 0.0,
            sweat_intensity: 0.0,
            sweat_beads: 0.80,
            sweat_flow: 0.65,
            sweat_skin_focus: 0.85,
            anisotropy: 0.62,
            glints: 0.70,
            clearcoat: 0.36,
        }
    }
}

impl PbrLightSettings {
    /// Unit vector pointing toward the key directional light.
    #[must_use]
    pub fn key_direction(&self) -> [f32; 3] {
        let az = self.sun_azimuth_deg.to_radians();
        let el = self.sun_elevation_deg.clamp(5.0, 89.0).to_radians();
        let ce = el.cos();
        [ce * az.sin(), el.sin(), ce * az.cos()]
    }

    /// Unit vector pointing toward a soft opposite-side sky fill light.
    #[must_use]
    pub fn fill_direction(&self) -> [f32; 3] {
        let az = (self.sun_azimuth_deg + 165.0).to_radians();
        let el = 24.0_f32.to_radians();
        let ce = el.cos();
        [ce * az.sin(), el.sin(), ce * az.cos()]
    }
}

/// 2nd-order (L2, 9-coefficient) Spherical Harmonics diffuse irradiance in linear RGB,
/// pre-multiplied by the Lambertian cosine-lobe convolution weights (`A_0`, `A_1`, `A_2`) and
/// SH basis normalization factors so the shader evaluates irradiance with 9 dot products.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ShIrradiance {
    pub coeffs: [[f32; 3]; 9],
}

impl Default for ShIrradiance {
    fn default() -> Self {
        // Balanced outdoor sky/ground fallback before an HDR cubemap arrives.
        let mut coeffs = [[0.0_f32; 3]; 9];
        // L0 (constant ambient)
        coeffs[0] = [0.46, 0.48, 0.52];
        // L1y (sky-above vs warm ground-below gradient)
        coeffs[1] = [0.10, 0.14, 0.22];
        // Mild directional warmth toward default sun
        coeffs[2] = [0.06, 0.05, 0.04];
        coeffs[3] = [0.06, 0.05, 0.04];
        Self { coeffs }
    }
}

/// Projects 6 cubemap faces (`+X, -X, +Y, -Y, +Z, -Z`, each `size x size` linear RGB) into
/// pre-convolved L2 Spherical Harmonics diffuse irradiance (`irradiance(n) / PI`).
#[must_use]
pub fn sh_from_cubemap_faces(
    size: usize,
    faces: &[Vec<[f32; 3]>; 6],
    exposure: f32,
) -> ShIrradiance {
    if size == 0 {
        return ShIrradiance::default();
    }
    let mut accum = [[0.0_f64; 3]; 9];
    let mut weight_sum = 0.0_f64;
    let inv_size = 1.0 / size as f64;
    // Clamp extreme solar disc spikes so diffuse SH stays smooth and free of ringing.
    let radiance_cap = 16.0_f32;

    for (face_idx, face) in faces.iter().enumerate() {
        if face.len() != size * size {
            return ShIrradiance::default();
        }
        for y in 0..size {
            let v = 2.0 * (y as f64 + 0.5) * inv_size - 1.0;
            for x in 0..size {
                let u = 2.0 * (x as f64 + 0.5) * inv_size - 1.0;
                let dir = cube_face_dir(face_idx, u, v);
                // Differential solid angle of a cubemap texel: dOmega = 4 / (1 + u^2 + v^2)^(3/2)
                let tmp = 1.0 + u * u + v * v;
                let d_omega = 4.0 / (tmp * tmp.sqrt());
                weight_sum += d_omega;

                let rgb = face[y * size + x];
                let r = (rgb[0] * exposure).clamp(0.0, radiance_cap) as f64;
                let g = (rgb[1] * exposure).clamp(0.0, radiance_cap) as f64;
                let b = (rgb[2] * exposure).clamp(0.0, radiance_cap) as f64;

                let basis = sh_basis(dir[0], dir[1], dir[2]);
                for k in 0..9 {
                    let w = basis[k] * d_omega;
                    accum[k][0] += r * w;
                    accum[k][1] += g * w;
                    accum[k][2] += b * w;
                }
            }
        }
    }

    if weight_sum <= 1e-9 {
        return ShIrradiance::default();
    }
    // Normalize integral to 4*PI steradians, then multiply by Ramamoorthi cosine convolution / PI
    // and the shader evaluation basis constants so the shader uses simple unnormalized polynomials.
    let norm = (4.0 * std::f64::consts::PI) / weight_sum;
    // Cosine lobe factors divided by PI: A0/pi = 1.0, A1/pi = 2/3, A2/pi = 1/4.
    const CONVOLVE: [f64; 9] = [
        1.0,
        2.0 / 3.0,
        2.0 / 3.0,
        2.0 / 3.0,
        0.25,
        0.25,
        0.25,
        0.25,
        0.25,
    ];
    // Fold basis normalization constants once so WGSL evaluates:
    // c0 + c1*y + c2*z + c3*x + c4*(x*y) + c5*(y*z) + c6*(3*z^2 - 1) + c7*(x*z) + c8*(x^2 - y^2)
    let eval_scale: [f64; 9] = [
        0.28209479177387814, // Y00
        0.4886025119029199,  // Y1,-1 (y)
        0.4886025119029199,  // Y1,0  (z)
        0.4886025119029199,  // Y1,1  (x)
        1.0925484305920792,  // Y2,-2 (xy)
        1.0925484305920792,  // Y2,-1 (yz)
        0.31539156525252005, // Y2,0  (3z^2 - 1)
        1.0925484305920792,  // Y2,1  (xz)
        0.5462742152960396,  // Y2,2  (x^2 - y^2)
    ];

    let mut coeffs = [[0.0_f32; 3]; 9];
    for k in 0..9 {
        let factor = norm * CONVOLVE[k] * eval_scale[k];
        coeffs[k] = [
            (accum[k][0] * factor) as f32,
            (accum[k][1] * factor) as f32,
            (accum[k][2] * factor) as f32,
        ];
    }
    ShIrradiance { coeffs }
}

fn sh_basis(x: f64, y: f64, z: f64) -> [f64; 9] {
    [
        0.28209479177387814,
        0.4886025119029199 * y,
        0.4886025119029199 * z,
        0.4886025119029199 * x,
        1.0925484305920792 * x * y,
        1.0925484305920792 * y * z,
        0.31539156525252005 * (3.0 * z * z - 1.0),
        1.0925484305920792 * x * z,
        0.5462742152960396 * (x * x - y * y),
    ]
}

fn cube_face_dir(face: usize, u: f64, v: f64) -> [f64; 3] {
    let raw = match face {
        0 => [1.0, -v, -u],
        1 => [-1.0, -v, u],
        2 => [u, 1.0, v],
        3 => [u, -1.0, -v],
        4 => [u, -v, 1.0],
        _ => [-u, -v, -1.0],
    };
    let len = (raw[0] * raw[0] + raw[1] * raw[1] + raw[2] * raw[2]).sqrt();
    [raw[0] / len, raw[1] / len, raw[2] / len]
}

/// Builds the 6-mip GGX-prefiltered HDR specular IBL cubemap (`128 -> 4`) from `src_faces`.
///
/// Mip 0 holds the crisp 128x128 resampled environment (`roughness = 0.0`), while mips
/// `1..IBL_MIP_LEVELS` perform Karis split-sum GGX importance sampling across all 6 cubemap faces
/// using a Hammersley sequence so polished metals reflect crisp sky detail while rough
/// dielectrics (skin, cloth, stone) receive smooth, physically convolved reflections.
#[must_use]
pub fn build_prefiltered_mips(
    src_size: usize,
    src_faces: &[Vec<[f32; 3]>; 6],
    exposure: f32,
) -> Vec<(usize, [Vec<[f32; 3]>; 6])> {
    let mut mips = Vec::with_capacity(IBL_MIP_LEVELS as usize);
    let base = resample_cubemap(src_size, src_faces, IBL_BASE_SIZE, exposure);
    // Downsample cascade (64 -> 32 -> 16) prevents aliasing bright sun texels when integrating.
    let mip64 = downsample_half(IBL_BASE_SIZE, &base, IBL_BASE_SIZE / 2);
    let mip32 = downsample_half(IBL_BASE_SIZE / 2, &mip64, IBL_BASE_SIZE / 4);
    let mip16 = downsample_half(IBL_BASE_SIZE / 4, &mip32, IBL_BASE_SIZE / 8);
    mips.push((IBL_BASE_SIZE, base));

    let sample_counts = [16_u32, 24, 32, 48, 64];
    for level in 1..IBL_MIP_LEVELS {
        let next_size = (IBL_BASE_SIZE >> level).max(1);
        let roughness = (level as f32) / ((IBL_MIP_LEVELS - 1) as f32);
        let samples = sample_counts[(level - 1) as usize];
        let (src_ref, src_dim) = match level {
            1 => (&mip64, IBL_BASE_SIZE / 2),
            2 => (&mip32, IBL_BASE_SIZE / 4),
            _ => (&mip16, IBL_BASE_SIZE / 8),
        };
        let filtered = prefilter_ggx_cubemap(src_dim, src_ref, next_size, roughness, samples);
        mips.push((next_size, filtered));
    }
    mips
}

fn resample_cubemap(
    src_size: usize,
    src_faces: &[Vec<[f32; 3]>; 6],
    dst_size: usize,
    exposure: f32,
) -> [Vec<[f32; 3]>; 6] {
    // Cap raw skybox sun spikes at 8.0 linear radiance so IBL doesn't double-count the direct
    // directional sun light and produce wet-plastic highlights on dielectrics.
    let cap = 8.0_f32;
    std::array::from_fn(|face_idx| {
        let src = &src_faces[face_idx];
        let mut out = vec![[0.0_f32; 3]; dst_size * dst_size];
        if src_size == 0 || src.len() != src_size * src_size {
            return out;
        }
        let scale = src_size as f32 / dst_size as f32;
        for y in 0..dst_size {
            let y0 = ((y as f32) * scale).floor() as usize;
            let y1 = (((y + 1) as f32) * scale).ceil() as usize;
            let y1 = y1.min(src_size).max(y0 + 1);
            for x in 0..dst_size {
                let x0 = ((x as f32) * scale).floor() as usize;
                let x1 = (((x + 1) as f32) * scale).ceil() as usize;
                let x1 = x1.min(src_size).max(x0 + 1);
                let mut acc = [0.0_f32; 3];
                let mut count = 0.0_f32;
                for sy in y0..y1 {
                    for sx in x0..x1 {
                        let c = src[sy * src_size + sx];
                        for ch in 0..3 {
                            acc[ch] += (c[ch] * exposure).clamp(0.0, cap);
                        }
                        count += 1.0;
                    }
                }
                let inv = 1.0 / count.max(1.0);
                out[y * dst_size + x] = [acc[0] * inv, acc[1] * inv, acc[2] * inv];
            }
        }
        out
    })
}

fn downsample_half(
    prev_size: usize,
    prev_faces: &[Vec<[f32; 3]>; 6],
    next_size: usize,
) -> [Vec<[f32; 3]>; 6] {
    std::array::from_fn(|face_idx| {
        let src = &prev_faces[face_idx];
        let mut out = vec![[0.0_f32; 3]; next_size * next_size];
        for y in 0..next_size {
            let sy = (y * 2).min(prev_size.saturating_sub(1));
            let sy1 = (sy + 1).min(prev_size.saturating_sub(1));
            for x in 0..next_size {
                let sx = (x * 2).min(prev_size.saturating_sub(1));
                let sx1 = (sx + 1).min(prev_size.saturating_sub(1));
                let c00 = src[sy * prev_size + sx];
                let c10 = src[sy * prev_size + sx1];
                let c01 = src[sy1 * prev_size + sx];
                let c11 = src[sy1 * prev_size + sx1];
                out[y * next_size + x] =
                    std::array::from_fn(|ch| 0.25 * (c00[ch] + c10[ch] + c01[ch] + c11[ch]));
            }
        }
        out
    })
}

fn radical_inverse_vdc(mut bits: u32) -> f32 {
    bits = bits.rotate_right(16);
    bits = ((bits & 0x5555_5555) << 1) | ((bits & 0xAAAA_AAAA) >> 1);
    bits = ((bits & 0x3333_3333) << 2) | ((bits & 0xCCCC_CCCC) >> 2);
    bits = ((bits & 0x0F0F_0F0F) << 4) | ((bits & 0xF0F0_F0F0) >> 4);
    bits = ((bits & 0x00FF_00FF) << 8) | ((bits & 0xFF00_FF00) >> 8);
    (bits as f32) * 2.328_306_4e-10
}

fn importance_sample_ggx(xi_x: f32, xi_y: f32, n: [f32; 3], roughness: f32) -> [f32; 3] {
    let a = roughness * roughness;
    let phi = 2.0 * PI * xi_x;
    let cos_theta = ((1.0 - xi_y) / (1.0 + (a * a - 1.0) * xi_y).max(1e-6)).sqrt();
    let sin_theta = (1.0 - cos_theta * cos_theta).max(0.0).sqrt();
    let hx = phi.cos() * sin_theta;
    let hy = phi.sin() * sin_theta;
    let hz = cos_theta;

    let up = if n[2].abs() < 0.999 {
        [0.0_f32, 0.0, 1.0]
    } else {
        [1.0_f32, 0.0, 0.0]
    };
    let tx_raw = [
        up[1] * n[2] - up[2] * n[1],
        up[2] * n[0] - up[0] * n[2],
        up[0] * n[1] - up[1] * n[0],
    ];
    let tlen = (tx_raw[0] * tx_raw[0] + tx_raw[1] * tx_raw[1] + tx_raw[2] * tx_raw[2])
        .sqrt()
        .max(1e-6);
    let t = [tx_raw[0] / tlen, tx_raw[1] / tlen, tx_raw[2] / tlen];
    let b = [
        n[1] * t[2] - n[2] * t[1],
        n[2] * t[0] - n[0] * t[2],
        n[0] * t[1] - n[1] * t[0],
    ];
    let out = [
        t[0] * hx + b[0] * hy + n[0] * hz,
        t[1] * hx + b[1] * hy + n[1] * hz,
        t[2] * hx + b[2] * hy + n[2] * hz,
    ];
    let olen = (out[0] * out[0] + out[1] * out[1] + out[2] * out[2])
        .sqrt()
        .max(1e-6);
    [out[0] / olen, out[1] / olen, out[2] / olen]
}

fn sample_cubemap_bilinear(size: usize, faces: &[Vec<[f32; 3]>; 6], dir: [f32; 3]) -> [f32; 3] {
    let ax = dir[0].abs();
    let ay = dir[1].abs();
    let az = dir[2].abs();
    let (face, u, v) = if ax >= ay && ax >= az {
        if dir[0] >= 0.0 {
            (0usize, -dir[2] / ax, -dir[1] / ax)
        } else {
            (1usize, dir[2] / ax, -dir[1] / ax)
        }
    } else if ay >= ax && ay >= az {
        if dir[1] >= 0.0 {
            (2usize, dir[0] / ay, dir[2] / ay)
        } else {
            (3usize, dir[0] / ay, -dir[2] / ay)
        }
    } else if dir[2] >= 0.0 {
        (4usize, dir[0] / az, -dir[1] / az)
    } else {
        (5usize, -dir[0] / az, -dir[1] / az)
    };
    let s = size as f32;
    let fx = ((u * 0.5 + 0.5) * s - 0.5).clamp(0.0, (size - 1) as f32);
    let fy = ((v * 0.5 + 0.5) * s - 0.5).clamp(0.0, (size - 1) as f32);
    let x0 = fx.floor() as usize;
    let y0 = fy.floor() as usize;
    let x1 = (x0 + 1).min(size - 1);
    let y1 = (y0 + 1).min(size - 1);
    let tx = fx - x0 as f32;
    let ty = fy - y0 as f32;
    let data = &faces[face];
    let c00 = data[y0 * size + x0];
    let c10 = data[y0 * size + x1];
    let c01 = data[y1 * size + x0];
    let c11 = data[y1 * size + x1];
    std::array::from_fn(|ch| {
        let top = c00[ch] * (1.0 - tx) + c10[ch] * tx;
        let bot = c01[ch] * (1.0 - tx) + c11[ch] * tx;
        top * (1.0 - ty) + bot * ty
    })
}

fn prefilter_ggx_cubemap(
    src_size: usize,
    src_faces: &[Vec<[f32; 3]>; 6],
    dst_size: usize,
    roughness: f32,
    sample_count: u32,
) -> [Vec<[f32; 3]>; 6] {
    let inv_size = 1.0 / dst_size as f64;
    let inv_n = 1.0 / sample_count as f32;
    std::array::from_fn(|face_idx| {
        let mut out = vec![[0.0_f32; 3]; dst_size * dst_size];
        for y in 0..dst_size {
            let v = 2.0 * (y as f64 + 0.5) * inv_size - 1.0;
            for x in 0..dst_size {
                let u = 2.0 * (x as f64 + 0.5) * inv_size - 1.0;
                let n64 = cube_face_dir(face_idx, u, v);
                let n = [n64[0] as f32, n64[1] as f32, n64[2] as f32];
                let mut acc = [0.0_f32; 3];
                let mut wsum = 0.0_f32;
                for i in 0..sample_count {
                    let xi_x = (i as f32 + 0.5) * inv_n;
                    let xi_y = radical_inverse_vdc(i);
                    let h = importance_sample_ggx(xi_x, xi_y, n, roughness);
                    let n_dot_h = n[0] * h[0] + n[1] * h[1] + n[2] * h[2];
                    let l = [
                        2.0 * n_dot_h * h[0] - n[0],
                        2.0 * n_dot_h * h[1] - n[1],
                        2.0 * n_dot_h * h[2] - n[2],
                    ];
                    let n_dot_l = n[0] * l[0] + n[1] * l[1] + n[2] * l[2];
                    if n_dot_l > 0.0 {
                        let c = sample_cubemap_bilinear(src_size, src_faces, l);
                        acc[0] += c[0] * n_dot_l;
                        acc[1] += c[1] * n_dot_l;
                        acc[2] += c[2] * n_dot_l;
                        wsum += n_dot_l;
                    }
                }
                if wsum > 1e-5 {
                    let inv_w = 1.0 / wsum;
                    out[y * dst_size + x] = [acc[0] * inv_w, acc[1] * inv_w, acc[2] * inv_w];
                } else {
                    out[y * dst_size + x] = sample_cubemap_bilinear(src_size, src_faces, n);
                }
            }
        }
        out
    })
}

/// Packs [`PbrLightSettings`] and [`ShIrradiance`] into the 224-byte `PbrLight` WGSL uniform.
#[must_use]
pub fn pack_pbr_uniform(
    settings: &PbrLightSettings,
    sh: &ShIrradiance,
) -> [u8; PBR_UNIFORM_BYTES as usize] {
    let key_dir = settings.key_direction();
    let fill_dir = settings.fill_direction();
    let mut bytes = [0_u8; PBR_UNIFORM_BYTES as usize];
    let mut offset = 0;
    let mut push = |vals: &[f32]| {
        for v in vals {
            bytes[offset..offset + 4].copy_from_slice(&v.to_le_bytes());
            offset += 4;
        }
    };
    push(&[key_dir[0], key_dir[1], key_dir[2], settings.key_intensity]);
    push(&[
        settings.key_colour[0],
        settings.key_colour[1],
        settings.key_colour[2],
        settings.ibl_intensity,
    ]);
    push(&[
        fill_dir[0],
        fill_dir[1],
        fill_dir[2],
        settings.fill_intensity,
    ]);
    push(&[
        settings.fill_colour[0],
        settings.fill_colour[1],
        settings.fill_colour[2],
        settings.ao_strength,
    ]);
    push(&[
        settings.roughness_scale,
        settings.metallic_bias,
        settings.normal_scale,
        settings.env_rotation_deg.to_radians(),
    ]);
    push(&[
        settings.sweat_intensity.clamp(0.0, 1.0),
        settings.sweat_beads.clamp(0.0, 1.0),
        settings.sweat_flow.clamp(0.0, 2.0),
        settings.sweat_skin_focus.clamp(0.0, 1.0),
    ]);
    push(&[
        settings.anisotropy.clamp(0.0, 1.0),
        settings.glints.clamp(0.0, 2.0),
        settings.clearcoat.clamp(0.0, 1.0),
        0.0,
    ]);
    for c in &sh.coeffs {
        push(&[c[0], c[1], c[2], 0.0]);
    }
    debug_assert_eq!(offset, PBR_UNIFORM_BYTES as usize);
    bytes
}

/// Generates a lightweight fallback procedural sky cubemap (linear HDR) for initial PBR IBL
/// before a level's `.hdr` panorama finishes loading.
#[must_use]
pub fn fallback_cubemap(size: usize) -> [Vec<[f32; 3]>; 6] {
    let sun = PbrLightSettings::default().key_direction();
    std::array::from_fn(|face| {
        let mut texels = Vec::with_capacity(size * size);
        for y in 0..size {
            let v = 2.0 * (y as f64 + 0.5) / size as f64 - 1.0;
            for x in 0..size {
                let u = 2.0 * (x as f64 + 0.5) / size as f64 - 1.0;
                let d = cube_face_dir(face, u, v);
                let up = d[1] as f32;
                let sky_t = up.max(0.0).sqrt();
                let sky = [
                    0.55 + (0.20 - 0.55) * sky_t,
                    0.68 + (0.40 - 0.68) * sky_t,
                    0.92 + (0.85 - 0.92) * sky_t,
                ];
                let ground = [0.18, 0.15, 0.12];
                let mut col = if up >= 0.0 { sky } else { ground };
                let cos_sun =
                    (d[0] as f32 * sun[0] + d[1] as f32 * sun[1] + d[2] as f32 * sun[2]).max(0.0);
                let glow = cos_sun.powf(32.0) * 2.2;
                let disc = if cos_sun > 0.995 { 10.0 } else { 0.0 };
                col[0] += (glow + disc) * 1.0;
                col[1] += (glow + disc) * 0.94;
                col[2] += (glow + disc) * 0.82;
                texels.push(col);
            }
        }
        texels
    })
}

/// Evaluates the packed L2 SH irradiance for unit normal `n` (native mirror of WGSL
/// `sh_irradiance`).
#[must_use]
pub fn eval_sh_irradiance(sh: &ShIrradiance, n: [f32; 3]) -> [f32; 3] {
    let [x, y, z] = n;
    let c = &sh.coeffs;
    let mut out = [0.0_f32; 3];
    for ch in 0..3 {
        let v = c[0][ch]
            + c[1][ch] * y
            + c[2][ch] * z
            + c[3][ch] * x
            + c[4][ch] * (x * y)
            + c[5][ch] * (y * z)
            + c[6][ch] * (3.0 * z * z - 1.0)
            + c[7][ch] * (x * z)
            + c[8][ch] * (x * x - y * y);
        out[ch] = v.max(0.0);
    }
    out
}

/// Reference GGX NDF for unit testing energy and roughness behavior.
#[must_use]
pub fn d_ggx(n_dot_h: f32, roughness: f32) -> f32 {
    let a = roughness * roughness;
    let a2 = (a * a).max(1e-5);
    let denom = n_dot_h * n_dot_h * (a2 - 1.0) + 1.0;
    a2 / (PI * denom * denom)
}

#[cfg(target_arch = "wasm32")]
pub mod gpu {
    use countersplat_render::env::{Cubemap, f32_to_f16_bits};

    use super::{
        IBL_BASE_SIZE, IBL_MIP_LEVELS, PBR_UNIFORM_BYTES, PbrLightSettings, ShIrradiance,
        build_prefiltered_mips, fallback_cubemap, pack_pbr_uniform, sh_from_cubemap_faces,
    };

    /// Shared GPU resources for Cook-Torrance GGX PBR lighting and HDR cubemap IBL.
    pub struct PbrEnvironment {
        uniform: wgpu::Buffer,
        sampler: wgpu::Sampler,
        cubemap: wgpu::Texture,
        cubemap_view: wgpu::TextureView,
        settings: PbrLightSettings,
        sh: ShIrradiance,
    }

    impl PbrEnvironment {
        /// Creates a PBR environment initialized with the procedural outdoor sky cubemap.
        pub fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Self {
            let uniform = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("battlefield pbr light"),
                size: PBR_UNIFORM_BYTES,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let cubemap = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("battlefield pbr ibl cubemap"),
                size: wgpu::Extent3d {
                    width: IBL_BASE_SIZE as u32,
                    height: IBL_BASE_SIZE as u32,
                    depth_or_array_layers: 6,
                },
                mip_level_count: IBL_MIP_LEVELS,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba16Float,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
            });
            let cubemap_view = cubemap.create_view(&wgpu::TextureViewDescriptor {
                dimension: Some(wgpu::TextureViewDimension::Cube),
                ..Default::default()
            });
            let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some("battlefield pbr ibl sampler"),
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                mipmap_filter: wgpu::MipmapFilterMode::Linear,
                address_mode_u: wgpu::AddressMode::ClampToEdge,
                address_mode_v: wgpu::AddressMode::ClampToEdge,
                address_mode_w: wgpu::AddressMode::ClampToEdge,
                ..Default::default()
            });
            let fallback = fallback_cubemap(IBL_BASE_SIZE);
            let sh = sh_from_cubemap_faces(IBL_BASE_SIZE, &fallback, 1.0);
            let settings = PbrLightSettings::default();
            let env = Self {
                uniform,
                sampler,
                cubemap,
                cubemap_view,
                settings,
                sh,
            };
            env.upload_mips(
                queue,
                &build_prefiltered_mips(IBL_BASE_SIZE, &fallback, 1.0),
            );
            env.write_uniform(queue);
            env
        }

        /// Replaces the IBL cubemap and SH irradiance from an HDR level skybox [`Cubemap`].
        pub fn set_cubemap(
            &mut self,
            queue: &wgpu::Queue,
            cubemap: &Cubemap,
            exposure: f32,
            rotation_deg: f32,
        ) {
            self.sh = sh_from_cubemap_faces(cubemap.size, &cubemap.faces, exposure);
            self.settings.env_rotation_deg = rotation_deg;
            let mips = build_prefiltered_mips(cubemap.size, &cubemap.faces, exposure);
            self.upload_mips(queue, &mips);
            self.write_uniform(queue);
        }

        /// Updates the runtime lighting settings (sun direction, intensity, IBL, PBR overrides).
        pub fn set_settings(&mut self, queue: &wgpu::Queue, settings: PbrLightSettings) {
            self.settings = settings;
            self.write_uniform(queue);
        }

        #[must_use]
        pub fn settings(&self) -> PbrLightSettings {
            self.settings
        }

        #[must_use]
        pub fn uniform_buffer(&self) -> &wgpu::Buffer {
            &self.uniform
        }

        #[must_use]
        pub fn cubemap_view(&self) -> &wgpu::TextureView {
            &self.cubemap_view
        }

        #[must_use]
        pub fn sampler(&self) -> &wgpu::Sampler {
            &self.sampler
        }

        fn write_uniform(&self, queue: &wgpu::Queue) {
            let bytes = pack_pbr_uniform(&self.settings, &self.sh);
            queue.write_buffer(&self.uniform, 0, &bytes);
        }

        fn upload_mips(&self, queue: &wgpu::Queue, mips: &[(usize, [Vec<[f32; 3]>; 6])]) {
            for (mip_level, (size, faces)) in mips.iter().enumerate() {
                let mut bytes = Vec::with_capacity(size * size * 6 * 8);
                for face in faces {
                    for texel in face {
                        for val in [texel[0], texel[1], texel[2], 1.0_f32] {
                            bytes.extend_from_slice(&f32_to_f16_bits(val).to_le_bytes());
                        }
                    }
                }
                queue.write_texture(
                    wgpu::TexelCopyTextureInfo {
                        texture: &self.cubemap,
                        mip_level: mip_level as u32,
                        origin: wgpu::Origin3d::ZERO,
                        aspect: wgpu::TextureAspect::All,
                    },
                    &bytes,
                    wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some((*size as u32) * 8),
                        rows_per_image: Some(*size as u32),
                    },
                    wgpu::Extent3d {
                        width: *size as u32,
                        height: *size as u32,
                        depth_or_array_layers: 6,
                    },
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uniform_sky_cubemap_produces_matching_sh_irradiance() {
        let faces = std::array::from_fn(|_| vec![[0.8, 0.5, 0.25]; 16 * 16]);
        let sh = sh_from_cubemap_faces(16, &faces, 1.0);
        for normal in [[0.0, 1.0, 0.0], [1.0, 0.0, 0.0], [0.0, 0.0, -1.0]] {
            let irr = eval_sh_irradiance(&sh, normal);
            assert!((irr[0] - 0.8).abs() < 0.03, "R mismatch: {irr:?}");
            assert!((irr[1] - 0.5).abs() < 0.03, "G mismatch: {irr:?}");
            assert!((irr[2] - 0.25).abs() < 0.03, "B mismatch: {irr:?}");
        }
    }

    #[test]
    fn prefiltered_mips_have_expected_resolutions() {
        let faces = fallback_cubemap(32);
        let mips = build_prefiltered_mips(32, &faces, 1.0);
        let sizes: Vec<usize> = mips.iter().map(|(s, _)| *s).collect();
        assert_eq!(sizes, vec![128, 64, 32, 16, 8, 4]);
    }

    #[test]
    fn ggx_peak_sharpens_as_roughness_decreases() {
        assert!(d_ggx(1.0, 0.2) > d_ggx(1.0, 0.8));
        assert!(d_ggx(1.0, 0.5) > d_ggx(0.5, 0.5));
    }

    #[test]
    fn pbr_uniform_packs_exact_byte_size() {
        let bytes = pack_pbr_uniform(&PbrLightSettings::default(), &ShIrradiance::default());
        assert_eq!(bytes.len(), PBR_UNIFORM_BYTES as usize);
    }

    #[test]
    fn pbr_uniform_packs_clamped_sweat_controls_at_expected_offset() {
        let settings = PbrLightSettings {
            sweat_intensity: 0.72,
            sweat_beads: 1.4,
            sweat_flow: -0.2,
            sweat_skin_focus: 0.85,
            ..Default::default()
        };
        let bytes = pack_pbr_uniform(&settings, &ShIrradiance::default());
        let read_f32 = |off: usize| f32::from_le_bytes(bytes[off..off + 4].try_into().unwrap());
        assert!((read_f32(80) - 0.72).abs() < 1e-6);
        assert!((read_f32(84) - 1.0).abs() < 1e-6);
        assert!((read_f32(88) - 0.0).abs() < 1e-6);
        assert!((read_f32(92) - 0.85).abs() < 1e-6);
    }
}
