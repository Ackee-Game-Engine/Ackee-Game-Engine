//! The procedural sky's tables, rebuilt on the GPU each frame but for the two that depend on
//! nothing but the air, which are kept while it is the same.
//!
//! The model is Hillaire's and lives in `shaders/atmosphere.wgsl`; this owns the textures it
//! writes into, the pipelines that write them and the order they run in. There are four:
//!
//! | table | size | what it holds |
//! |---|---|---|
//! | transmittance | 256 x 64 | what survives the trip out of the air, by altitude and angle |
//! | multiple scattering | 32 x 32 | the light that has already bounced, as a factor |
//! | sky view | 256 x 128, 8 mips | the sky itself, lat-long; its mips are the blurred sky |
//! | aerial perspective | 32 x 32 x 32 | what the air between here and there adds and takes |
//!
//! Each reads the ones above it, so they run in that order, and none of them is expensive: the
//! whole chain is about three million steps of a ray march spread over four tiny targets.
//!
//! Both tiers build them with fragment passes. The Full tier could use compute and would save
//! a little, but the saving is under a tenth of a millisecond on tables this size and one code
//! path is worth more than that.
//!
//! Two things live here that are not the air. The sky-view table marches a cheap term of the
//! **cloud deck** ([`crate::clouds`]), so that its mips -- which are the ambient light and the
//! rough reflections -- follow the weather; and the background pass draws the **stars** and the
//! moon's own scattering, so that a night is a night rather than a disc on black. Both are
//! switched off by a zero in the uniform rather than by a branch in the graph, and a frame with
//! neither is the frame this module drew before they existed.

use crate::graph::BeginPass as _;
use ackee_core::math::{Mat4, Vec3};
use bytemuck::{Pod, Zeroable};

/// The transmittance table: cosine with straight up across, altitude down.
pub const TRANSMITTANCE_SIZE: (u32, u32) = (256, 64);
/// The multiple-scattering table, on the same axes.
pub const MULTISCATTER_SIZE: u32 = 32;
/// The sky itself, as a lat-long image with the horizon stretched.
pub const SKY_VIEW_SIZE: (u32, u32) = (256, 128);
/// Mips of it. The last is two texels, which is the sky averaged over each half of the world,
/// and the ambient light reads a mip a little below that.
pub const SKY_VIEW_MIPS: u32 = 8;
/// The aerial-perspective froxels: a cube of the view frustum.
pub const AERIAL_SIZE: u32 = 32;
/// How far it reaches, in kilometres. Past this a surface takes the furthest slice, which is
/// what a mountain on the horizon should look like anyway.
pub const AERIAL_DISTANCE_KM: f32 = 32.0;

const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;

/// The sky the renderer draws, as a scene describes it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AtmosphereSettings {
    pub air: ackee_asset::atmosphere::Atmosphere,
    /// How high the camera is above the ground, in kilometres. A scene in metres near the
    /// origin leaves this at zero and is at sea level.
    pub altitude_km: f32,
    /// How wide the sun looks, in degrees. The real one is about half a degree.
    pub sun_angular_diameter: f32,
    /// How much darker the sun's rim is than its middle, from 0 (a flat disc) to 1.
    pub limb_darkening: f32,
    /// How wide the moon looks, in degrees. Zero draws no moon.
    pub moon_angular_diameter: f32,
    /// How bright the sky is for its sun: 1 as it always was. A surface facing a light of
    /// `intensity` reflects its colour times the intensity, pi times what a radiance meter
    /// would read, so a sky as bright against its surfaces as a real one is at pi.
    pub brightness: f32,
}

