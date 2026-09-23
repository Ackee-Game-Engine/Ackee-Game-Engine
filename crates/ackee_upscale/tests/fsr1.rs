//! FSR 1 (EASU and RCAS) on a real device, held to the Downlevel tier's limits.
//!
//! - The pipelines build and record on a device created with WebGL2's limits and no features,
//!   and on wgpu's GL backend when this machine has one.
//! - The GPU result matches a CPU transcription of the SDK's 32-bit path.
//! - A thin-stroke image upscaled from two thirds of the size keeps more of its edge contrast
//!   than a bilinear stretch does.
//! - At 1:1 without sharpening EASU leaves an image alone within what the algorithm guarantees.
//! - Two runs are byte-identical, a pooled source reads nothing outside its rectangle, and sRGB
//!   sources and targets store the same bytes as plain ones.
//!
//! Each test skips (passes with a message) when no adapter is available, unless
//! `ACKEE_REQUIRE_GPU` is set.

use ackee_upscale::fsr1::{Fsr1, Fsr1Frame, easu_con0, rcas_constant};

// ---------------------------------------------------------------------------------------------
// Devices.

struct Gpu {
    device: wgpu::Device,
    queue: wgpu::Queue,
    info: wgpu::AdapterInfo,
}

fn request(
    backends: wgpu::Backends,
    limits: wgpu::Limits,
    wanted: wgpu::Features,
) -> Result<Gpu, String> {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends,
        ..wgpu::InstanceDescriptor::new_without_display_handle()
    });
    pollster::block_on(async {
        let adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::HighPerformance,
                force_fallback_adapter: false,
                compatible_surface: None,
                apply_limit_buckets: false,
            })
            .await
            .map_err(|error| format!("no adapter: {error}"))?;
        let (device, queue) = adapter
            .request_device(&wgpu::DeviceDescriptor {
                label: Some("fsr1 test"),
                required_features: adapter.features() & wanted,
                required_limits: limits,
                ..Default::default()
            })
            .await
            .map_err(|error| format!("no device: {error}"))?;
        Ok(Gpu {
            device,
            queue,
            info: adapter.get_info(),
        })
    })
}

/// A device on the default adapter with WebGL2's limits and no features, or `None` (with a
/// message) when there is no adapter and `ACKEE_REQUIRE_GPU` is not set.
fn downlevel_gpu() -> Option<Gpu> {
    match request(
        wgpu::Backends::all(),
        wgpu::Limits::downlevel_webgl2_defaults(),
        wgpu::Features::empty(),
    ) {
        Ok(gpu) => Some(gpu),
        Err(why) if std::env::var_os("ACKEE_REQUIRE_GPU").is_none() => {
            eprintln!("skipping: {why}");
            None
        }
        Err(why) => panic!("ACKEE_REQUIRE_GPU is set: {why}"),
    }
}

// ---------------------------------------------------------------------------------------------
// Images.

type Rgb = [f32; 3];

/// An RGB image of encoded values in 0 to 1.
#[derive(Clone)]
struct Image {
    width: u32,
    height: u32,
    rgb: Vec<Rgb>,
}

impl Image {
    fn from_fn(width: u32, height: u32, mut pixel: impl FnMut(u32, u32) -> Rgb) -> Self {
        let mut rgb = Vec::with_capacity((width * height) as usize);
        for y in 0..height {
            for x in 0..width {
                rgb.push(pixel(x, y));
            }
        }
        Self { width, height, rgb }
    }

    /// The texel at (x, y), clamped to the image.
    fn at(&self, x: i32, y: i32) -> Rgb {
        let x = x.clamp(0, self.width as i32 - 1) as usize;
        let y = y.clamp(0, self.height as i32 - 1) as usize;
        self.rgb[y * self.width as usize + x]
    }

    /// Rounded to 8 bits, as a unorm render target stores it.
    fn quantised(&self) -> Self {
        let q = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() / 255.0;
        Self {
            width: self.width,
            height: self.height,
            rgb: self.rgb.iter().map(|c| c.map(q)).collect(),
        }
    }

    fn to_rgba8(&self) -> Vec<u8> {
        self.rgb
            .iter()
            .flat_map(|c| {
                let [r, g, b] = c.map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8);
                [r, g, b, 255]
            })
            .collect()
    }

    fn from_rgba8(width: u32, height: u32, bytes: &[u8]) -> Self {
        let rgb = bytes
            .as_chunks::<4>()
            .0
            .iter()
            .map(|p| [p[0], p[1], p[2]].map(|v| f32::from(v) / 255.0))
            .collect();
        Self { width, height, rgb }
    }
}

fn luma(c: Rgb) -> f32 {
    0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2]
}

