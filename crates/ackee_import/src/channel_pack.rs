//! Channel packing (Phase 24's ORM and opacity-in-alpha), on the CPU and on the GPU (Phase
//! 57b).
//!
//! [`pack_texels`] is the reference: each output texel's four channels taken from other
//! images' channels -- a smaller image sampled at the nearest texel -- or filled with a
//! constant, quantized to eight bits a channel, or sixteen where any source has more. The GPU
//! path ([`pack_texels_gpu`]) does the same in integers and gives the same values, so
//! [`pack_texels_on`] marks it [`Equivalence::Identical`] and `auto` takes it:
//!
//! - an 8-bit channel `t` is stored as `t` in an 8-bit pack and `t · 257` in a 16-bit one,
//!   and a 16-bit channel as itself, which is what the reference's `t / 255 · 65535` rounded
//!   is (`the_integer_rules_are_the_reference_rules` checks every value);
//! - a fill is the reference's own rounding, worked out on the CPU and passed in;
//! - the nearest texel is `x · source width / width` in integers, as the reference has it.
//!
//! A floating-point source (EXR) has no GPU path: its colour channels are sRGB-encoded with
//! `powf` in double precision, which no GPU reproduces, so such a pack stays on the CPU and
//! says why. The output goes to the GPU in bands of rows, each with only the source rows its
//! nearest texels read, so a 16K map never needs the whole of one on the device.

use ackee_asset::{SourceImage, SourceTexels};
use ackee_gpu_jobs::{Binding, Equivalence, GpuJobs, KERNEL_PRELUDE, Ran, Task, ToolDevice};

/// One output channel's source: an image, which of its channels, and whether that channel is
/// colour (sRGB-encoded on the way in when the image is floating-point).
pub type ChannelSource<'a> = Option<(&'a SourceImage, usize, bool)>;

/// Packed texels, row by row, four channels a texel: eight bits each (`wide` false, every
/// value at most 255) or sixteen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackedTexels {
    pub width: u32,
    pub height: u32,
    pub wide: bool,
    pub values: Vec<u16>,
}

impl PackedTexels {
    /// As a PNG: RGBA, 8 or 16 bits a channel.
    pub fn to_png(&self) -> Vec<u8> {
        let mut png = std::io::Cursor::new(Vec::new());
        let image = match self.wide {
            true => image::DynamicImage::ImageRgba16(
                image::ImageBuffer::from_raw(self.width, self.height, self.values.clone())
                    .expect("sized when packed"),
            ),
            false => image::DynamicImage::ImageRgba8(
                image::ImageBuffer::from_raw(
                    self.width,
                    self.height,
                    self.values.iter().map(|&v| v as u8).collect(),
                )
                .expect("sized when packed"),
            ),
        };
        image
            .write_to(&mut png, image::ImageFormat::Png)
            .expect("writing a PNG into memory cannot fail");
        png.into_inner()
    }
}

/// One channel of a texel as its file stores it, 0 to 1: colour sRGB-encoded (a
/// floating-point file's linear light encoded on the way), anything else as it is.
fn stored(image: &SourceImage, x: u32, y: u32, channel: usize, colour: bool) -> f64 {
    let at = (y * image.width + x) as usize * 4 + channel;
    match &image.texels {
        SourceTexels::Rgba8(t) => f64::from(t[at]) / 255.0,
        SourceTexels::Rgba16(t) => f64::from(t[at]) / 65535.0,
        SourceTexels::Rgba32F(t) => {
            let value = f64::from(t[at]);
            match colour && channel < 3 {
                true => {
                    let v = value.clamp(0.0, 1.0);
                    if v <= 0.0031308 {
                        v * 12.92
                    } else {
                        1.055 * v.powf(1.0 / 2.4) - 0.055
                    }
                }
                false => value.clamp(0.0, 1.0),
            }
        }
    }
}

