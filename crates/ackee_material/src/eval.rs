//! The CPU reference evaluator (74e): any program at a sample point, the way the WGSL the
//! generator writes for it computes it.
//!
//! Every node is tested against this, and the GPU is held to it within a stated tolerance
//! (`tests/gpu.rs`). It follows the generated code operation for operation -- a lerp is
//! `a + (b - a) * t`, noise hashes integers -- so what is left between the two is the GPU's own
//! rounding: its transcendental functions, fused multiply-adds, and the filtering hardware's
//! fixed-point weights.

use crate::program::{Binary, Op, Program, Ref, SampleUv, Unary};

/// A value: up to four floats, and how many of them there are.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Value {
    pub v: [f32; 4],
    pub width: u8,
}

impl Value {
    pub const fn new(v: [f32; 4], width: u8) -> Self {
        Self { v, width }
    }

    pub const fn scalar(x: f32) -> Self {
        Self::new([x, 0.0, 0.0, 0.0], 1)
    }

    fn lane(&self, i: usize) -> f32 {
        if self.width == 1 {
            self.v[0]
        } else {
            self.v[i]
        }
    }

    fn map(self, f: impl Fn(f32) -> f32) -> Self {
        let mut v = self.v;
        for x in v.iter_mut().take(self.width as usize) {
            *x = f(*x);
        }
        Self::new(v, self.width)
    }

    fn zip(a: Self, b: Self, width: u8, f: impl Fn(f32, f32) -> f32) -> Self {
        let mut v = [0.0; 4];
        for (i, x) in v.iter_mut().enumerate().take(width as usize) {
            *x = f(a.lane(i), b.lane(i));
        }
        Self::new(v, width)
    }

    fn dot(a: Self, b: Self) -> f32 {
        let mut sum = 0.0;
        for i in 0..a.width.max(b.width) as usize {
            sum += a.lane(i) * b.lane(i);
        }
        sum
    }

    pub fn xyz(&self) -> [f32; 3] {
        [self.lane(0), self.lane(1), self.lane(2)]
    }
}

/// A texture as the CPU samples it: linear texels, filtered bilinearly at its first level and
/// repeated, as the material sampler does.
#[derive(Debug, Clone, PartialEq)]
pub struct CpuTexture {
    pub width: u32,
    pub height: u32,
    /// Linear RGBA, row by row from the top.
    pub texels: Vec<[f32; 4]>,
}

/// An sRGB-encoded byte to linear light, as a GPU's sRGB format decodes it.
pub fn srgb_to_linear(byte: u8) -> f32 {
    let c = f32::from(byte) / 255.0;
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

impl CpuTexture {
    /// From 8-bit RGBA, decoding sRGB first where the texture is sRGB (the GPU filters the
    /// decoded values).
    pub fn from_rgba8(width: u32, height: u32, bytes: &[u8], srgb: bool) -> Self {
        let texels = bytes
            .as_chunks::<4>()
            .0
            .iter()
            .map(|p| {
                let mut out = [0.0; 4];
                for (i, o) in out.iter_mut().enumerate() {
                    *o = if srgb && i < 3 {
                        srgb_to_linear(p[i])
                    } else {
                        f32::from(p[i]) / 255.0
                    };
                }
                out
            })
            .collect();
        Self {
            width,
            height,
            texels,
        }
    }

    /// A one-texel texture of one colour.
    pub fn solid(color: [f32; 4]) -> Self {
        Self {
            width: 1,
            height: 1,
            texels: vec![color],
        }
    }

    fn texel(&self, x: i64, y: i64) -> [f32; 4] {
        let x = x.rem_euclid(i64::from(self.width)) as usize;
        let y = y.rem_euclid(i64::from(self.height)) as usize;
        self.texels[y * self.width as usize + x]
    }

    /// Bilinear at the first level, repeating.
    pub fn sample(&self, uv: [f32; 2]) -> [f32; 4] {
        let x = uv[0] * self.width as f32 - 0.5;
        let y = uv[1] * self.height as f32 - 0.5;
        let (x0, y0) = (x.floor(), y.floor());
        let (fx, fy) = (x - x0, y - y0);
        let (x0, y0) = (x0 as i64, y0 as i64);
        let a = self.texel(x0, y0);
        let b = self.texel(x0 + 1, y0);
        let c = self.texel(x0, y0 + 1);
        let d = self.texel(x0 + 1, y0 + 1);
        let mut out = [0.0; 4];
        for i in 0..4 {
            let top = a[i] + (b[i] - a[i]) * fx;
            let bottom = c[i] + (d[i] - c[i]) * fx;
            out[i] = top + (bottom - top) * fy;
        }
        out
    }
}

/// What the point being shaded is (`GraphContext`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SampleContext {
    pub uv: [f32; 2],
    pub uv1: [f32; 2],
    pub world_position: [f32; 3],
    pub geometry_normal: [f32; 3],
    pub to_eye: [f32; 3],
    pub view_tangent: [f32; 3],
    pub camera_position: [f32; 3],
    pub screen_uv: [f32; 2],
    pub view_depth: f32,
    pub time: f32,
    pub vertex_color: [f32; 4],
    pub paint: [f32; 4],
}

