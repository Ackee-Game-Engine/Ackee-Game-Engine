//! What the path tracer sees of a scene: triangles with their material colors, the lights in
//! the renderer's units, the sky, and the probe volumes to fill.

use std::f32::consts::PI;
use std::path::Path;

use ackee_asset::environment::CubeMap;
use ackee_asset::{AlphaMode, MeshData};
use ackee_scene::Transform;
use ackee_scene::format::{
    EntityDesc, LightProbesDesc, MaterialDesc, MaterialTemplate, MeshDesc, SceneFile,
};
use glam::Vec3;

use crate::bvh::{Bvh, Triangle};

/// How a surface reflects and emits light. Textures are not sampled: surfaces use their
/// material's base color and emissive factors.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Material {
    /// Diffuse reflectance (linear RGB).
    pub albedo: Vec3,
    /// Emitted radiance.
    pub emissive: Vec3,
    /// Back faces reflect too (otherwise they are black and mark probes inside geometry).
    pub double_sided: bool,
}

/// A directional light: travels along `direction` with `radiance` (color times kilolux).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DirectionalLight {
    pub direction: Vec3,
    pub radiance: Vec3,
}

/// A point or spot light, as the renderer's forward shader sees it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LocalLight {
    pub position: Vec3,
    /// Color times intensity in the renderer's unit (candela / 1000).
    pub color: Vec3,
    pub range: f32,
    /// Spot lights: where they point, and the cone's angle scale and offset.
    pub cone: Option<(Vec3, f32, f32)>,
}

/// Light arriving from directions where rays hit nothing.
#[derive(Debug, Clone, PartialEq)]
pub enum Sky {
    /// Black.
    None,
    /// The renderer's hemisphere ambient term: `ambient * (0.6 + 0.4 * y)`.
    Hemisphere(Vec3),
    /// A blurred environment cube map, times its intensity.
    Environment(CubeMap, f32),
    /// The procedural sky, evaluated where a ray leaves the scene: the same model the renderer
    /// builds its tables from, so a bake and a frame are lit by the same sky rather than by
    /// two guesses at one. The sun's direction and colour come with it, because the sky is the
    /// sun scattered and a table of one without the other means nothing.
    Atmosphere {
        air: Box<ackee_asset::atmosphere::Atmosphere>,
        altitude_km: f32,
        sun: Vec3,
        sun_colour: Vec3,
    },
}

impl Sky {
    pub fn radiance(&self, direction: Vec3) -> Vec3 {
        match self {
            Self::None => Vec3::ZERO,
            Self::Hemisphere(ambient) => *ambient * (0.6 + 0.4 * direction.y),
            Self::Environment(cube, intensity) => cube.sample(direction) * *intensity,
            Self::Atmosphere {
                air,
                altitude_km,
                sun,
                sun_colour,
            } => air.radiance(*altitude_km, direction, *sun) * *sun_colour,
        }
    }
}

/// A light probe volume to bake.
#[derive(Debug, Clone, PartialEq)]
pub struct VolumeRequest {
    /// The entity's name, for messages.
    pub name: Option<String>,
    /// World-space center (the entity's position).
    pub center: Vec3,
    pub desc: LightProbesDesc,
}

impl VolumeRequest {
    pub fn min(&self) -> Vec3 {
        self.center - Vec3::from(self.desc.size) * 0.5
    }

    pub fn max(&self) -> Vec3 {
        self.center + Vec3::from(self.desc.size) * 0.5
    }
}

/// A scene ready to trace.
#[derive(Debug, Clone)]
pub struct BakeScene {
    pub bvh: Bvh,
    pub materials: Vec<Material>,
    pub directional: Vec<DirectionalLight>,
    pub local: Vec<LocalLight>,
    pub sky: Sky,
}