/// Whether the point (x, y), in pixels of a 384x216 image, lies on one of the thin strokes of
/// the test pattern: diagonal lines at five angles, a ring, and blocky "glyphs" of 1.5-pixel
/// bars, all of which a two-thirds render resolves only in part.
fn on_stroke(x: f32, y: f32) -> bool {
    let half_width = 0.75;
    // Diagonal lines through (40 + 30 i, 108) at 15 to 75 degrees, kept to a band.
    if (20.0..196.0).contains(&y) {
        for (i, degrees) in [15.0f32, 30.0, 45.0, 60.0, 75.0].iter().enumerate() {
            let (s, c) = degrees.to_radians().sin_cos();
            let (dx, dy) = (x - (40.0 + 30.0 * i as f32), y - 108.0);
            if (dx * s - dy * c).abs() < half_width && (dx * c + dy * s).abs() < 80.0 {
                return true;
            }
        }
    }
    // A ring.
    let r = ((x - 230.0).powi(2) + (y - 60.0).powi(2)).sqrt();
    if (r - 34.0).abs() < half_width {
        return true;
    }
    // Glyphs: rows of "E", "H" and "T" shapes, 7 by 11 pixels.
    for row in 0..3 {
        for column in 0..6 {
            let gx = 200.0 + column as f32 * 14.0;
            let gy = 120.0 + row as f32 * 20.0;
            let (u, v) = (x - gx, y - gy);
            if !(0.0..7.0).contains(&u) || !(0.0..11.0).contains(&v) {
                continue;
            }
            let bar_v = |at: f32| (u - at).abs() < half_width;
            let bar_h = |at: f32| (v - at).abs() < half_width;
            let hit = match (row + column) % 3 {
                0 => bar_v(1.0) || bar_h(1.0) || bar_h(5.5) || bar_h(10.0),
                1 => bar_v(1.0) || bar_v(6.0) || bar_h(5.5),
                _ => bar_h(1.0) || bar_v(3.5),
            };
            if hit {
                return true;
            }
        }
    }
    false
}

/// The test pattern at `width` x `height`, box-filtered from `samples` x `samples` points per
/// pixel: dark strokes on a light background with a gentle colour ramp.
fn pattern(width: u32, height: u32, samples: u32) -> Image {
    let (sx, sy) = (384.0 / width as f32, 216.0 / height as f32);
    Image::from_fn(width, height, |px, py| {
        let mut sum = [0.0f32; 3];
        for j in 0..samples {
            for i in 0..samples {
                let x = (px as f32 + (i as f32 + 0.5) / samples as f32) * sx;
                let y = (py as f32 + (j as f32 + 0.5) / samples as f32) * sy;
                let background = [0.85 - 0.1 * x / 384.0, 0.8, 0.75 + 0.1 * y / 216.0];
                let colour = if on_stroke(x, y) {
                    [0.1, 0.12, 0.15]
                } else {
                    background
                };
                for (s, c) in sum.iter_mut().zip(colour) {
                    *s += c;
                }
            }
        }
        sum.map(|s| s / (samples * samples) as f32)
    })
}

// ---------------------------------------------------------------------------------------------
// Running FSR 1.

/// A source texture of `texture_size` in `format`, magenta except for `image` at the top left.
fn source_texture(
    gpu: &Gpu,
    image: &Image,
    format: wgpu::TextureFormat,
    texture_size: [u32; 2],
) -> wgpu::Texture {
    let texture = gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("fsr1 test source"),
        size: wgpu::Extent3d {
            width: texture_size[0],
            height: texture_size[1],
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    let padded = Image::from_fn(texture_size[0], texture_size[1], |x, y| {
        if x < image.width && y < image.height {
            image.at(x as i32, y as i32)
        } else {
            [1.0, 0.0, 1.0]
        }
    });
    gpu.queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture: &texture,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        &padded.to_rgba8(),
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(texture_size[0] * 4),
            rows_per_image: Some(texture_size[1]),
        },
        texture.size(),
    );
    texture
}

fn output_texture(gpu: &Gpu, format: wgpu::TextureFormat, size: [u32; 2]) -> wgpu::Texture {
    gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("fsr1 test output"),
        size: wgpu::Extent3d {
            width: size[0],
            height: size[1],
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    })
}

/// The bytes of an RGBA8 texture, row by row without padding.
fn read_rgba8(gpu: &Gpu, texture: &wgpu::Texture) -> Vec<u8> {
    let (width, height) = (texture.width(), texture.height());
    let stride = (width * 4).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
    let buffer = gpu.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("fsr1 test readback"),
        size: u64::from(stride * height),
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let mut encoder = gpu.device.create_command_encoder(&Default::default());
    encoder.copy_texture_to_buffer(
        wgpu::TexelCopyTextureInfo {
            texture,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(stride),
                rows_per_image: Some(height),
            },
        },
        texture.size(),
    );
    gpu.queue.submit([encoder.finish()]);
    let slice = buffer.slice(..);
    slice.map_async(wgpu::MapMode::Read, |_| {});
    gpu.device
        .poll(wgpu::PollType::wait_indefinitely())
        .expect("the readback finishes");
    let mapped = slice
        .get_mapped_range()
        .expect("the copy has been waited for");
    let mut out = Vec::with_capacity((width * height * 4) as usize);
    for row in 0..height {
        let start = (row * stride) as usize;
        out.extend_from_slice(&mapped[start..start + (width * 4) as usize]);
    }
    out
}