impl Default for SampleContext {
    fn default() -> Self {
        Self {
            uv: [0.5; 2],
            uv1: [0.5; 2],
            world_position: [0.0; 3],
            geometry_normal: [0.0, 0.0, 1.0],
            to_eye: [0.0, 0.0, 1.0],
            view_tangent: [0.0, 0.0, 1.0],
            camera_position: [0.0, 0.0, 3.0],
            screen_uv: [0.5; 2],
            view_depth: 3.0,
            time: 0.0,
            vertex_color: [1.0; 4],
            paint: [0.0; 4],
        }
    }
}

/// What a program reads besides the point: its textures by slot, parameter and global values,
/// and what the scene-reading nodes see.
#[derive(Debug, Clone, Default)]
pub struct Bindings {
    /// By slot ([`crate::program::TEXTURE_SLOTS`]); a slot with none reads white.
    pub textures: [Option<CpuTexture>; 10],
    /// By parameter index; a parameter not given takes its default.
    pub parameters: Vec<[f32; 4]>,
    /// By global index; one where not given (a global nobody set reads one).
    pub globals: Vec<[f32; 4]>,
    pub scene_color: [f32; 3],
    /// How far behind the point the scene's depth is, in metres.
    pub depth_behind: f32,
    pub wetness: f32,
    /// What the dynamic GI's probes carry to the point.
    pub irradiance: [f32; 3],
}