impl Default for AtmosphereSettings {
    fn default() -> Self {
        Self {
            air: ackee_asset::atmosphere::Atmosphere::default(),
            altitude_km: 0.0,
            sun_angular_diameter: 0.545,
            limb_darkening: 0.6,
            moon_angular_diameter: 0.52,
            brightness: 1.0,
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Params {
    inverse_view_proj: [[f32; 4]; 4],
    rayleigh: [f32; 4],
    mie: [f32; 4],
    ozone: [f32; 4],
    ground: [f32; 4],
    planet: [f32; 4],
    sun: [f32; 4],
    sun_colour: [f32; 4],
    moon: [f32; 4],
    moon_colour: [f32; 4],
    camera: [f32; 4],
    fog: [f32; 4],
    /// The cloud deck, as `common/clouds.wgsl` unpacks it (see [`crate::clouds`]). The sky-view
    /// table marches a cheap term of it so that the light the scene takes from the sky follows
    /// the weather; all zero with no clouds, and the fourth component of the first is the
    /// switch the shader tests.
    cloud_slab: [f32; 4],
    cloud_weather: [f32; 4],
    cloud_detail: [f32; 4],
    /// x: which of the two cloud targets this frame's march wrote, y: 1 when there is a deck
    /// to composite over the sky at all, z: how bright the stars are, w: the seconds their
    /// twinkle is sampled at.
    cloud_view: [f32; 4],
    /// x: how much of an image sky drawn under the background shows through it (Phase 50d).
    image: [f32; 4],
    /// The night (Phase 50e): x 1 when a catalogue's stars replace the hashed field, y the
    /// Milky Way's brightness, z 1 when the moon is lit for its phase, w earthshine.
    night: [f32; 4],
    /// The rows of the turn from the world to the night sky's equatorial frame.
    night_rows: [[f32; 4]; 3],
    /// xyz: the direction the moon is lit from, w: how much of it is lit.
    moon_phase: [f32; 4],
    /// Where the camera sees what the background draws, 0 to 1 across the frame: the
    /// camera's is the background's times xy plus zw, for reading the cloud deck and the fog.
    /// One and nothing for the camera; a scope's lens ([`crate::scope`]) looks from its eye.
    remap: [f32; 4],
}

/// The night sky a frame draws over the computed sky (Phase 50e). All of it is off by
/// default, which draws the hashed star field and a flat moon, as every scene did before.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NightSkyFrame {
    /// Whether the night sky's map holds a catalogue's stars, which then replace the hashed
    /// field.
    pub catalogue: bool,
    /// How bright the map's Milky Way is drawn, 0 for none.
    pub milky_way: f32,
    /// The turn from the world to the equatorial frame the map is in (its rows), from the
    /// latitude and the sidereal time.
    pub to_equatorial: ackee_core::math::Mat3,
    /// The direction the moon is lit from for the date's phase, and how much of it is lit;
    /// `None` draws the flat disc.
    pub moon_phase: Option<(Vec3, f32)>,
    /// How bright the moon's dark side is with the Earth's light on it, as a fraction of its
    /// lit side.
    pub earthshine: f32,
}

impl Default for NightSkyFrame {
    fn default() -> Self {
        Self {
            catalogue: false,
            milky_way: 0.0,
            to_equatorial: ackee_core::math::Mat3::IDENTITY,
            moon_phase: None,
            earthshine: 0.0,
        }
    }
}

/// What a frame tells the tables about where the sun is and who is looking.
pub(crate) struct AtmosphereFrame {
    pub settings: AtmosphereSettings,
    pub view_proj: Mat4,
    pub camera: Vec3,
    /// The direction towards the sun, and its colour times its intensity.
    pub sun: Vec3,
    pub sun_colour: [f32; 3],
    /// The same for a second directional light, if the scene has one: the moon.
    pub moon: Option<(Vec3, [f32; 3])>,
    /// The frame's size, and whether there is fog between the camera and the sky.
    pub size: (u32, u32),
    pub fog: bool,
    /// The cloud deck over the sky ([`crate::clouds`]), or `None` for a clear one.
    pub clouds: Option<CloudBackground>,
    /// How bright the stars are (0 by day) and the seconds their twinkle is sampled at.
    pub stars: (f32, f32),
    /// How much of an image sky drawn first shows through (Phase 50d), 0 for none.
    pub image_weight: f32,
    /// The night's catalogue stars, Milky Way and moon (Phase 50e).
    pub night: NightSkyFrame,
}

/// What the sky's background pass needs to know about the cloud deck in front of it.
pub(crate) struct CloudBackground {
    /// The slab, the weather map and the detail frequencies, as every shader that has clouds
    /// carries them.
    pub params: [[f32; 4]; 3],
    /// Which of the two quarter-resolution targets this frame's march wrote. Both are bound;
    /// the pass reads the one this names, which is what saves a bind group a frame.
    pub target: usize,
}

/// All that the transmittance and multiple-scattering tables depend on: what the air is made of,
/// the ground's albedo, and the radii of the planet and of the top of the air. Not the sun, nor
/// where the camera is.
type AirKey = [[f32; 4]; 5];

/// The tables, and everything that writes them.
pub(crate) struct AtmosphereGpu {
    params: wgpu::Buffer,
    /// One buffer per aerial slice: a queue write lands before every command recorded this
    /// frame, so thirty-two slices cannot share one.
    slice_params: Vec<wgpu::Buffer>,
    transmittance: wgpu::TextureView,
    multiscatter: wgpu::TextureView,
    sky_view: wgpu::TextureView,
    sky_view_mips: Vec<wgpu::TextureView>,
    aerial: wgpu::TextureView,
    /// The fog volume the background looks through, kept so the group can be made again when
    /// the cloud targets behind it change.
    fog: wgpu::TextureView,
    /// 1x1 black, bound where a scene has no atmosphere: sampling it costs a texel and reads
    /// as "no sky", which is what the shading should see.
    empty_2d: wgpu::TextureView,
    empty_3d: wgpu::TextureView,
    sampler: wgpu::Sampler,
    transmittance_group: wgpu::BindGroup,
    multiscatter_group: wgpu::BindGroup,
    sky_group: wgpu::BindGroup,
    slice_groups: Vec<wgpu::BindGroup>,
    background_group: wgpu::BindGroup,
    /// A scope's lens's background ([`crate::scope`], ADR 0154): its own parameters and
    /// group, made the first frame a lens is drawn and again whenever the group above is.
    scope_background: Option<(wgpu::Buffer, wgpu::BindGroup)>,
    downsample_groups: Vec<wgpu::BindGroup>,
    pipelines: Pipelines,
    /// The air this frame's tables are of.
    air: AirKey,
    /// The air the transmittance and multiple-scattering tables hold, once they are drawn.
    tables_of: std::sync::Mutex<Option<AirKey>>,
    /// The cloud targets the background reads, kept so the group can be made again when the
    /// night sky's map changes.
    clouds: [wgpu::TextureView; 2],
    /// The night sky's map (Phase 50e), or a 1x1 black cube.
    night_sky: wgpu::TextureView,
    /// Whether `night_sky` is a map rather than the black cube.
    pub night_sky_present: bool,
    /// Whether the scene has asked for a procedural sky.
    pub enabled: bool,
}

struct Pipelines {
    transmittance: wgpu::RenderPipeline,
    multiscatter: wgpu::RenderPipeline,
    sky_view: wgpu::RenderPipeline,
    aerial: wgpu::RenderPipeline,
    background: wgpu::RenderPipeline,
    /// The background over an image sky (Phase 50d): blended rather than replacing.
    background_over: wgpu::RenderPipeline,
    downsample: wgpu::RenderPipeline,
}

/// The four preprocessed variants of `atmosphere.wgsl`. They differ only in which tables they
/// are allowed to read, which is what keeps a pass from sampling the target it is writing.
pub(crate) struct AtmosphereShaders<'a> {
    pub transmittance: &'a str,
    pub multiscatter: &'a str,
    pub sky: &'a str,
    pub background: &'a str,
}

impl AtmosphereGpu {
    pub fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        fog: &wgpu::TextureView,
        clouds: &[wgpu::TextureView; 2],
        shaders: &AtmosphereShaders<'_>,
        cache: Option<&wgpu::PipelineCache>,
    ) -> Self {
        let table = |label, width: u32, height: u32, mips: u32| {
            device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d {
                    width,
                    height,
                    depth_or_array_layers: 1,
                },
                mip_level_count: mips,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: FORMAT,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            })
        };
        let transmittance = table(
            "ackee atmosphere transmittance",
            TRANSMITTANCE_SIZE.0,
            TRANSMITTANCE_SIZE.1,
            1,
        );
        let multiscatter = table(
            "ackee atmosphere multiple scattering",
            MULTISCATTER_SIZE,
            MULTISCATTER_SIZE,
            1,
        );
        let sky_view = table(
            "ackee sky view",
            SKY_VIEW_SIZE.0,
            SKY_VIEW_SIZE.1,
            SKY_VIEW_MIPS,
        );
        let aerial = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("ackee aerial perspective"),
            size: wgpu::Extent3d {
                width: AERIAL_SIZE,
                height: AERIAL_SIZE,
                depth_or_array_layers: AERIAL_SIZE,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D3,
            format: FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });

        let mip = |texture: &wgpu::Texture, level: u32| {
            texture.create_view(&wgpu::TextureViewDescriptor {
                base_mip_level: level,
                mip_level_count: Some(1),
                ..Default::default()
            })
        };
        let sky_view_mips: Vec<wgpu::TextureView> =
            (0..SKY_VIEW_MIPS).map(|l| mip(&sky_view, l)).collect();
        // Every mip but the last, as a source: the downsample chain reads level n and writes
        // level n + 1, and a view of one level is what keeps those apart.
        let transmittance_view = transmittance.create_view(&Default::default());
        let multiscatter_view = multiscatter.create_view(&Default::default());
        let sky_view_view = sky_view.create_view(&Default::default());
        let aerial_view = aerial.create_view(&wgpu::TextureViewDescriptor {
            dimension: Some(wgpu::TextureViewDimension::D3),
            ..Default::default()
        });

        let params = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ackee atmosphere params"),
            size: size_of::<Params>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let slice_params: Vec<wgpu::Buffer> = (0..AERIAL_SIZE)
            .map(|i| {
                device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some(&format!("ackee aerial slice {i}")),
                    size: size_of::<Params>() as u64,
                    usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                })
            })
            .collect();
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("ackee atmosphere sampler"),
            // Clamped on every axis. The transmittance and multiple-scattering tables run
            // from straight down to straight up, and a wrap there would answer a lookup at
            // the zenith with the value for a ray into the ground -- which is black, and was
            // exactly the bug that halved the light under a midday sun. The sky-view table
            // wraps in azimuth, but its first and last columns are the same direction, so
            // clamping them costs a texel of blending at the seam and nothing else.
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });

        let empty = crate::environment::empty_texture(device, queue);
        let empty_3d = crate::environment::empty_3d_texture(device, queue);
        let night_sky = black_cube(device, queue);

        let layouts = Layouts::new(device);
        let group = |label, layout: &wgpu::BindGroupLayout, entries: Vec<wgpu::BindGroupEntry>| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some(label),
                layout,
                entries: &entries,
            })
        };
        let sampler_entry = sampler_entry(&sampler);
        let transmittance_group = group(
            "ackee atmosphere transmittance",
            &layouts.params_only,
            vec![uniform(&params), sampler_entry.clone()],
        );
        let multiscatter_group = group(
            "ackee atmosphere multiple scattering",
            &layouts.with_transmittance,
            vec![
                uniform(&params),
                sampler_entry.clone(),
                texture_entry(2, &transmittance_view),
            ],
        );
        let sky_group = group(
            "ackee sky view",
            &layouts.with_both,
            vec![
                uniform(&params),
                sampler_entry.clone(),
                texture_entry(2, &transmittance_view),
                texture_entry(3, &multiscatter_view),
            ],
        );
        let slice_groups = slice_params
            .iter()
            .map(|buffer| {
                group(
                    "ackee aerial perspective slice",
                    &layouts.with_both,
                    vec![
                        uniform(buffer),
                        sampler_entry.clone(),
                        texture_entry(2, &transmittance_view),
                        texture_entry(3, &multiscatter_view),
                    ],
                )
            })
            .collect();
        // Both cloud targets, not one: the march ping-pongs between them, and binding the
        // pair once costs a texture slot in a group of its own while binding the right one
        // would cost a bind group every frame. Which of the two this frame's march wrote is a
        // number in the uniform.
        let background_group = group(
            "ackee sky background",
            &layouts.with_sky_view,
            vec![
                uniform(&params),
                sampler_entry.clone(),
                texture_entry(2, &transmittance_view),
                texture_entry(4, &sky_view_view),
                texture_entry(5, fog),
                texture_entry(6, &clouds[0]),
                texture_entry(7, &clouds[1]),
                texture_entry(8, &night_sky),
            ],
        );
        let downsample_groups = (0..SKY_VIEW_MIPS - 1)
            .map(|level| {
                group(
                    "ackee sky view downsample",
                    &layouts.downsample,
                    vec![
                        uniform(&params),
                        sampler_entry.clone(),
                        texture_entry(4, &sky_view_mips[level as usize]),
                    ],
                )
            })
            .collect();

        let pipelines = Pipelines::new(device, shaders, &layouts, cache);
        Self {
            params,
            slice_params,
            transmittance: transmittance_view,
            multiscatter: multiscatter_view,
            sky_view: sky_view_view,
            sky_view_mips,
            aerial: aerial_view,
            fog: fog.clone(),
            empty_2d: empty,
            empty_3d,
            sampler,
            transmittance_group,
            multiscatter_group,
            sky_group,
            slice_groups,
            background_group,
            scope_background: None,
            downsample_groups,
            pipelines,
            air: AirKey::default(),
            tables_of: std::sync::Mutex::new(None),
            clouds: clouds.clone(),
            night_sky,
            night_sky_present: false,
            enabled: false,
        }
    }

    /// Gives the background a night sky's map to draw from (Phase 50e), uploaded by
    /// [`night_sky_texture`], or takes it away (`None`, and the black cube the caller made).
    pub fn set_night_sky(&mut self, device: &wgpu::Device, map: wgpu::TextureView, present: bool) {
        self.night_sky_present = present;
        self.night_sky = map;
        let clouds = self.clouds.clone();
        self.set_cloud_targets(device, &clouds);
    }

    /// Points the background pass at a new pair of cloud targets, after the clouds have been
    /// made again at a new size or for a new tier.
    ///
    /// Not once a frame: which of the two the march wrote is a number in the uniform, so the
    /// group only changes when the textures themselves do.
    pub fn set_cloud_targets(&mut self, device: &wgpu::Device, clouds: &[wgpu::TextureView; 2]) {
        self.clouds = clouds.clone();
        self.background_group = self.background_group(device, &self.params);
        self.scope_background = None;
    }

    /// The background's group over the parameters in `params`.
    fn background_group(&self, device: &wgpu::Device, params: &wgpu::Buffer) -> wgpu::BindGroup {
        let layouts = Layouts::new(device);
        let clouds = &self.clouds;
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ackee sky background"),
            layout: &layouts.with_sky_view,
            entries: &[
                uniform(params),
                sampler_entry(&self.sampler),
                texture_entry(2, &self.transmittance),
                texture_entry(4, &self.sky_view),
                texture_entry(5, &self.fog),
                texture_entry(6, &clouds[0]),
                texture_entry(7, &clouds[1]),
                texture_entry(8, &self.night_sky),
            ],
        })
    }

    /// Rebuilds the pipelines from new shader source, for a shader reload.
    pub fn rebuild_pipelines(
        &mut self,
        device: &wgpu::Device,
        shaders: &AtmosphereShaders<'_>,
        cache: Option<&wgpu::PipelineCache>,
    ) {
        let layouts = Layouts::new(device);
        self.pipelines = Pipelines::new(device, shaders, &layouts, cache);
        *self.tables_of.get_mut().expect("not poisoned") = None;
    }

    /// The sky as a lat-long image, or 1x1 black where the scene has no atmosphere.
    pub fn sky_view(&self) -> &wgpu::TextureView {
        match self.enabled {
            true => &self.sky_view,
            false => &self.empty_2d,
        }
    }

    /// The aerial-perspective froxels, or a 1x1x1 that adds nothing and takes nothing.
    pub fn aerial(&self) -> &wgpu::TextureView {
        match self.enabled {
            true => &self.aerial,
            false => &self.empty_3d,
        }
    }

    pub fn sampler(&self) -> &wgpu::Sampler {
        &self.sampler
    }

    /// Writes this frame's parameters, including one copy per aerial slice.
    pub fn prepare(&mut self, queue: &wgpu::Queue, frame: &AtmosphereFrame) {
        let mut params = self.params(frame);
        self.air = [
            params.rayleigh,
            params.mie,
            params.ozone,
            params.ground,
            [params.planet[0], params.planet[1], 0.0, 0.0],
        ];
        queue.write_buffer(&self.params, 0, bytemuck::bytes_of(&params));
        for (slice, buffer) in self.slice_params.iter().enumerate() {
            params.camera[3] = slice as f32;
            queue.write_buffer(buffer, 0, bytemuck::bytes_of(&params));
        }
    }

    /// Writes a scope's lens's background parameters ([`crate::scope`], ADR 0154): the
    /// frame's, seen through the lens's `view_proj` on a target `size` across, with the deck
    /// and the fog read where the camera sees them (`remap`, 0 to 1 across the frame). Makes
    /// the lens's group the first time.
    pub(crate) fn prepare_scope(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        frame: &AtmosphereFrame,
        view_proj: Mat4,
        size: u32,
        remap: [f32; 4],
    ) {
        let mut params = self.params(frame);
        params.inverse_view_proj = view_proj.inverse().to_cols_array_2d();
        params.fog[0] = 1.0 / size.max(1) as f32;
        params.fog[1] = 1.0 / size.max(1) as f32;
        params.remap = remap;
        if self.scope_background.is_none() {
            let buffer = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("ackee scope sky background"),
                size: std::mem::size_of::<Params>() as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let group = self.background_group(device, &buffer);
            self.scope_background = Some((buffer, group));
        }
        if let Some((buffer, _)) = &self.scope_background {
            queue.write_buffer(buffer, 0, bytemuck::bytes_of(&params));
        }
    }

    /// The parameters for the camera's view of `frame`.
    fn params(&self, frame: &AtmosphereFrame) -> Params {
        let air = &frame.settings.air;
        let moon = frame.moon.unwrap_or((Vec3::NEG_Y, [0.0; 3]));
        let clouds = frame.clouds.as_ref();
        Params {
            inverse_view_proj: frame.view_proj.inverse().to_cols_array_2d(),
            rayleigh: [
                air.rayleigh_scattering[0],
                air.rayleigh_scattering[1],
                air.rayleigh_scattering[2],
                air.rayleigh_height.max(1e-3),
            ],
            mie: [
                air.mie_scattering,
                air.mie_absorption,
                air.mie_height.max(1e-3),
                air.mie_anisotropy,
            ],
            ozone: [
                air.ozone_absorption[0],
                air.ozone_absorption[1],
                air.ozone_absorption[2],
                air.ozone_centre,
            ],
            ground: [
                air.ground_albedo[0],
                air.ground_albedo[1],
                air.ground_albedo[2],
                air.ozone_width.max(1e-3),
            ],
            planet: [
                air.planet_radius,
                air.top_radius(),
                frame.settings.altitude_km.max(0.0),
                AERIAL_DISTANCE_KM,
            ],
            sun: [
                frame.sun.x,
                frame.sun.y,
                frame.sun.z,
                frame.settings.sun_angular_diameter.to_radians(),
            ],
            sun_colour: [
                frame.sun_colour[0],
                frame.sun_colour[1],
                frame.sun_colour[2],
                frame.settings.limb_darkening.clamp(0.0, 1.0),
            ],
            moon: [
                moon.0.x,
                moon.0.y,
                moon.0.z,
                match frame.moon.is_some() {
                    true => frame.settings.moon_angular_diameter.to_radians(),
                    false => 0.0,
                },
            ],
            moon_colour: [moon.1[0], moon.1[1], moon.1[2], 0.0],
            camera: [frame.camera.x, frame.camera.y, frame.camera.z, 0.0],
            fog: [
                1.0 / frame.size.0.max(1) as f32,
                1.0 / frame.size.1.max(1) as f32,
                f32::from(u8::from(frame.fog)),
                0.0,
            ],
            cloud_slab: clouds.map_or([0.0; 4], |c| c.params[0]),
            cloud_weather: clouds.map_or([0.0; 4], |c| c.params[1]),
            cloud_detail: clouds.map_or([0.0; 4], |c| c.params[2]),
            cloud_view: [
                clouds.map_or(0.0, |c| c.target as f32),
                f32::from(u8::from(clouds.is_some())),
                frame.stars.0.max(0.0),
                frame.stars.1,
            ],
            image: [frame.image_weight.clamp(0.0, 1.0), 0.0, 0.0, 0.0],
            night: [
                f32::from(u8::from(frame.night.catalogue && self.night_sky_present)),
                match self.night_sky_present {
                    true => frame.night.milky_way.max(0.0),
                    false => 0.0,
                },
                f32::from(u8::from(frame.night.moon_phase.is_some())),
                frame.night.earthshine.max(0.0),
            ],
            night_rows: {
                let m = frame.night.to_equatorial;
                [
                    m.row(0).extend(0.0).to_array(),
                    m.row(1).extend(0.0).to_array(),
                    m.row(2).extend(0.0).to_array(),
                ]
            },
            moon_phase: frame
                .night
                .moon_phase
                .map_or([0.0; 4], |(lit_from, fraction)| {
                    lit_from.normalize_or_zero().extend(fraction).to_array()
                }),
            remap: [1.0, 1.0, 0.0, 0.0],
        }
    }

    /// Builds every table, in the order each depends on the one before. The first two are of the
    /// air alone, and are kept for as long as it is the same.
    pub fn record(&self, encoder: &mut wgpu::CommandEncoder) {
        let mut tables_of = self.tables_of.lock().expect("not poisoned");
        if *tables_of != Some(self.air) {
            *tables_of = Some(self.air);
            pass(
                encoder,
                "ackee atmosphere transmittance",
                &self.transmittance,
                None,
                &self.pipelines.transmittance,
                &self.transmittance_group,
            );
            pass(
                encoder,
                "ackee atmosphere multiple scattering",
                &self.multiscatter,
                None,
                &self.pipelines.multiscatter,
                &self.multiscatter_group,
            );
        }
        drop(tables_of);
        pass(
            encoder,
            "ackee sky view",
            &self.sky_view_mips[0],
            None,
            &self.pipelines.sky_view,
            &self.sky_group,
        );
        // The blurred sky, a mip at a time: this is what a rough surface reflects and what the
        // ambient light reads, so it is part of the sky and not a nicety.
        for (level, group) in self.downsample_groups.iter().enumerate() {
            pass(
                encoder,
                "ackee sky view downsample",
                &self.sky_view_mips[level + 1],
                None,
                &self.pipelines.downsample,
                group,
            );
        }
        for (slice, group) in self.slice_groups.iter().enumerate() {
            pass(
                encoder,
                "ackee aerial perspective",
                &self.aerial,
                Some(slice as u32),
                &self.pipelines.aerial,
                group,
            );
        }
    }

    /// Draws the sky behind everything else. Call inside the forward pass, where the cube-map
    /// skybox would otherwise go.
    pub fn draw_background(&self, pass: &mut wgpu::RenderPass<'_>) {
        pass.set_pipeline(&self.pipelines.background);
        pass.set_bind_group(0, &self.background_group, &[]);
        pass.draw(0..3, 0..1);
    }

    /// The same over an image sky the sky pass drew first (Phase 50d): the image shows through
    /// by the frame's `image_weight`, under the clouds and the fog.
    pub fn draw_background_over(&self, pass: &mut wgpu::RenderPass<'_>) {
        pass.set_pipeline(&self.pipelines.background_over);
        pass.set_bind_group(0, &self.background_group, &[]);
        pass.draw(0..3, 0..1);
    }

    /// [`Self::draw_background`] (or, `over` an image sky, [`Self::draw_background_over`]) in
    /// a scope's lens, with the group [`Self::prepare_scope`] made: nothing before it has.
    pub(crate) fn draw_scope_background(&self, pass: &mut wgpu::RenderPass<'_>, over: bool) {
        let Some((_, group)) = &self.scope_background else {
            return;
        };
        pass.set_pipeline(match over {
            true => &self.pipelines.background_over,
            false => &self.pipelines.background,
        });
        pass.set_bind_group(0, group, &[]);
        pass.draw(0..3, 0..1);
    }
}