/// Upscales the `source_size` rectangle of `source` to `output_size` with `fsr` and returns
/// the output's bytes.
fn upscale(
    gpu: &Gpu,
    fsr: &mut Fsr1,
    source: &wgpu::Texture,
    source_size: [u32; 2],
    output_size: [u32; 2],
    sharpness: f32,
) -> Vec<u8> {
    let output = output_texture(gpu, fsr.output_format(), output_size);
    let source_view = source.create_view(&Default::default());
    let output_view = output.create_view(&Default::default());
    let mut encoder = gpu.device.create_command_encoder(&Default::default());
    fsr.record(
        &gpu.device,
        &gpu.queue,
        &mut encoder,
        &Fsr1Frame {
            source: &source_view,
            source_texture_size: [source.width(), source.height()],
            source_size,
            source_srgb: source.format().is_srgb(),
            output: &output_view,
            output_size,
            sharpness,
        },
    );
    gpu.queue.submit([encoder.finish()]);
    read_rgba8(gpu, &output)
}

/// FSR 1 from `image` (uploaded as `Rgba8Unorm`) to `output_size` in `Rgba8Unorm`.
fn fsr1(gpu: &Gpu, image: &Image, output_size: [u32; 2], sharpness: f32) -> Image {
    let source = source_texture(
        gpu,
        image,
        wgpu::TextureFormat::Rgba8Unorm,
        [image.width, image.height],
    );
    let mut fsr = Fsr1::new(&gpu.device, wgpu::TextureFormat::Rgba8Unorm);
    let bytes = upscale(
        gpu,
        &mut fsr,
        &source,
        [image.width, image.height],
        output_size,
        sharpness,
    );
    Image::from_rgba8(output_size[0], output_size[1], &bytes)
}

// ---------------------------------------------------------------------------------------------
// A CPU transcription of the SDK's 32-bit EASU and RCAS (ffx_fsr1.h), line for line with the
// WGSL, to hold the port to.

fn rcp_approx(v: f32) -> f32 {
    f32::from_bits(0x7ef0_7ebb_u32.wrapping_sub(v.to_bits()))
}

fn rcp_medium(v: f32) -> f32 {
    let b = f32::from_bits(0x7ef1_9fff_u32.wrapping_sub(v.to_bits()));
    b * (-b * v + 2.0)
}

fn rsqrt_approx(v: f32) -> f32 {
    f32::from_bits(0x5f34_7d74_u32.wrapping_sub(v.to_bits() >> 1))
}

fn luma2(c: Rgb) -> f32 {
    c[2] * 0.5 + (c[0] * 0.5 + c[1])
}

fn min3(a: Rgb, b: Rgb) -> Rgb {
    [a[0].min(b[0]), a[1].min(b[1]), a[2].min(b[2])]
}

fn max3(a: Rgb, b: Rgb) -> Rgb {
    [a[0].max(b[0]), a[1].max(b[1]), a[2].max(b[2])]
}