/// Every instruction's value at a point.
pub fn evaluate(program: &Program, context: &SampleContext, bindings: &Bindings) -> Vec<Value> {
    let mut values: Vec<Value> = Vec::with_capacity(program.instructions.len());
    for (index, instruction) in program.instructions.iter().enumerate() {
        let get = |r: Ref| values[r as usize];
        let width = instruction.width;
        let texture = |t: u16| -> &CpuTexture {
            static WHITE: std::sync::OnceLock<CpuTexture> = std::sync::OnceLock::new();
            let slot = program.textures[t as usize].slot as usize;
            bindings
                .textures
                .get(slot)
                .and_then(Option::as_ref)
                .unwrap_or_else(|| WHITE.get_or_init(|| CpuTexture::solid([1.0; 4])))
        };
        let value = match &instruction.op {
            Op::Const(v) => Value::new(*v, width),
            Op::Input(input) => {
                use crate::program::Input::*;
                let c = context;
                let v3 = |x: [f32; 3]| Value::new([x[0], x[1], x[2], 0.0], 3);
                let v2 = |x: [f32; 2]| Value::new([x[0], x[1], 0.0, 0.0], 2);
                match input {
                    TexCoord0 => v2(c.uv),
                    TexCoord1 => v2(c.uv1),
                    WorldPosition => v3(c.world_position),
                    VertexNormal => v3(c.geometry_normal),
                    ViewDirection => v3(c.to_eye),
                    CameraPosition => v3(c.camera_position),
                    VertexColor => Value::new(c.vertex_color, 4),
                    PaintWeights => Value::new(c.paint, 4),
                    Time => Value::scalar(c.time),
                    ScreenPosition => v2(c.screen_uv),
                    PixelDepth => Value::scalar(c.view_depth),
                    ViewTangent => v3(c.view_tangent),
                }
            }
            Op::Param(i) => {
                let i = *i as usize;
                let v = bindings
                    .parameters
                    .get(i)
                    .copied()
                    .unwrap_or(program.parameters[i].default);
                Value::new(v, width)
            }
            Op::Global(i) => Value::new(
                bindings
                    .globals
                    .get(*i as usize)
                    .copied()
                    .unwrap_or([1.0; 4]),
                4,
            ),
            Op::Swizzle(x, lanes) => {
                let x = get(*x);
                let mut v = [0.0; 4];
                for (o, &l) in v.iter_mut().zip(lanes).take(width as usize) {
                    *o = match l {
                        4 => 0.0,
                        5 => 1.0,
                        l => x.lane(l as usize),
                    };
                }
                Value::new(v, width)
            }
            Op::Compose(parts) => {
                let mut v = [0.0; 4];
                let mut at = 0;
                for p in parts {
                    let p = get(*p);
                    for &part in &p.v[..p.width as usize] {
                        if at < 4 {
                            v[at] = part;
                            at += 1;
                        }
                    }
                }
                Value::new(v, width)
            }
            Op::Unary(op, x) => {
                let x = get(*x);
                match op {
                    Unary::Saturate => x.map(|a| a.clamp(0.0, 1.0)),
                    Unary::OneMinus => x.map(|a| 1.0 - a),
                    Unary::Abs => x.map(f32::abs),
                    Unary::Floor => x.map(f32::floor),
                    Unary::Frac => x.map(|a| a - a.floor()),
                    Unary::Sqrt => x.map(f32::sqrt),
                    Unary::Sin => x.map(f32::sin),
                    Unary::Cos => x.map(f32::cos),
                    Unary::Normalize if x.width == 1 => x.map(|a| {
                        if a > 0.0 {
                            1.0
                        } else if a < 0.0 {
                            -1.0
                        } else {
                            0.0
                        }
                    }),
                    Unary::Normalize => {
                        let l = Value::dot(x, x).sqrt();
                        x.map(|a| a / l)
                    }
                    Unary::Length => Value::scalar(Value::dot(x, x).sqrt()),
                }
            }
            Op::Binary(op, a, b) => {
                let (a, b) = (get(*a), get(*b));
                let w = a.width.max(b.width);
                match op {
                    Binary::Add => Value::zip(a, b, w, |x, y| x + y),
                    Binary::Sub => Value::zip(a, b, w, |x, y| x - y),
                    Binary::Mul => Value::zip(a, b, w, |x, y| x * y),
                    Binary::Div => Value::zip(a, b, w, |x, y| x / y),
                    Binary::Min => Value::zip(a, b, w, f32::min),
                    Binary::Max => Value::zip(a, b, w, f32::max),
                    Binary::Pow => Value::zip(a, b, w, f32::powf),
                    Binary::Step => {
                        Value::zip(a, b, w, |edge, x| if x >= edge { 1.0 } else { 0.0 })
                    }
                    Binary::Dot => Value::scalar(Value::dot(a, b)),
                    Binary::Distance => {
                        let d = Value::zip(a, b, w, |x, y| x - y);
                        Value::scalar(Value::dot(d, d).sqrt())
                    }
                    Binary::Cross => {
                        let (a, b) = (a.xyz(), b.xyz());
                        Value::new(
                            [
                                a[1] * b[2] - a[2] * b[1],
                                a[2] * b[0] - a[0] * b[2],
                                a[0] * b[1] - a[1] * b[0],
                                0.0,
                            ],
                            3,
                        )
                    }
                }
            }
            Op::Lerp(a, b, t) => {
                let (a, b, t) = (get(*a), get(*b), get(*t));
                let mut v = [0.0; 4];
                for (i, o) in v.iter_mut().enumerate().take(width as usize) {
                    *o = a.lane(i) + (b.lane(i) - a.lane(i)) * t.lane(i);
                }
                Value::new(v, width)
            }
            Op::Clamp(x, lo, hi) => {
                let (x, lo, hi) = (get(*x), get(*lo), get(*hi));
                let mut v = [0.0; 4];
                for (i, o) in v.iter_mut().enumerate().take(width as usize) {
                    *o = x.lane(i).max(lo.lane(i)).min(hi.lane(i));
                }
                Value::new(v, width)
            }
            Op::SmoothStep(lo, hi, x) => {
                let (lo, hi, x) = (get(*lo), get(*hi), get(*x));
                let mut v = [0.0; 4];
                for (i, o) in v.iter_mut().enumerate().take(width as usize) {
                    let t = ((x.lane(i) - lo.lane(i)) / (hi.lane(i) - lo.lane(i))).clamp(0.0, 1.0);
                    *o = t * t * (3.0 - 2.0 * t);
                }
                Value::new(v, width)
            }
            Op::Select {
                a,
                b,
                greater,
                otherwise,
            } => {
                if get(*a).v[0] > get(*b).v[0] {
                    get(*greater)
                } else {
                    get(*otherwise)
                }
            }
            Op::Sample { texture: t, uv } => {
                let uv = match uv {
                    SampleUv::Mesh(0) => context.uv,
                    SampleUv::Mesh(_) => context.uv1,
                    SampleUv::Mapped(r) | SampleUv::Own(r) => {
                        let r = get(*r);
                        [r.lane(0), r.lane(1)]
                    }
                };
                Value::new(texture(*t).sample(uv), 4)
            }
            Op::Triplanar {
                texture: t,
                position,
                normal,
                scale,
                sharpness,
            } => {
                let (p, n) = (get(*position).xyz(), get(*normal).xyz());
                let (scale, sharpness) = (get(*scale).v[0], get(*sharpness).v[0]);
                let raised = n.map(|x| x.abs().powf(sharpness));
                let total = (raised[0] + raised[1] + raised[2]).max(1e-5);
                let w = raised.map(|x| x / total);
                let q = p.map(|x| x * scale);
                let tex = texture(*t);
                let (a, b, c) = (
                    tex.sample([q[2], q[1]]),
                    tex.sample([q[0], q[2]]),
                    tex.sample([q[0], q[1]]),
                );
                let mut v = [0.0; 4];
                for i in 0..4 {
                    v[i] = a[i] * w[0] + b[i] * w[1] + c[i] * w[2];
                }
                Value::new(v, 4)
            }
            Op::WorldAligned {
                texture: t,
                position,
                scale,
            } => {
                let p = get(*position).xyz();
                let s = get(*scale).v[0];
                Value::new(texture(*t).sample([p[0] * s, p[2] * s]), 4)
            }
            Op::Parallax {
                texture: t,
                uv,
                scale,
            } => {
                let uv = get(*uv);
                let out = parallax(
                    texture(*t),
                    [uv.v[0], uv.v[1]],
                    context.view_tangent,
                    get(*scale).v[0],
                );
                Value::new([out[0], out[1], 0.0, 0.0], 2)
            }
            Op::DetailNormal {
                texture: t,
                normal,
                uv,
                scale,
                strength,
            } => {
                let base = get(*normal).xyz();
                let uv = get(*uv);
                let (scale, strength) = (get(*scale).v[0], get(*strength).v[0]);
                let out = if strength <= 0.0 {
                    base
                } else {
                    let s = texture(*t).sample([uv.v[0] * scale, uv.v[1] * scale]);
                    let sampled = [s[0] * 2.0 - 1.0, s[1] * 2.0 - 1.0, s[2] * 2.0 - 1.0];
                    let z = [0.0, 0.0, 1.0];
                    let detail = normalize3([
                        z[0] + (sampled[0] - z[0]) * strength,
                        z[1] + (sampled[1] - z[1]) * strength,
                        z[2] + (sampled[2] - z[2]) * strength,
                    ]);
                    normalize3([
                        base[0] + detail[0],
                        base[1] + detail[1],
                        base[2] * detail[2],
                    ])
                };
                Value::new([out[0], out[1], out[2], 0.0], 3)
            }
            Op::Noise {
                position,
                scale,
                octaves,
            } => {
                let p = get(*position).xyz();
                let s = get(*scale).v[0];
                Value::scalar(noise([p[0] * s, p[1] * s, p[2] * s], *octaves))
            }
            Op::SceneColor { .. } => {
                let c = bindings.scene_color;
                Value::new([c[0], c[1], c[2], 0.0], 3)
            }
            Op::DepthFade { distance } => {
                let d = get(*distance).v[0];
                Value::scalar((bindings.depth_behind / d).clamp(0.0, 1.0))
            }
            Op::Wetness => Value::scalar(bindings.wetness),
            Op::Irradiance => {
                let c = bindings.irradiance;
                Value::new([c[0], c[1], c[2], 0.0], 3)
            }
            Op::Custom { index, args } => {
                let args: Vec<Value> = args.iter().map(|a| get(*a)).collect();
                crate::custom::evaluate(&program.custom[*index as usize], &args)
                    .unwrap_or(Value::new([f32::NAN; 4], width))
            }
        };
        debug_assert_eq!(value.width, width, "instruction {index}");
        values.push(value);
    }
    values
}