/// The pack's size (the largest source's; one texel with none) and whether it is 16-bit (any
/// source has more than eight bits).
fn shape(channels: &[ChannelSource<'_>; 4]) -> (u32, u32, bool) {
    let sources = channels.iter().flatten();
    let width = sources.clone().map(|(i, _, _)| i.width).max().unwrap_or(1);
    let height = sources.clone().map(|(i, _, _)| i.height).max().unwrap_or(1);
    let wide = sources.clone().any(|(i, _, _)| i.is_high_precision());
    (width, height, wide)
}

/// A value from 0 to 1 at the pack's depth, as the reference rounds it.
fn quantize(value: f64, wide: bool) -> u16 {
    match wide {
        true => (value * 65535.0).round() as u16,
        false => u16::from((value * 255.0).round() as u8),
    }
}

/// Texels whose channels come from other images -- `(image, its channel, whether that is
/// colour)` -- or are `fill` where there is none: the size of the largest source, a smaller
/// one sampled at the nearest texel, 16 bits a channel when any source has more than eight.
/// The CPU's, and the reference.
pub fn pack_texels(channels: &[ChannelSource<'_>; 4], fill: [f64; 4]) -> PackedTexels {
    let (width, height, wide) = shape(channels);
    let mut values = Vec::with_capacity(width as usize * height as usize * 4);
    for y in 0..height {
        for x in 0..width {
            for (channel, source) in channels.iter().enumerate() {
                let value = match source {
                    Some((image, from, colour)) => {
                        let sx = (u64::from(x) * u64::from(image.width) / u64::from(width)) as u32;
                        let sy =
                            (u64::from(y) * u64::from(image.height) / u64::from(height)) as u32;
                        stored(image, sx, sy, *from, *colour)
                    }
                    None => fill[channel],
                };
                values.push(quantize(value, wide));
            }
        }
    }
    PackedTexels {
        width,
        height,
        wide,
        values,
    }
}

const PACK_WGSL: &str = r#"
// Per output channel: x its source's width (0 for a fill), y its height, z the first source
// row this band holds, w its plane's first word; then the fill and the bits (8 or 16).
struct Channel { width: u32, height: u32, row0: u32, base: u32, fill: u32, bits: u32, p0: u32, p1: u32 }
struct Params { width: u32, height: u32, row0: u32, wide: u32, channels: array<Channel, 4> }

@group(0) @binding(1) var<uniform> params: Params;
// Every channel's plane, one after another: 8-bit values four to a word, 16-bit two.
@group(0) @binding(2) var<storage, read> planes: array<u32>;
@group(0) @binding(3) var<storage, read_write> out: array<u32>;

fn value(c: u32, x: u32, y: u32) -> u32 {
    let ch = params.channels[c];
    if (ch.width == 0u) { return ch.fill; }
    let sx = x * ch.width / params.width;
    let sy = y * ch.height / params.height;
    let at = (sy - ch.row0) * ch.width + sx;
    var v = 0u;
    if (ch.bits == 8u) {
        v = (planes[ch.base + at / 4u] >> (8u * (at % 4u))) & 0xffu;
        if (params.wide == 1u) { v = v * 257u; }
    } else {
        v = (planes[ch.base + at / 2u] >> (16u * (at % 2u))) & 0xffffu;
    }
    return v;
}

@compute @workgroup_size(64)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    let i = slice.offset + id.x;
    if (i >= slice.count) { return; }
    let x = i % params.width;
    let y = params.row0 + i / params.width;
    let r = value(0u, x, y);
    let g = value(1u, x, y);
    let b = value(2u, x, y);
    let a = value(3u, x, y);
    if (params.wide == 1u) {
        out[2u * i] = r | (g << 16u);
        out[2u * i + 1u] = b | (a << 16u);
    } else {
        out[i] = r | (g << 8u) | (b << 16u) | (a << 24u);
    }
}
"#;

/// The most output bytes one band of the GPU's pack writes.
const BAND_BYTES: u64 = 128 << 20;

/// [`pack_texels`] on a GPU the caller holds, to the same values. A floating-point source, or
/// one too large for the kernel's 32-bit texel arithmetic, is an error (the pack then runs on
/// the CPU).
pub fn pack_texels_gpu(
    jobs: &mut GpuJobs,
    channels: &[ChannelSource<'_>; 4],
    fill: [f64; 4],
) -> Result<PackedTexels, String> {
    pack_texels_gpu_in_bands(jobs, channels, fill, BAND_BYTES)
}

/// [`pack_texels_gpu`] with bands of at most `band_bytes` of output: for the tests, which show
/// that a pack streamed in many bands is the same.
#[doc(hidden)]
pub fn pack_texels_gpu_in_bands(
    jobs: &mut GpuJobs,
    channels: &[ChannelSource<'_>; 4],
    fill: [f64; 4],
    band_bytes: u64,
) -> Result<PackedTexels, String> {
    jobs.begin()?;
    let (width, height, wide) = shape(channels);
    for (image, _, _) in channels.iter().flatten() {
        if matches!(image.texels, SourceTexels::Rgba32F(_)) {
            return Err(
                "a floating-point map is packed on the CPU: its sRGB encoding is the CPU's powf"
                    .to_owned(),
            );
        }
        if u64::from(width) * u64::from(image.width) > u64::from(u32::MAX)
            || u64::from(height) * u64::from(image.height) > u64::from(u32::MAX)
        {
            return Err(format!(
                "a {} × {} map is past the packing kernel's texel arithmetic",
                image.width, image.height
            ));
        }
    }
    let texel_bytes: u64 = if wide { 8 } else { 4 };
    let band_rows =
        (band_bytes / (u64::from(width) * texel_bytes)).clamp(1, u64::from(height)) as u32;
    let mut values = Vec::with_capacity(width as usize * height as usize * 4);
    let mut row0 = 0u32;
    while row0 < height {
        let rows = band_rows.min(height - row0);
        let mut params = vec![width, height, row0, u32::from(wide)];
        let mut planes: Vec<u32> = Vec::new();
        for (c, source) in channels.iter().enumerate() {
            match source {
                None => params.extend([0, 0, 0, 0, u32::from(quantize(fill[c], wide)), 8, 0, 0]),
                Some((image, from, _)) => {
                    // The source rows this band's nearest texels read.
                    let first =
                        (u64::from(row0) * u64::from(image.height) / u64::from(height)) as u32;
                    let last = (u64::from(row0 + rows - 1) * u64::from(image.height)
                        / u64::from(height)) as u32;
                    let base = planes.len() as u32;
                    let w = image.width as usize;
                    let (lo, hi) = (first as usize * w, (last as usize + 1) * w);
                    let bits = match &image.texels {
                        SourceTexels::Rgba8(t) => {
                            let plane: Vec<u8> = (lo..hi).map(|k| t[k * 4 + from]).collect();
                            planes.extend(plane.chunks(4).map(|q| {
                                q.iter()
                                    .enumerate()
                                    .fold(0u32, |w, (k, &b)| w | (u32::from(b) << (8 * k)))
                            }));
                            8
                        }
                        SourceTexels::Rgba16(t) => {
                            let plane: Vec<u16> = (lo..hi).map(|k| t[k * 4 + from]).collect();
                            planes.extend(plane.chunks(2).map(|q| {
                                q.iter()
                                    .enumerate()
                                    .fold(0u32, |w, (k, &b)| w | (u32::from(b) << (16 * k)))
                            }));
                            16
                        }
                        SourceTexels::Rgba32F(_) => unreachable!("refused above"),
                    };
                    params.extend([image.width, image.height, first, base, 0, bits, 0, 0]);
                }
            }
        }
        if planes.is_empty() {
            planes.push(0);
        }
        let count = width * rows;
        let out = jobs.run_kernel(
            "channel packing",
            &format!("{KERNEL_PRELUDE}{PACK_WGSL}"),
            count,
            &[
                Binding::Uniform(bytemuck::cast_slice(&params)),
                Binding::Read(bytemuck::cast_slice(&planes)),
                Binding::Output(u64::from(count) * texel_bytes),
            ],
        )?;
        let words: &[u32] = bytemuck::cast_slice(&out[0]);
        let words = &words[..(u64::from(count) * texel_bytes / 4) as usize];
        match wide {
            true => values.extend(
                words
                    .iter()
                    .flat_map(|&w| [(w & 0xffff) as u16, (w >> 16) as u16]),
            ),
            false => values.extend(
                words
                    .iter()
                    .flat_map(|&w| [0, 8, 16, 24].map(|s| ((w >> s) & 0xff) as u16)),
            ),
        }
        row0 += rows;
    }
    Ok(PackedTexels {
        width,
        height,
        wide,
        values,
    })
}

/// [`pack_texels`] on the device asked for (Phase 57b). The GPU's pack gives the CPU's values
/// ([`Equivalence::Identical`]), so `auto` takes it where there is a GPU; a floating-point
/// source keeps the CPU, with the reason.
pub fn pack_texels_on(
    channels: &[ChannelSource<'_>; 4],
    fill: [f64; 4],
    device: ToolDevice,
    verify: bool,
) -> Result<(PackedTexels, Ran), String> {
    if channels
        .iter()
        .flatten()
        .any(|(image, _, _)| matches!(image.texels, SourceTexels::Rgba32F(_)))
    {
        let reason = "a floating-point map is packed on the CPU: its sRGB encoding is the CPU's \
                      powf, which has no GPU path to verify"
            .to_owned();
        return Ok((
            pack_texels(channels, fill),
            Ran::Cpu {
                reason: Some(reason),
            },
        ));
    }
    let compare = |a: &PackedTexels, b: &PackedTexels| {
        if (a.width, a.height, a.wide) != (b.width, b.height, b.wide) {
            return Err("packs of different shapes".to_owned());
        }
        ackee_gpu_jobs::identical(
            bytemuck::cast_slice(&a.values),
            bytemuck::cast_slice(&b.values),
        )
    };
    let task = Task {
        name: "channel packing",
        equivalence: Equivalence::Identical,
        compare: &compare,
    };
    ackee_gpu_jobs::run(
        device,
        verify,
        &task,
        |jobs| pack_texels_gpu(jobs, channels, fill),
        || pack_texels(channels, fill),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The kernel's integer rules are the reference's rounding for every value they take.
    #[test]
    fn the_integer_rules_are_the_reference_rules() {
        for t in 0..=255u32 {
            let v = f64::from(t) / 255.0;
            assert_eq!(quantize(v, false), t as u16);
            assert_eq!(quantize(v, true), (t * 257) as u16);
        }
        for t in 0..=65535u32 {
            assert_eq!(quantize(f64::from(t) / 65535.0, true), t as u16);
        }
    }
}