fn uniform<'a>(buffer: &'a wgpu::Buffer) -> wgpu::BindGroupEntry<'a> {
    wgpu::BindGroupEntry {
        binding: 0,
        resource: buffer.as_entire_binding(),
    }
}

fn sampler_entry(sampler: &wgpu::Sampler) -> wgpu::BindGroupEntry<'_> {
    wgpu::BindGroupEntry {
        binding: 1,
        resource: wgpu::BindingResource::Sampler(sampler),
    }
}

fn texture_entry(binding: u32, view: &wgpu::TextureView) -> wgpu::BindGroupEntry<'_> {
    wgpu::BindGroupEntry {
        binding,
        resource: wgpu::BindingResource::TextureView(view),
    }
}

fn pass(
    encoder: &mut wgpu::CommandEncoder,
    label: &str,
    target: &wgpu::TextureView,
    depth_slice: Option<u32>,
    pipeline: &wgpu::RenderPipeline,
    group: &wgpu::BindGroup,
) {
    let mut render = encoder.begin_pass(&wgpu::RenderPassDescriptor {
        label: Some(label),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: target,
            depth_slice,
            resolve_target: None,
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                store: wgpu::StoreOp::Store,
            },
        })],
        depth_stencil_attachment: None,
        timestamp_writes: None,
        occlusion_query_set: None,
        multiview_mask: None,
    });
    render.set_pipeline(pipeline);
    render.set_bind_group(0, group, &[]);
    render.draw(0..3, 0..1);
}