fn cpu_easu(source: &Image, width: u32, height: u32) -> Image {
    let con0 = easu_con0([source.width, source.height], [width, height]);
    Image::from_fn(width, height, |x, y| {
        let mut pp = [x as f32 * con0[0] + con0[2], y as f32 * con0[1] + con0[3]];
        let fp = [pp[0].floor(), pp[1].floor()];
        pp = [pp[0] - fp[0], pp[1] - fp[1]];
        let (fx, fy) = (fp[0] as i32, fp[1] as i32);
        let tap = |dx: i32, dy: i32| source.at(fx + dx, fy + dy);
        let (b, c) = (tap(0, -1), tap(1, -1));
        let (e, f, g, h) = (tap(-1, 0), tap(0, 0), tap(1, 0), tap(2, 0));
        let (i, j, k, l) = (tap(-1, 1), tap(0, 1), tap(1, 1), tap(2, 1));
        let (n, o) = (tap(0, 2), tap(1, 2));
        let [bl, cl, el, fl, gl, hl, il, jl, kl, ll, nl, ol] =
            [b, c, e, f, g, h, i, j, k, l, n, o].map(luma2);

        let set = |w: f32, la: f32, lb: f32, lc: f32, ld: f32, le: f32| {
            let mut lx = rcp_approx((ld - lc).abs().max((lc - lb).abs()));
            let dx = ld - lb;
            lx = (dx.abs() * lx).clamp(0.0, 1.0);
            lx *= lx;
            let mut ly = rcp_approx((le - lc).abs().max((lc - la).abs()));
            let dy = le - la;
            ly = (dy.abs() * ly).clamp(0.0, 1.0);
            ly *= ly;
            [dx * w, dy * w, lx * w + ly * w]
        };
        let mut acc = [0.0f32; 3];
        for s in [
            set((1.0 - pp[0]) * (1.0 - pp[1]), bl, el, fl, gl, jl),
            set(pp[0] * (1.0 - pp[1]), cl, fl, gl, hl, kl),
            set((1.0 - pp[0]) * pp[1], fl, il, jl, kl, nl),
            set(pp[0] * pp[1], gl, jl, kl, ll, ol),
        ] {
            acc = [acc[0] + s[0], acc[1] + s[1], acc[2] + s[2]];
        }
        let mut dir = [acc[0], acc[1]];
        let mut len = acc[2];
        let mut dir_r = dir[0] * dir[0] + dir[1] * dir[1];
        let zero = dir_r < 1.0 / 32768.0;
        dir_r = rsqrt_approx(dir_r);
        if zero {
            dir_r = 1.0;
            dir[0] = 1.0;
        }
        dir = [dir[0] * dir_r, dir[1] * dir_r];
        len *= 0.5;
        len *= len;
        let stretch =
            (dir[0] * dir[0] + dir[1] * dir[1]) * rcp_approx(dir[0].abs().max(dir[1].abs()));
        let len2 = [1.0 + (stretch - 1.0) * len, 1.0 - 0.5 * len];
        let lob = 0.5 + ((1.0 / 4.0 - 0.04) - 0.5) * len;
        let clp = rcp_approx(lob);
        let min4 = min3(min3(min3(f, g), j), k);
        let max4 = max3(max3(max3(f, g), j), k);

        let mut colour = [0.0f32; 3];
        let mut weight = 0.0f32;
        for (offset, texel) in [
            ([0.0, -1.0], b),
            ([1.0, -1.0], c),
            ([-1.0, 1.0], i),
            ([0.0, 1.0], j),
            ([0.0, 0.0], f),
            ([-1.0, 0.0], e),
            ([1.0, 1.0], k),
            ([2.0, 1.0], l),
            ([2.0, 0.0], h),
            ([1.0, 0.0], g),
            ([1.0, 2.0], o),
            ([0.0, 2.0], n),
        ] {
            let off: [f32; 2] = [offset[0] - pp[0], offset[1] - pp[1]];
            let v = [
                (off[0] * dir[0] + off[1] * dir[1]) * len2[0],
                (off[0] * -dir[1] + off[1] * dir[0]) * len2[1],
            ];
            let d2 = (v[0] * v[0] + v[1] * v[1]).min(clp);
            let mut wb = (2.0 / 5.0) * d2 - 1.0;
            let mut wa = lob * d2 - 1.0;
            wb *= wb;
            wa *= wa;
            wb = (25.0 / 16.0) * wb - (25.0 / 16.0 - 1.0);
            let w = wb * wa;
            for (a, t) in colour.iter_mut().zip(texel) {
                *a += t * w;
            }
            weight += w;
        }
        let rcp = 1.0 / weight;
        min3(max4, max3(min4, colour.map(|a| a * rcp)))
    })
}

fn cpu_rcas(source: &Image, sharpness: f32) -> Image {
    const LIMIT: f32 = 0.25 - 1.0 / 16.0;
    Image::from_fn(source.width, source.height, |x, y| {
        let (x, y) = (x as i32, y as i32);
        let b = source.at(x, y - 1);
        let d = source.at(x - 1, y);
        let e = source.at(x, y);
        let f = source.at(x + 1, y);
        let h = source.at(x, y + 1);
        let [bl, dl, el, fl, hl] = [b, d, e, f, h].map(luma2);
        let mut nz = 0.25 * bl + 0.25 * dl + 0.25 * fl + 0.25 * hl - el;
        let range = bl.max(dl).max(el.max(fl)).max(hl) - bl.min(dl).min(el.min(fl)).min(hl);
        nz = (nz.abs() * rcp_medium(range)).clamp(0.0, 1.0);
        nz = -0.5 * nz + 1.0;
        let mn4 = min3(min3(min3(b, d), f), h);
        let mx4 = max3(max3(max3(b, d), f), h);
        let mut lobe = f32::MIN;
        for ch in 0..3 {
            let hit_min = mn4[ch] * (1.0 / (4.0 * mx4[ch]));
            let hit_max = (1.0 - mx4[ch]) * (1.0 / (4.0 * mn4[ch] - 4.0));
            let lobe_ch = if mn4[ch] >= 1.0 {
                -hit_min
            } else if mx4[ch] <= 0.0 {
                hit_max
            } else {
                (-hit_min).max(hit_max)
            };
            lobe = lobe.max(lobe_ch);
        }
        lobe = (-LIMIT).max(lobe.min(0.0)) * sharpness;
        lobe *= nz;
        let rcp_l = rcp_medium(4.0 * lobe + 1.0);
        [0, 1, 2]
            .map(|ch| (lobe * b[ch] + lobe * d[ch] + lobe * h[ch] + lobe * f[ch] + e[ch]) * rcp_l)
    })
}