impl BakeScene {
    /// Direct light from every light arriving at `position` on a surface facing `normal`, with
    /// shadow rays, in the renderer's units (multiply by albedo for outgoing radiance).
    pub fn direct_light(&self, position: Vec3, normal: Vec3) -> Vec3 {
        let mut light = Vec3::ZERO;
        for sun in &self.directional {
            let l = -sun.direction;
            let n_dot_l = normal.dot(l);
            if n_dot_l > 0.0 && !self.bvh.occluded(position, l, f32::INFINITY) {
                light += sun.radiance * n_dot_l;
            }
        }
        for local in &self.local {
            let to_light = local.position - position;
            let distance_squared = to_light.length_squared().max(1e-4);
            let range_squared = local.range * local.range;
            if distance_squared >= range_squared {
                continue;
            }
            let distance = distance_squared.sqrt();
            let l = to_light / distance;
            let n_dot_l = normal.dot(l);
            if n_dot_l <= 0.0 {
                continue;
            }
            let ratio = distance_squared / range_squared;
            let window = (1.0 - ratio * ratio).clamp(0.0, 1.0);
            let mut attenuation = window * window / distance_squared;
            if let Some((direction, scale, offset)) = local.cone {
                let cone = ((-l).dot(direction) * scale + offset).clamp(0.0, 1.0);
                attenuation *= cone * cone;
            }
            if attenuation > 0.0 && !self.bvh.occluded(position, l, distance) {
                light += local.color * attenuation * n_dot_l;
            }
        }
        light
    }
}

/// Just the scene's static triangles, for a bake that needs geometry and nothing else (the
/// sky-exposure map: it asks whether a ray reaches the sky, not what colour anything is).
/// Prefabs must already be resolved ([`SceneFile::resolve_prefabs`]).
pub fn gather_triangles(scene: &SceneFile, asset_root: &Path) -> Result<Vec<Triangle>, String> {
    let mut gathered = Gathered {
        models: load_models(scene, asset_root),
        ..Default::default()
    };
    for entity in &scene.entities {
        gathered.entity(entity, &Transform::default(), asset_root)?;
    }
    Ok(gathered.triangles)
}

/// An hour of a day, for a bake that places the sun itself rather than taking it from the
/// scene's transforms: the time-of-day keyframes of
/// [`LightProbesDesc::times`](ackee_scene::format::LightProbesDesc::times).
///
/// The place is part of it because an hour on its own says nothing about where the sun is:
/// nine in the morning is high summer sun in Nairobi and twilight in Tromsø.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SkyTime {
    /// Local solar time in hours, 0 at midnight and 12 at solar noon.
    pub hour: f32,
    /// Degrees north of the equator; negative is south.
    pub latitude: f32,
    /// Day of the year, 1 to 366.
    pub date: u32,
}

impl SkyTime {
    /// Where a scene with no `environment.weather` is: 45 degrees north, day 172.
    ///
    /// The June solstice at the middle latitude of the northern temperate zone -- the long
    /// bright day a scene lit for "a day" is usually lit for, and a date whose sun is high
    /// enough at noon and low enough at six that keyframes an hour apart actually differ.
    pub const DEFAULT_LATITUDE: f32 = 45.0;
    /// The day of the year [`Self::DEFAULT_LATITUDE`] goes with: the June solstice.
    pub const DEFAULT_DATE: u32 = 172;

    /// The hour at the scene's own latitude and date, or at the defaults above when the scene
    /// has no `environment.weather` section.
    pub fn from_scene(scene: &SceneFile, hour: f32) -> Self {
        let weather = scene.environment.weather.as_ref();
        Self {
            hour,
            latitude: weather.map_or(Self::DEFAULT_LATITUDE, |w| w.latitude),
            date: weather.map_or(Self::DEFAULT_DATE, |w| w.date),
        }
    }

    /// A unit vector from the ground towards the sun.
    pub fn sun(&self) -> Vec3 {
        ackee_scene::weather::sun_direction(self.hour, self.latitude, self.date)
    }

    /// A unit vector from the ground towards the moon.
    pub fn moon(&self) -> Vec3 {
        ackee_scene::weather::moon_direction(self.hour, self.latitude, self.date)
    }
}

/// Degrees above the horizon at which a sun or moon light reaches its full intensity.
///
/// A copy of `ackee_render::HORIZON_FADE_DEGREES`, because the baker cannot see the renderer
/// (it would drag wgpu into a CPU path tracer). `crates/ackee_engine/tests/probe_keyframes.rs`
/// holds the two to each other from the one crate that sees both.
pub const HORIZON_FADE_DEGREES: f32 = 4.0;