struct Layouts {
    params_only: wgpu::BindGroupLayout,
    with_transmittance: wgpu::BindGroupLayout,
    with_both: wgpu::BindGroupLayout,
    with_sky_view: wgpu::BindGroupLayout,
    downsample: wgpu::BindGroupLayout,
}

impl Layouts {
    fn new(device: &wgpu::Device) -> Self {
        let fragment = wgpu::ShaderStages::FRAGMENT;
        let uniform = wgpu::BindGroupLayoutEntry {
            binding: 0,
            visibility: fragment,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        };
        let sampler = wgpu::BindGroupLayoutEntry {
            binding: 1,
            visibility: fragment,
            ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
            count: None,
        };
        let texture = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: fragment,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: true },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        let make = |label, entries: Vec<wgpu::BindGroupLayoutEntry>| {
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some(label),
                entries: &entries,
            })
        };
        Self {
            params_only: make("ackee atmosphere params", vec![uniform, sampler]),
            with_transmittance: make(
                "ackee atmosphere with transmittance",
                vec![uniform, sampler, texture(2)],
            ),
            with_both: make(
                "ackee atmosphere with both tables",
                vec![uniform, sampler, texture(2), texture(3)],
            ),
            with_sky_view: make(
                "ackee atmosphere with the sky view",
                vec![
                    uniform,
                    sampler,
                    texture(2),
                    texture(4),
                    wgpu::BindGroupLayoutEntry {
                        binding: 5,
                        visibility: fragment,
                        ty: wgpu::BindingType::Texture {
                            sample_type: wgpu::TextureSampleType::Float { filterable: true },
                            view_dimension: wgpu::TextureViewDimension::D3,
                            multisampled: false,
                        },
                        count: None,
                    },
                    // The cloud deck at quarter resolution, both targets of it.
                    texture(6),
                    texture(7),
                    // The night sky's map (Phase 50e).
                    wgpu::BindGroupLayoutEntry {
                        binding: 8,
                        visibility: fragment,
                        ty: wgpu::BindingType::Texture {
                            sample_type: wgpu::TextureSampleType::Float { filterable: true },
                            view_dimension: wgpu::TextureViewDimension::Cube,
                            multisampled: false,
                        },
                        count: None,
                    },
                ],
            ),
            downsample: make(
                "ackee sky view downsample",
                vec![uniform, sampler, texture(4)],
            ),
        }
    }
}