/// An output's value at a point, at its pin's width.
pub fn output(
    program: &Program,
    name: &str,
    context: &SampleContext,
    bindings: &Bindings,
) -> Option<Value> {
    let r = program.output(name)?;
    Some(evaluate(program, context, bindings)[r as usize])
}

fn normalize3(v: [f32; 3]) -> [f32; 3] {
    let l = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    [v[0] / l, v[1] / l, v[2] / l]
}

/// `gm_hash`, bit for bit.
pub fn hash(p: [i32; 3]) -> f32 {
    let mut h = (p[0] as u32).wrapping_mul(73_856_093)
        ^ (p[1] as u32).wrapping_mul(19_349_663)
        ^ (p[2] as u32).wrapping_mul(83_492_791);
    h = (h ^ (h >> 13)).wrapping_mul(1_274_126_177);
    h ^= h >> 16;
    (h & 0x00ff_ffff) as f32 / 16_777_215.0
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

/// `gm_value_noise`.
pub fn value_noise(p: [f32; 3]) -> f32 {
    let cell = p.map(f32::floor);
    let f = [p[0] - cell[0], p[1] - cell[1], p[2] - cell[2]];
    let u = f.map(|x| x * x * (3.0 - 2.0 * x));
    let c = cell.map(|x| x as i32);
    let h = |dx: i32, dy: i32, dz: i32| hash([c[0] + dx, c[1] + dy, c[2] + dz]);
    let x00 = lerp(h(0, 0, 0), h(1, 0, 0), u[0]);
    let x10 = lerp(h(0, 1, 0), h(1, 1, 0), u[0]);
    let x01 = lerp(h(0, 0, 1), h(1, 0, 1), u[0]);
    let x11 = lerp(h(0, 1, 1), h(1, 1, 1), u[0]);
    lerp(lerp(x00, x10, u[1]), lerp(x01, x11, u[1]), u[2])
}

/// `gm_noise`.
pub fn noise(p: [f32; 3], octaves: u8) -> f32 {
    let (mut sum, mut weight, mut total, mut frequency) = (0.0f32, 0.5f32, 0.0f32, 1.0f32);
    for _ in 0..octaves {
        sum += value_noise(p.map(|x| x * frequency)) * weight;
        total += weight;
        weight *= 0.5;
        frequency *= 2.0;
    }
    sum / total
}

/// `gm_parallax`, step for step.
pub fn parallax(
    texture: &CpuTexture,
    uv: [f32; 2],
    view_tangent: [f32; 3],
    scale: f32,
) -> [f32; 2] {
    if scale <= 0.0 {
        return uv;
    }
    let steepness = view_tangent[2].abs().clamp(0.05, 1.0);
    let steps = 32.0 + (8.0 - 32.0) * steepness;
    let step_depth = 1.0 / steps;
    let z = view_tangent[2].abs().max(0.05);
    let across = [view_tangent[0] / z * scale, view_tangent[1] / z * scale];
    let step_uv = [across[0] * step_depth, across[1] * step_depth];
    let mut depth = 0.0;
    let mut current = uv;
    let mut height = 1.0 - texture.sample(current)[0];
    for i in 0..32 {
        if depth >= height || i as f32 >= steps {
            break;
        }
        current = [current[0] - step_uv[0], current[1] - step_uv[1]];
        height = 1.0 - texture.sample(current)[0];
        depth += step_depth;
    }
    let previous = [current[0] + step_uv[0], current[1] + step_uv[1]];
    let after = height - depth;
    let before = (1.0 - texture.sample(previous)[0]) - (depth - step_depth);
    let blend = (after / (after - before).max(1e-5)).clamp(0.0, 1.0);
    [
        lerp(current[0], previous[0], blend),
        lerp(current[1], previous[1], blend),
    ]
}