/// How much of a sun or moon light survives at this elevation: 0 at and below the horizon,
/// smoothly to 1 by [`HORIZON_FADE_DEGREES`] above it. `forward` is the direction the light
/// shines *along*, so the body it comes from is at `-forward`.
///
/// The same curve as `ackee_render::horizon_fade`, so a probe baked at seven in the evening is
/// lit by the sun the frame at seven in the evening draws with and not by a brighter one.
pub fn horizon_fade(forward: Vec3) -> f32 {
    let elevation = -forward.normalize_or_zero().y;
    let full = HORIZON_FADE_DEGREES.to_radians().sin();
    let t = (elevation / full).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Collects a scene's geometry, lights, sky and light probe volumes. Prefabs must already be
/// resolved ([`SceneFile::resolve_prefabs`]).
pub fn gather(
    scene: &SceneFile,
    asset_root: &Path,
) -> Result<(BakeScene, Vec<VolumeRequest>), String> {
    gather_at(scene, asset_root, None)
}

/// [`gather`], with the lights flagged `sun` and `moon` turned to where `time` puts their
/// bodies and faded out at the horizon, exactly as `ackee_engine::weather` turns them at run
/// time. `None` leaves every light where the scene's transforms put it.
///
/// Everything downstream follows from the light: the atmosphere takes its sun direction and
/// colour from the shadow-casting sun, and the hemisphere fallback takes its ambient from the
/// same light, so placing the sun here is the whole of what makes a keyframe an hour of the
/// day rather than a copy of noon.
pub fn gather_at(
    scene: &SceneFile,
    asset_root: &Path,
    time: Option<SkyTime>,
) -> Result<(BakeScene, Vec<VolumeRequest>), String> {
    let mut gathered = Gathered {
        models: load_models(scene, asset_root),
        time,
        ..Default::default()
    };
    for entity in &scene.entities {
        gathered.entity(entity, &Transform::default(), asset_root)?;
    }

    let environment = &scene.environment;
    // Which light the sky is built from: the one flagged `sun` when the clock is placing the
    // lights (the moon must not stand in for the sun in the atmosphere, however early in the
    // scene it was written), and otherwise the renderer's own choice, the first light with
    // shadows or else the first light at all.
    let main = gathered
        .sun_index
        .filter(|_| gathered.time.is_some())
        .and_then(|index| gathered.suns.get(index))
        .or_else(|| gathered.suns.iter().find(|(_, shadows)| *shadows))
        .or(gathered.suns.first());
    // A procedural sky wins over a cube map: a scene that has both is one that was given an
    // atmosphere and kept its old skybox, and the atmosphere is the one the renderer draws.
    let atmosphere = scene
        .entities
        .iter()
        .find_map(|entity| entity.sky_atmosphere.as_ref());
    let sky = match (&environment.skybox, atmosphere) {
        (_, Some(sky)) => {
            let (direction, colour) = main.map_or((Vec3::Y, Vec3::ONE), |((sun, _), _)| {
                (-sun.direction, sun.radiance)
            });
            Sky::Atmosphere {
                air: Box::new(ackee_asset::atmosphere::Atmosphere {
                    rayleigh_scattering: sky.rayleigh,
                    rayleigh_height: sky.rayleigh_height,
                    mie_scattering: sky.mie,
                    mie_absorption: sky.mie_absorption,
                    mie_height: sky.mie_height,
                    mie_anisotropy: sky.mie_anisotropy,
                    ozone_absorption: sky.ozone,
                    ozone_centre: sky.ozone_centre,
                    ozone_width: sky.ozone_width,
                    ground_albedo: sky.ground_albedo,
                    planet_radius: sky.planet_radius,
                    atmosphere_height: sky.atmosphere_height,
                }),
                altitude_km: sky.altitude,
                sun: direction.normalize_or(Vec3::Y),
                sun_colour: colour,
            }
        }
        (Some(skybox), None) => {
            let sky = ackee_asset::load_sky(asset_root.join(skybox)).map_err(|e| e.to_string())?;
            let tint = sky.tint;
            let loaded = sky.environment;
            // A blurred mip: probes keep only low frequencies, and it needs fewer samples.
            let mip = loaded.specular.len().saturating_sub(1).min(2);
            let mut cube = loaded
                .specular
                .into_iter()
                .nth(mip)
                .unwrap_or(loaded.skybox);
            // A sky asset's tint is the renderer's (Phase 50a), so the bake applies it too.
            if tint != [1.0; 3] {
                for texel in &mut cube.texels {
                    for (c, t) in texel.iter_mut().zip(tint) {
                        *c *= t;
                    }
                }
            }
            Sky::Environment(cube, environment.sky_intensity)
        }
        // The main light gives the ambient light.
        (None, None) => main.map_or(Sky::None, |(sun, _)| Sky::Hemisphere(sun.1)),
    };
    let scene = BakeScene {
        bvh: Bvh::new(gathered.triangles),
        materials: gathered.materials,
        directional: gathered.suns.iter().map(|(sun, _)| sun.0).collect(),
        local: gathered.local,
        sky,
    };
    Ok((scene, gathered.volumes))
}

/// What the bake reads of a model: its first primitive's mesh and material, or `None` for one
/// with no primitives.
type BakedModel = Option<(MeshData, ackee_asset::MaterialData)>;

/// Every model the scene names, once each and on the workers, without the images it keeps in
/// files of their own: the bake reads a material's factors and no texture, and decoding a
/// scene's sheets again for every entity that wears them took minutes.
fn load_models(
    scene: &SceneFile,
    asset_root: &Path,
) -> std::collections::HashMap<String, Result<BakedModel, String>> {
    let mut names = std::collections::BTreeSet::new();
    for entity in &scene.entities {
        entity.visit(&mut |e| {
            if let Some(MeshDesc::Gltf(path) | MeshDesc::Virtual(path)) = &e.mesh {
                names.insert(path.clone());
            }
        });
    }
    ackee_core::tasks::par_map(names.into_iter().collect(), |name| {
        let model = ackee_asset::load_gltf_deferred(asset_root.join(&name))
            .map_err(|e| e.to_string())
            .map(|(mut model, _)| {
                if model.primitives.is_empty() {
                    return None;
                }
                let primitive = model.primitives.swap_remove(0);
                let material = primitive
                    .material
                    .and_then(|i| model.materials.get(i).cloned());
                Some((primitive.mesh, material.unwrap_or_default()))
            });
        (name, model)
    })
    .into_iter()
    .collect()
}

#[derive(Default)]
struct Gathered {
    models: std::collections::HashMap<String, Result<BakedModel, String>>,
    triangles: Vec<Triangle>,
    materials: Vec<Material>,
    /// (light, ambient) and whether it has shadows.
    suns: Vec<((DirectionalLight, Vec3), bool)>,
    local: Vec<LocalLight>,
    volumes: Vec<VolumeRequest>,
    /// The hour the lights flagged `sun` and `moon` are placed at, if any.
    time: Option<SkyTime>,
    /// Where in `suns` the first light flagged `sun` is.
    sun_index: Option<usize>,
}

impl Gathered {
    fn entity(
        &mut self,
        desc: &EntityDesc,
        parent: &Transform,
        asset_root: &Path,
    ) -> Result<(), String> {
        let transform = parent.mul_transform(&desc.transform.to_transform());
        if let Some(mesh) = &desc.mesh {
            self.mesh(mesh, desc.material.as_ref(), &transform, asset_root)?;
        }
        if let Some(light) = &desc.directional_light {
            // A keyframe bake places the two flagged lights itself and fades them at the
            // horizon; every other light, and every light in an ordinary bake, shines along
            // the entity's forward at the intensity the scene wrote.
            let body = self.time.filter(|_| light.sun || light.moon);
            let direction = match body {
                Some(time) if light.sun => -time.sun(),
                Some(time) => -time.moon(),
                None => transform.forward(),
            };
            let fade = if body.is_some() {
                horizon_fade(direction)
            } else {
                1.0
            };
            let sun = DirectionalLight {
                direction,
                radiance: Vec3::from(light.color) * light.intensity * fade,
            };
            if light.sun && self.sun_index.is_none() {
                self.sun_index = Some(self.suns.len());
            }
            self.suns
                .push(((sun, Vec3::from(light.ambient) * fade), light.shadows));
        }
        if let Some(light) = &desc.point_light {
            self.local.push(LocalLight {
                position: transform.translation,
                color: Vec3::from(light.color) * (light.intensity / (4.0 * PI) / 1000.0),
                range: light.range.max(1e-3),
                cone: None,
            });
        }
        if let Some(light) = &desc.spot_light {
            let outer = light.outer_degrees.to_radians().clamp(1e-3, PI / 2.0);
            let inner = light.inner_degrees.to_radians().clamp(0.0, outer);
            let scale = 1.0 / (inner.cos() - outer.cos()).max(1e-4);
            self.local.push(LocalLight {
                position: transform.translation,
                color: Vec3::from(light.color) * (light.intensity / 1000.0),
                range: light.range.max(1e-3),
                cone: Some((transform.forward(), scale, -outer.cos() * scale)),
            });
        }
        if let Some(probes) = &desc.light_probes {
            self.volumes.push(VolumeRequest {
                name: desc.name.clone(),
                center: transform.translation,
                desc: probes.clone(),
            });
        }
        for child in &desc.children {
            self.entity(child, &transform, asset_root)?;
        }
        Ok(())
    }

    fn mesh(
        &mut self,
        mesh: &MeshDesc,
        material: Option<&MaterialDesc>,
        transform: &Transform,
        asset_root: &Path,
    ) -> Result<(), String> {
        // The same mesh and material choice as the game's scene loading.
        let (data, model_material) = match mesh {
            MeshDesc::Cube => (MeshData::cube(1.0), None),
            MeshDesc::Sphere => (MeshData::sphere(0.5, 32, 16), None),
            MeshDesc::Plane { uv_repeat } => (MeshData::plane(1.0, *uv_repeat), None),
            MeshDesc::Capsule {
                radius,
                half_height,
            } => (MeshData::capsule(*radius, *half_height, 24, 8), None),
            MeshDesc::Gltf(path) | MeshDesc::Virtual(path) => {
                let model = self
                    .models
                    .get(path)
                    .ok_or_else(|| format!("`{path}` was not loaded"))?;
                match model.as_ref().map_err(String::clone)? {
                    Some((mesh, material)) => (mesh.clone(), Some(material.clone())),
                    None => return Ok(()),
                }
            }
        };
        let file = material
            .and_then(|m| m.asset.as_deref())
            .map(|file| MaterialDesc::load(&asset_root.join(file)).map_err(|e| e.to_string()))
            .transpose()?;
        let surface = match (file.as_ref().or(material), model_material) {
            (Some(desc), _) => {
                let [r, g, b, _] = desc.base_color;
                match desc.template {
                    // The two shells around an eye are alpha blended and, like every other
                    // transparent surface, are not in the bake at all.
                    MaterialTemplate::Transparent
                    | MaterialTemplate::Tearline
                    | MaterialTemplate::EyeOcclusion => return Ok(()),
                    MaterialTemplate::Unlit => Material {
                        albedo: Vec3::ZERO,
                        emissive: Vec3::new(r, g, b),
                        double_sided: desc.double_sided,
                    },
                    // A face bounces light as an opaque surface of its own base colour: the
                    // bake has no scattering and does not need one to say how much light a
                    // cheek throws at a wall.
                    MaterialTemplate::Lit
                    | MaterialTemplate::Masked
                    | MaterialTemplate::Skin
                    | MaterialTemplate::Eye
                    | MaterialTemplate::Teeth => Material {
                        albedo: Vec3::new(r, g, b),
                        emissive: Vec3::from(desc.emissive),
                        double_sided: desc.double_sided,
                    },
                }
            }
            (None, Some(gltf)) => {
                if gltf.alpha_mode == AlphaMode::Blend {
                    return Ok(());
                }
                let [r, g, b, _] = gltf.base_color_factor;
                if gltf.unlit && gltf.alpha_mode == AlphaMode::Opaque {
                    // Drawn with the unlit template, as the engine draws it: its colour is
                    // light it gives, not light it bounces.
                    Material {
                        albedo: Vec3::ZERO,
                        emissive: Vec3::new(r, g, b),
                        double_sided: gltf.double_sided,
                    }
                } else {
                    Material {
                        albedo: Vec3::new(r, g, b),
                        emissive: Vec3::from(gltf.emissive_factor),
                        double_sided: gltf.double_sided,
                    }
                }
            }
            (None, None) => {
                let desc = MaterialDesc::default();
                let [r, g, b, _] = desc.base_color;
                Material {
                    albedo: Vec3::new(r, g, b),
                    emissive: Vec3::ZERO,
                    double_sided: false,
                }
            }
        };
        let material = self.materials.len() as u32;
        self.materials.push(surface);

        let matrix = transform.matrix();
        // A mirroring transform turns front faces around.
        let mirrored = matrix.determinant() < 0.0;
        let positions: Vec<Vec3> = data
            .positions
            .iter()
            .map(|p| matrix.transform_point3(Vec3::from(*p)))
            .collect();
        for triangle in data.indices.as_chunks::<3>().0 {
            let [a, b, c] = [0, 1, 2].map(|i| positions[triangle[i] as usize]);
            let (b, c) = if mirrored { (c, b) } else { (b, c) };
            self.triangles.push(Triangle { a, b, c, material });
        }
        Ok(())
    }
}