impl Pipelines {
    fn new(
        device: &wgpu::Device,
        shaders: &AtmosphereShaders<'_>,
        layouts: &Layouts,
        cache: Option<&wgpu::PipelineCache>,
    ) -> Self {
        let module = |label: &str, source: &str| {
            device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some(label),
                source: wgpu::ShaderSource::Wgsl(std::borrow::Cow::Borrowed(source)),
            })
        };
        let transmittance_module = module("ackee atmosphere transmittance", shaders.transmittance);
        let multiscatter_module = module("ackee atmosphere multiscatter", shaders.multiscatter);
        let sky_module = module("ackee atmosphere sky", shaders.sky);
        let background_module = module("ackee atmosphere background", shaders.background);
        let build = |label: &str,
                     shader: &wgpu::ShaderModule,
                     layout: &wgpu::BindGroupLayout,
                     entry: &str| {
            let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some(label),
                bind_group_layouts: &[Some(layout)],
                immediate_size: 0,
            });
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&pipeline_layout),
                vertex: wgpu::VertexState {
                    module: shader,
                    entry_point: Some("vs_fullscreen"),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                primitive: Default::default(),
                depth_stencil: None,
                multisample: Default::default(),
                fragment: Some(wgpu::FragmentState {
                    module: shader,
                    entry_point: Some(entry),
                    compilation_options: Default::default(),
                    targets: &[Some(FORMAT.into())],
                }),
                multiview_mask: None,
                cache,
            })
        };
        Self {
            transmittance: build(
                "ackee atmosphere transmittance",
                &transmittance_module,
                &layouts.params_only,
                "fs_transmittance",
            ),
            multiscatter: build(
                "ackee atmosphere multiple scattering",
                &multiscatter_module,
                &layouts.with_transmittance,
                "fs_multiple_scattering",
            ),
            sky_view: build(
                "ackee sky view",
                &sky_module,
                &layouts.with_both,
                "fs_sky_view",
            ),
            aerial: build(
                "ackee aerial perspective",
                &sky_module,
                &layouts.with_both,
                "fs_aerial",
            ),
            background_over: background_pipeline(
                device,
                &layouts.with_sky_view,
                &background_module,
                "fs_background_over",
                // What the image left, times the alpha, plus the air's share: the alpha says
                // how much of the image the clouds and the fog let through.
                Some(wgpu::BlendState {
                    color: wgpu::BlendComponent {
                        src_factor: wgpu::BlendFactor::One,
                        dst_factor: wgpu::BlendFactor::SrcAlpha,
                        operation: wgpu::BlendOperation::Add,
                    },
                    alpha: wgpu::BlendComponent {
                        src_factor: wgpu::BlendFactor::Zero,
                        dst_factor: wgpu::BlendFactor::One,
                        operation: wgpu::BlendOperation::Add,
                    },
                }),
                cache,
            ),
            // The background is the one pass that draws into the frame rather than into a
            // table of its own, so it takes the forward pass's depth and colour formats.
            background: {
                let pipeline_layout =
                    device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                        label: Some("ackee sky background"),
                        bind_group_layouts: &[Some(&layouts.with_sky_view)],
                        immediate_size: 0,
                    });
                device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                    label: Some("ackee sky background"),
                    layout: Some(&pipeline_layout),
                    vertex: wgpu::VertexState {
                        module: &background_module,
                        entry_point: Some("vs_sky_background"),
                        compilation_options: Default::default(),
                        buffers: &[],
                    },
                    primitive: Default::default(),
                    depth_stencil: Some(wgpu::DepthStencilState {
                        format: wgpu::TextureFormat::Depth32Float,
                        depth_write_enabled: Some(false),
                        depth_compare: Some(wgpu::CompareFunction::LessEqual),
                        stencil: Default::default(),
                        bias: Default::default(),
                    }),
                    multisample: Default::default(),
                    fragment: Some(wgpu::FragmentState {
                        module: &background_module,
                        entry_point: Some("fs_background"),
                        compilation_options: Default::default(),
                        targets: &[Some(wgpu::ColorTargetState {
                            format: crate::post::HDR_FORMAT,
                            blend: Some(wgpu::BlendState::REPLACE),
                            write_mask: wgpu::ColorWrites::ALL,
                        })],
                    }),
                    multiview_mask: None,
                    cache,
                })
            },
            downsample: build(
                "ackee sky view downsample",
                &background_module,
                &layouts.downsample,
                "fs_downsample",
            ),
        }
    }
}