/// The CPU FSR 1 with the GPU's 8-bit storage between and after the passes.
fn cpu_fsr1(source: &Image, output_size: [u32; 2], sharpness: f32) -> Image {
    let easu = cpu_easu(source, output_size[0], output_size[1]).quantised();
    match rcas_constant(sharpness) {
        Some(con) => cpu_rcas(&easu, con).quantised(),
        None => easu,
    }
}

/// A bilinear stretch with the same pixel-centre convention and edge clamp.
fn cpu_bilinear(source: &Image, width: u32, height: u32) -> Image {
    let (sx, sy) = (
        source.width as f32 / width as f32,
        source.height as f32 / height as f32,
    );
    Image::from_fn(width, height, |x, y| {
        let u = (x as f32 + 0.5) * sx - 0.5;
        let v = (y as f32 + 0.5) * sy - 0.5;
        let (x0, y0) = (u.floor(), v.floor());
        let (fx, fy) = (u - x0, v - y0);
        let (x0, y0) = (x0 as i32, y0 as i32);
        let lerp = |a: Rgb, b: Rgb, t: f32| [0, 1, 2].map(|c| a[c] + (b[c] - a[c]) * t);
        let top = lerp(source.at(x0, y0), source.at(x0 + 1, y0), fx);
        let bottom = lerp(source.at(x0, y0 + 1), source.at(x0 + 1, y0 + 1), fx);
        lerp(top, bottom, fy)
    })
    .quantised()
}

// ---------------------------------------------------------------------------------------------
// Measures.

/// The largest and mean absolute difference between two images over all channels, in 8-bit
/// steps.
fn difference(a: &Image, b: &Image) -> (f32, f32) {
    let mut max = 0.0f32;
    let mut sum = 0.0f32;
    for (p, q) in a.rgb.iter().zip(&b.rgb) {
        for c in 0..3 {
            // Both sides are 8-bit values, so the difference is a whole number of steps.
            let d = ((p[c] - q[c]).abs() * 255.0).round();
            max = max.max(d);
            sum += d;
        }
    }
    (max, sum / (a.rgb.len() * 3) as f32)
}

/// The root-mean-square error against `truth`, in 0 to 1.
fn rmse(image: &Image, truth: &Image) -> f32 {
    let sum: f32 = image
        .rgb
        .iter()
        .zip(&truth.rgb)
        .map(|(p, q)| (0..3).map(|c| (p[c] - q[c]).powi(2)).sum::<f32>())
        .sum();
    (sum / (image.rgb.len() * 3) as f32).sqrt()
}

/// The luma gradient magnitude (central differences) at every interior pixel.
fn gradient(image: &Image) -> Vec<f32> {
    let mut out = vec![0.0; image.rgb.len()];
    for y in 1..image.height as i32 - 1 {
        for x in 1..image.width as i32 - 1 {
            let gx = luma(image.at(x + 1, y)) - luma(image.at(x - 1, y));
            let gy = luma(image.at(x, y + 1)) - luma(image.at(x, y - 1));
            out[(y as u32 * image.width + x as u32) as usize] = 0.5 * (gx * gx + gy * gy).sqrt();
        }
    }
    out
}

/// Edge contrast: the mean luma gradient magnitude over the pixels where the ground truth has
/// an edge.
fn edge_contrast(image: &Image, edges: &[bool]) -> f32 {
    let gradient = gradient(image);
    let (sum, count) = gradient
        .iter()
        .zip(edges)
        .filter(|(_, edge)| **edge)
        .fold((0.0, 0usize), |(sum, count), (g, _)| (sum + g, count + 1));
    sum / count as f32
}

// ---------------------------------------------------------------------------------------------
// Tests.

const FULL: [u32; 2] = [384, 216];
const RENDER: [u32; 2] = [256, 144];

/// Holds `gpu`'s EASU and RCAS to the CPU transcription, one stage at a time so that EASU's
/// rounding does not reach the RCAS comparison: EASU against the CPU's EASU of the same source,
/// then EASU + RCAS against the CPU's RCAS of the GPU's own EASU result.
fn matches_the_transcription(gpu: &Gpu, what: &str) {
    let source = pattern(RENDER[0], RENDER[1], 4).quantised();
    let gpu_easu = fsr1(gpu, &source, FULL, 0.0);
    let cpu_easu = cpu_fsr1(&source, FULL, 0.0);
    let sharpness = 0.8;
    let gpu_rcas = fsr1(gpu, &source, FULL, sharpness);
    let cpu_rcas = cpu_rcas(&gpu_easu, rcas_constant(sharpness).unwrap()).quantised();
    for (stage, gpu_out, cpu_out) in [
        ("EASU", &gpu_easu, &cpu_easu),
        ("RCAS", &gpu_rcas, &cpu_rcas),
    ] {
        let (max, mean) = difference(gpu_out, cpu_out);
        println!(
            "{} ({:?}), {what}: {stage} against the CPU transcription, max {max:.0} / mean {mean:.4} steps of 1/255",
            gpu.info.name, gpu.info.backend
        );
        // The GPU may fuse multiply-adds and round its reciprocals differently, which moves a
        // value across a rounding boundary now and then, never further.
        assert!(max <= 1.0, "{stage}: max difference {max}");
        assert!(mean < 0.05, "{stage}: mean difference {mean}");
    }
}