/// A pipeline that draws the sky's background into the frame, behind what was drawn before it:
/// the forward pass's depth and colour formats, at the far plane, blended as `blend` says.
fn background_pipeline(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    module: &wgpu::ShaderModule,
    entry: &str,
    blend: Option<wgpu::BlendState>,
    cache: Option<&wgpu::PipelineCache>,
) -> wgpu::RenderPipeline {
    let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("ackee sky background"),
        bind_group_layouts: &[Some(layout)],
        immediate_size: 0,
    });
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("ackee sky background"),
        layout: Some(&pipeline_layout),
        vertex: wgpu::VertexState {
            module,
            entry_point: Some("vs_sky_background"),
            compilation_options: Default::default(),
            buffers: &[],
        },
        primitive: Default::default(),
        depth_stencil: Some(wgpu::DepthStencilState {
            format: wgpu::TextureFormat::Depth32Float,
            depth_write_enabled: Some(false),
            depth_compare: Some(wgpu::CompareFunction::LessEqual),
            stencil: Default::default(),
            bias: Default::default(),
        }),
        multisample: Default::default(),
        fragment: Some(wgpu::FragmentState {
            module,
            entry_point: Some(entry),
            compilation_options: Default::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format: crate::post::HDR_FORMAT,
                blend,
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        multiview_mask: None,
        cache,
    })
}

/// A 1x1 black cube: what the background binds where the scene has no night sky's map.
pub(crate) fn black_cube(device: &wgpu::Device, queue: &wgpu::Queue) -> wgpu::TextureView {
    night_sky_texture(
        device,
        queue,
        &ackee_scene::night::NightSkyMap {
            size: 1,
            texels: vec![[0.0; 4]; 6],
        },
    )
}

/// A night sky's map as a cube texture of half floats (Phase 50e).
pub(crate) fn night_sky_texture(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    map: &ackee_scene::night::NightSkyMap,
) -> wgpu::TextureView {
    use wgpu::util::DeviceExt;
    let data: Vec<u16> = map
        .texels
        .iter()
        .flat_map(|t| t.map(crate::environment::half))
        .collect();
    let texture = device.create_texture_with_data(
        queue,
        &wgpu::TextureDescriptor {
            label: Some("ackee night sky"),
            size: wgpu::Extent3d {
                width: map.size,
                height: map.size,
                depth_or_array_layers: 6,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: FORMAT,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        },
        wgpu::util::TextureDataOrder::LayerMajor,
        bytemuck::cast_slice(&data),
    );
    texture.create_view(&wgpu::TextureViewDescriptor {
        dimension: Some(wgpu::TextureViewDimension::Cube),
        ..Default::default()
    })
}