#[test]
fn builds_and_records_with_webgl2_limits() {
    let Some(gpu) = downlevel_gpu() else {
        return;
    };
    matches_the_transcription(&gpu, "WebGL2 limits");
}

#[test]
fn runs_on_the_gl_backend_when_there_is_one() {
    let gpu = match request(
        wgpu::Backends::GL,
        wgpu::Limits::downlevel_webgl2_defaults(),
        wgpu::Features::empty(),
    ) {
        Ok(gpu) => gpu,
        Err(why) => {
            eprintln!("skipping the GL backend: {why}");
            return;
        }
    };
    matches_the_transcription(&gpu, "WebGL2 limits");
}

#[test]
fn thin_strokes_stay_sharper_than_a_bilinear_stretch() {
    let Some(gpu) = downlevel_gpu() else {
        return;
    };
    let truth = pattern(FULL[0], FULL[1], 4).quantised();
    let source = pattern(RENDER[0], RENDER[1], 6).quantised();
    let edges: Vec<bool> = gradient(&truth).iter().map(|g| *g > 0.1).collect();

    let bilinear = cpu_bilinear(&source, FULL[0], FULL[1]);
    let easu = fsr1(&gpu, &source, FULL, 0.0);
    let easu_rcas = fsr1(&gpu, &source, FULL, 0.8);

    let truth_contrast = edge_contrast(&truth, &edges);
    let report = |name: &str, image: &Image| {
        let contrast = edge_contrast(image, &edges);
        let error = rmse(image, &truth);
        println!(
            "{name:>12}: edge contrast {contrast:.4} ({:.0}% of the truth's), RMSE {error:.4}",
            100.0 * contrast / truth_contrast
        );
        (contrast, error)
    };
    println!(
        "{} edge pixels of {}",
        edges.iter().filter(|e| **e).count(),
        edges.len()
    );
    let (bilinear_contrast, bilinear_error) = report("bilinear", &bilinear);
    let (easu_contrast, easu_error) = report("EASU", &easu);
    let (sharp_contrast, sharp_error) = report("EASU + RCAS", &easu_rcas);

    assert!(
        easu_contrast > bilinear_contrast,
        "EASU {easu_contrast} is no sharper than bilinear {bilinear_contrast}"
    );
    assert!(
        sharp_contrast > easu_contrast,
        "RCAS {sharp_contrast} does not sharpen EASU {easu_contrast}"
    );
    assert!(
        easu_error < bilinear_error,
        "EASU's error {easu_error} is no lower than bilinear's {bilinear_error}"
    );
    assert!(
        sharp_error < bilinear_error,
        "EASU + RCAS's error {sharp_error} is no lower than bilinear's {bilinear_error}"
    );
}

#[test]
fn easu_at_one_to_one_leaves_the_image_alone() {
    let Some(gpu) = downlevel_gpu() else {
        return;
    };
    // A smooth image: EASU at 1:1 reproduces it.
    let smooth = Image::from_fn(160, 90, |x, y| {
        let (u, v) = (x as f32 / 160.0, y as f32 / 90.0);
        [
            0.5 + 0.4 * (u * 3.0).sin() * (v * 2.0).cos(),
            0.3 + 0.5 * u * v,
            0.7 - 0.4 * v,
        ]
    })
    .quantised();
    let out = fsr1(&gpu, &smooth, [160, 90], 0.0);
    let (max, mean) = difference(&out, &smooth);
    println!("smooth image at 1:1: max {max:.0} / mean {mean:.4} steps of 1/255");
    assert!(max <= 1.0, "max difference {max}");

    // Thin strokes: on an edge the kernel turns anisotropic and draws on its neighbours, so
    // EASU at 1:1 is not the identity there. What it does guarantee is the dering clamp: every
    // output lies within the range of the four nearest texels (f, g, j, k), which at 1:1 are
    // the pixel itself and its right, lower and lower-right neighbours.
    let strokes = pattern(RENDER[0], RENDER[1], 4).quantised();
    let out = fsr1(&gpu, &strokes, RENDER, 0.0);
    let (max, mean) = difference(&out, &strokes);
    let unchanged = out
        .rgb
        .iter()
        .zip(&strokes.rgb)
        .filter(|(p, q)| (0..3).all(|c| (p[c] - q[c]).abs() * 255.0 <= 1.0))
        .count();
    println!(
        "thin strokes at 1:1: max {max:.0} / mean {mean:.4} steps of 1/255, {:.1}% of pixels within one step",
        100.0 * unchanged as f32 / out.rgb.len() as f32
    );
    for y in 0..RENDER[1] as i32 {
        for x in 0..RENDER[0] as i32 {
            let near = [(0, 0), (1, 0), (0, 1), (1, 1)].map(|(dx, dy)| strokes.at(x + dx, y + dy));
            let got = out.at(x, y);
            for c in 0..3 {
                let low = near.iter().map(|t| t[c]).fold(f32::MAX, f32::min);
                let high = near.iter().map(|t| t[c]).fold(f32::MIN, f32::max);
                assert!(
                    got[c] >= low - 1.0 / 255.0 && got[c] <= high + 1.0 / 255.0,
                    "({x}, {y}) channel {c}: {} outside {low}..{high}",
                    got[c]
                );
            }
        }
    }
    // And the flat background, most of the image, is untouched.
    assert!(unchanged as f32 > 0.8 * out.rgb.len() as f32);
}

#[test]
fn two_runs_are_byte_identical() {
    let Some(gpu) = downlevel_gpu() else {
        return;
    };
    let source = pattern(RENDER[0], RENDER[1], 4).quantised();
    let texture = source_texture(&gpu, &source, wgpu::TextureFormat::Rgba8Unorm, RENDER);
    let mut fsr = Fsr1::new(&gpu.device, wgpu::TextureFormat::Rgba8Unorm);
    let first = upscale(&gpu, &mut fsr, &texture, RENDER, FULL, 0.8);
    // The same instance again, then a fresh one.
    let second = upscale(&gpu, &mut fsr, &texture, RENDER, FULL, 0.8);
    let mut fresh = Fsr1::new(&gpu.device, wgpu::TextureFormat::Rgba8Unorm);
    let third = upscale(&gpu, &mut fresh, &texture, RENDER, FULL, 0.8);
    assert!(first == second, "a second run on the same instance differs");
    assert!(first == third, "a run on a fresh instance differs");
}

#[test]
fn a_pooled_source_reads_only_its_rectangle() {
    let Some(gpu) = downlevel_gpu() else {
        return;
    };
    let source = pattern(RENDER[0], RENDER[1], 4).quantised();
    let tight = source_texture(&gpu, &source, wgpu::TextureFormat::Rgba8Unorm, RENDER);
    // Magenta around the rectangle, which a read past its edge would bleed in.
    let pooled = source_texture(&gpu, &source, wgpu::TextureFormat::Rgba8Unorm, [320, 200]);
    let mut fsr = Fsr1::new(&gpu.device, wgpu::TextureFormat::Rgba8Unorm);
    for sharpness in [0.0, 0.8] {
        let a = upscale(&gpu, &mut fsr, &tight, RENDER, FULL, sharpness);
        let b = upscale(&gpu, &mut fsr, &pooled, RENDER, FULL, sharpness);
        assert!(
            a == b,
            "sharpness {sharpness}: the pooled source reads outside its rectangle"
        );
    }
}

#[test]
fn srgb_sources_and_targets_store_the_same_bytes() {
    let Some(gpu) = downlevel_gpu() else {
        return;
    };
    let source = pattern(RENDER[0], RENDER[1], 4).quantised();
    let plain = source_texture(&gpu, &source, wgpu::TextureFormat::Rgba8Unorm, RENDER);
    let srgb = source_texture(&gpu, &source, wgpu::TextureFormat::Rgba8UnormSrgb, RENDER);
    let mut to_plain = Fsr1::new(&gpu.device, wgpu::TextureFormat::Rgba8Unorm);
    let mut to_srgb = Fsr1::new(&gpu.device, wgpu::TextureFormat::Rgba8UnormSrgb);
    for sharpness in [0.0, 0.8] {
        let reference = Image::from_rgba8(
            FULL[0],
            FULL[1],
            &upscale(&gpu, &mut to_plain, &plain, RENDER, FULL, sharpness),
        );
        for (name, srgb_target, texture) in [
            ("sRGB source", false, &srgb),
            ("sRGB target", true, &plain),
            ("sRGB both", true, &srgb),
        ] {
            let fsr = if srgb_target {
                &mut to_srgb
            } else {
                &mut to_plain
            };
            let out = Image::from_rgba8(
                FULL[0],
                FULL[1],
                &upscale(&gpu, fsr, texture, RENDER, FULL, sharpness),
            );
            let (max, mean) = difference(&out, &reference);
            println!("{name}, sharpness {sharpness}: max {max:.0} / mean {mean:.4} steps of 1/255");
            // An sRGB source is rounded back to its bytes before filtering, so it matches
            // exactly; an sRGB target is one decode and hardware encode away, which rounds.
            let allowed = if srgb_target { 1.0 } else { 0.0 };
            assert!(max <= allowed, "{name}: max difference {max}");
        }
    }
}

/// The cost at 1280x720 to 1920x1080, EASU alone and with RCAS. Run it on a quiet GPU with
/// `cargo test -p ackee_upscale --test fsr1 -- --ignored --nocapture`.
#[test]
#[ignore = "a benchmark: run it on purpose, on a quiet GPU"]
fn cost_from_720p_to_1080p() {
    let gpu = match request(
        wgpu::Backends::all(),
        wgpu::Limits::default(),
        wgpu::Features::TIMESTAMP_QUERY | wgpu::Features::TIMESTAMP_QUERY_INSIDE_ENCODERS,
    ) {
        Ok(gpu) => gpu,
        Err(why) => {
            eprintln!("skipping: {why}");
            return;
        }
    };
    let timestamps = gpu.device.features().contains(
        wgpu::Features::TIMESTAMP_QUERY | wgpu::Features::TIMESTAMP_QUERY_INSIDE_ENCODERS,
    );
    let (render, output) = ([1280, 720], [1920, 1080]);
    let source = pattern(render[0], render[1], 1);
    let texture = source_texture(&gpu, &source, wgpu::TextureFormat::Rgba8Unorm, render);
    let target = output_texture(&gpu, wgpu::TextureFormat::Rgba8Unorm, output);
    let source_view = texture.create_view(&Default::default());
    let target_view = target.create_view(&Default::default());
    let mut fsr = Fsr1::new(&gpu.device, wgpu::TextureFormat::Rgba8Unorm);
    const RUNS: u32 = 200;
    for sharpness in [0.0, 0.8] {
        let frame = Fsr1Frame {
            source: &source_view,
            source_texture_size: render,
            source_size: render,
            source_srgb: false,
            output: &target_view,
            output_size: output,
            sharpness,
        };
        // Warm up: pipelines, the intermediate, the clocks.
        for _ in 0..3 {
            let mut encoder = gpu.device.create_command_encoder(&Default::default());
            for _ in 0..RUNS {
                fsr.record(&gpu.device, &gpu.queue, &mut encoder, &frame);
            }
            gpu.queue.submit([encoder.finish()]);
            gpu.device
                .poll(wgpu::PollType::wait_indefinitely())
                .expect("the warm-up finishes");
        }
        let queries = timestamps.then(|| {
            gpu.device.create_query_set(&wgpu::QuerySetDescriptor {
                label: Some("fsr1 cost"),
                ty: wgpu::QueryType::Timestamp,
                count: 2,
            })
        });
        let resolve = gpu.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("fsr1 cost resolve"),
            size: 16,
            usage: wgpu::BufferUsages::QUERY_RESOLVE | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        let staging = gpu.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("fsr1 cost staging"),
            size: 16,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let mut encoder = gpu.device.create_command_encoder(&Default::default());
        if let Some(queries) = &queries {
            encoder.write_timestamp(queries, 0);
        }
        for _ in 0..RUNS {
            fsr.record(&gpu.device, &gpu.queue, &mut encoder, &frame);
        }
        if let Some(queries) = &queries {
            encoder.write_timestamp(queries, 1);
            encoder.resolve_query_set(queries, 0..2, &resolve, 0);
            encoder.copy_buffer_to_buffer(&resolve, 0, &staging, 0, 16);
        }
        let start = std::time::Instant::now();
        gpu.queue.submit([encoder.finish()]);
        gpu.device
            .poll(wgpu::PollType::wait_indefinitely())
            .expect("the runs finish");
        let wall = start.elapsed().as_secs_f64() * 1000.0 / f64::from(RUNS);
        let gpu_ms = queries.map(|_| {
            let slice = staging.slice(..);
            slice.map_async(wgpu::MapMode::Read, |_| {});
            gpu.device
                .poll(wgpu::PollType::wait_indefinitely())
                .expect("the timestamps arrive");
            let mapped = slice.get_mapped_range().expect("mapped");
            let ticks: &[u64] = bytemuck::cast_slice(&mapped);
            (ticks[1] - ticks[0]) as f64 * f64::from(gpu.queue.get_timestamp_period())
                / 1.0e6
                / f64::from(RUNS)
        });
        println!(
            "{} ({:?}), 1280x720 to 1920x1080, {}: {} ms per upscale by the GPU's clock, \
             {wall:.3} ms by the wall clock",
            gpu.info.name,
            gpu.info.backend,
            if sharpness > 0.0 {
                "EASU + RCAS"
            } else {
                "EASU alone"
            },
            gpu_ms.map_or("n/a".to_string(), |ms| format!("{ms:.3}")),
        );
    }
}
