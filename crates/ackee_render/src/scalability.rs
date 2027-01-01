//! Scalability settings: what a game's graphics presets turn down so one game runs on a 4 GB
//! card at Low and a 12 GB one at Ultra ([ADR 0071](../../../docs/adr/0071-scalability-settings.md)).
//!
//! Every setting's default is what the renderer did before it had the setting -- the assets as
//! authored, every level resident, the authored switch and cull distances, every foliage
//! instance, the scene's shadows, the tier's light list and every fog shaft -- so a game that
//! never touches them draws what it drew, byte for byte. Gameplay reaches them by name
//! (`ctx.set_graphics("lod_bias", 1.5)`), through `ackee_script_host`'s named graphics settings.
//!
//! Two of them take hold at the next scene load, because they decide what is uploaded:
//! `texture_quality` (the largest size a material texture is uploaded at) and `mesh_quality`
//! (whether a model's finest level is loaded at all, which `ackee_engine` decides as it loads
//! the model). The rest are read every frame.

use crate::shadows::ShadowSettings;

/// The renderer's scalability settings ([`crate::Renderer::set_scalability`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Scalability {
    /// The largest size a material texture is uploaded at: 0 as authored, 1 at most 2048, 2 at
    /// most 1024, 3 at most 512 texels a side. A cooked texture drops its top mip levels; an
    /// image is halved until it fits. Sprites and the UI are left alone. Textures uploaded
    /// after the change take it, which in a game is the next scene load.
    pub texture_quality: u32,
    /// Which levels of a model are resident: 0 all of them; 1 a model whose finest level is
    /// over [`HEAVY_MESH_TRIANGLES`] triangles loads from its next level instead; 2 every model
    /// with levels loads from its second. Read by the engine as it loads a model.
    pub mesh_quality: u32,
    /// A multiplier on every mesh's and foliage layer's level-of-detail switch distances:
    /// above 1 keeps the finer levels further out, below 1 brings the coarser ones nearer.
    pub lod_bias: f32,
    /// The share of every foliage layer's instances drawn, 0 to 1. Which ones is a stable hash
    /// of where each stands, so a thinned meadow does not shimmer as the camera moves.
    pub foliage_density: f32,
    /// A multiplier on every foliage layer's cull distance.
    pub foliage_distance: f32,
    /// The cascades' and the shadowed local lights' map size, 0 for the scene's own (else
    /// rounded to a multiple of 256, 256 to 4096).
    pub shadow_resolution: u32,
    /// How far the cascades reach, in metres, 0 for the scene's own.
    pub shadow_distance: f32,
    /// How many cascades, 0 for the scene's own (else 1 to the tier's).
    pub shadow_cascades: u32,
    /// The most local lights listed in a view, nearest first, after the frustum. Never more
    /// than the tier's own budget, which is also the default.
    pub light_budget: u32,
    /// How small a local light may get on the screen before it is left out: its reach as a share
    /// of half the view's height, 0 to 1. It fades from one and a half times that size down. 0
    /// (the default) draws every light whatever its size.
    pub light_fade: f32,
    /// The most spot lights given a fog shaft, brightest first (the camera's own lamp always
    /// first). The default is every one the renderer can draw.
    pub fog_beams: u32,
    /// How the main light's shadow is filtered: 0 the scene's own; 1 no soft shadows (the
    /// 3x3 filter, the blocker search and its wide kernel left out); 2 that and no contact
    /// shadows either. A preset's way down from a soft shadow's forty taps a pixel.
    pub shadow_filter: u32,
    /// The memory streamed material textures may take on the GPU, in MiB; 0 (the default)
    /// streams nothing and uploads every level, as the renderer always did (Phase 28i,
    /// ADR 0068). Turning it on or off takes hold at the next scene load, which is when
    /// textures are uploaded; a new budget over one that was already on applies at once.
    pub texture_budget_mb: u32,
    /// The share of every emitter's live particles drawn, 0 to 1. Which ones is a stable hash
    /// of each particle's number in its emitter, so a particle is drawn for the whole of its
    /// life or not at all. Every particle is still simulated: reports, replays and what
    /// gameplay reads of an emitter are the same at every density. An emitter marked
    /// `keep_density`, and one whose particles collide with the depth buffer, are left whole.
    pub particle_density: f32,
}

/// What a texture group (Phase 75c, `[texture_groups]` in `ackee.toml`) asks of one material
/// texture's upload under the current preset ([`crate::Renderer::upload_texture_data_in_group`]).
/// The default is an ungrouped texture's: exactly what an upload did before groups.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TextureGroupLimits {
    /// The largest side, replacing `texture_quality`'s own limit (larger or smaller); `None`
    /// keeps it. The device's limit always holds.
    pub max_size: Option<u32>,
    /// How many more top levels to leave out once the size limit is met.
    pub lod_bias: u32,
    /// The texture streamer's weight for the texture against an ungrouped one's 1.
    pub priority: f32,
}

impl Default for TextureGroupLimits {
    fn default() -> Self {
        Self {
            max_size: None,
            lod_bias: 0,
            priority: 1.0,
        }
    }
}

impl TextureGroupLimits {
    /// The streamer's integer weight: sixteenths of the priority, at least one.
    pub(crate) fn stream_weight(&self) -> u32 {
        match self.priority.is_finite() && self.priority > 0.0 {
            true => ((self.priority * 16.0).round() as u32).clamp(1, 1 << 16),
            false => 16,
        }
    }
}

/// The largest `texture_budget_mb`: a terabyte, which is no budget at all.
pub const MAX_TEXTURE_BUDGET_MB: u32 = 1 << 20;

/// A finest level heavier than this many triangles is not loaded at `mesh_quality` 1.
pub const HEAVY_MESH_TRIANGLES: usize = 100_000;

/// The most `light_budget` and `fog_beams` can say: what the Full tier draws.
pub const MAX_BUDGET: u32 = crate::clustered::FULL_LIGHTS as u32;

impl Default for Scalability {
    fn default() -> Self {
        Self {
            texture_quality: 0,
            mesh_quality: 0,
            lod_bias: 1.0,
            foliage_density: 1.0,
            foliage_distance: 1.0,
            shadow_resolution: 0,
            shadow_distance: 0.0,
            shadow_cascades: 0,
            light_budget: MAX_BUDGET,
            light_fade: 0.0,
            fog_beams: MAX_BUDGET,
            shadow_filter: 0,
            texture_budget_mb: 0,
            particle_density: 1.0,
        }
    }
}

impl Scalability {
    /// The same settings with every value in its range: a NaN or a negative number is taken
    /// as the default, and each is clamped to what it can mean.
    pub fn sanitized(self) -> Self {
        let plain = Self::default();
        let positive = |value: f32, default: f32| match value.is_finite() && value > 0.0 {
            true => value,
            false => default,
        };
        Self {
            texture_quality: self.texture_quality.min(3),
            mesh_quality: self.mesh_quality.min(2),
            lod_bias: positive(self.lod_bias, plain.lod_bias).clamp(0.05, 20.0),
            foliage_density: match self.foliage_density.is_finite() {
                true => self.foliage_density.clamp(0.0, 1.0),
                false => plain.foliage_density,
            },
            foliage_distance: positive(self.foliage_distance, plain.foliage_distance)
                .clamp(0.05, 20.0),
            shadow_resolution: match self.shadow_resolution {
                0 => 0,
                size => size.clamp(256, 4096).div_ceil(256) * 256,
            },
            shadow_distance: match self.shadow_distance.is_finite() {
                true => self.shadow_distance.max(0.0),
                false => 0.0,
            },
            shadow_cascades: self.shadow_cascades.min(8),
            light_budget: self.light_budget.min(MAX_BUDGET),
            light_fade: match self.light_fade.is_finite() {
                true => self.light_fade.clamp(0.0, 1.0),
                false => plain.light_fade,
            },
            fog_beams: self.fog_beams.min(MAX_BUDGET),
            shadow_filter: self.shadow_filter.min(2),
            texture_budget_mb: self.texture_budget_mb.min(MAX_TEXTURE_BUDGET_MB),
            particle_density: match self.particle_density.is_finite() {
                true => self.particle_density.clamp(0.0, 1.0),
                false => plain.particle_density,
            },
        }
    }

    /// What is left of a local light whose reach covers `size` of half the view's height: all of
    /// it down to one and a half times [`Scalability::light_fade`], and nothing at that.
    pub fn light_share(&self, size: f32) -> f32 {
        match self.light_fade > 0.0 {
            true => ((size / self.light_fade - 1.0) * 2.0).clamp(0.0, 1.0),
            false => 1.0,
        }
    }

    /// A foliage layer's cull distance under the distance multiplier.
    pub fn cull_distance(&self, distance: f32) -> f32 {
        match self.foliage_distance == 1.0 {
            true => distance,
            false => distance * self.foliage_distance,
        }
    }

    /// The largest size a material texture may be uploaded at, `None` for no cap.
    pub fn max_texture_size(&self) -> Option<u32> {
        match self.texture_quality {
            0 => None,
            1 => Some(2048),
            2 => Some(1024),
            _ => Some(512),
        }
    }

    /// The scene's shadow settings with these overrides laid over them.
    pub fn shadows(&self, scene: ShadowSettings) -> ShadowSettings {
        ShadowSettings {
            resolution: match self.shadow_resolution {
                0 => scene.resolution,
                size => size,
            },
            distance: match self.shadow_distance > 0.0 {
                true => self.shadow_distance,
                false => scene.distance,
            },
            cascades: match self.shadow_cascades {
                0 => scene.cascades,
                count => count,
            },
            soft: scene.soft && self.shadow_filter == 0,
            contact: scene.contact && self.shadow_filter < 2,
        }
    }

    /// A mesh's size on screen as its levels of detail are chosen by: the measured size times
    /// the bias, which is the switch distances times the bias said the other way round.
    pub fn biased_screen_size(&self, size: f32) -> f32 {
        match self.lod_bias == 1.0 {
            true => size,
            false => size * self.lod_bias,
        }
    }

    /// A level-of-detail switch distance under the bias. The "no further level" sentinel
    /// (`f32::MAX`) stays what it is.
    pub fn switch_distance(&self, distance: f32) -> f32 {
        match distance >= f32::MAX || self.lod_bias == 1.0 {
            true => distance,
            false => distance * self.lod_bias,
        }
    }

    /// Whether a foliage instance standing at `position` is one of the share drawn.
    pub fn keeps_foliage(&self, position: [f32; 3]) -> bool {
        self.foliage_density >= 1.0 || instance_rank(position) < self.foliage_density
    }

    /// Whether the particle numbered `id` in its emitter is one of the share drawn.
    pub fn keeps_particle(&self, id: u32) -> bool {
        self.particle_density >= 1.0 || particle_rank(id) < self.particle_density
    }
}

/// Where in `[0, 1)` an instance falls in its layer's order of thinning: a hash of where it
/// stands, the same every frame and on every machine.
pub fn instance_rank(position: [f32; 3]) -> f32 {
    let mut hash = 0x9e37_79b9_7f4a_7c15u64;
    for value in position {
        hash ^= u64::from(value.to_bits());
        hash = hash.wrapping_mul(0xbf58_476d_1ce4_e5b9);
        hash ^= hash >> 31;
    }
    hash = hash.wrapping_mul(0x94d0_49bb_1331_11eb);
    hash ^= hash >> 29;
    (hash >> 40) as f32 / (1u64 << 24) as f32
}

/// Where in `[0, 1)` a particle falls in its emitter's order of thinning: a hash of its number
/// in the emitter, so it holds for the particle's whole life, and neighbours in birth order
/// fall far apart (a burst of sixteen thinned to half keeps about eight, not the first eight).
pub fn particle_rank(id: u32) -> f32 {
    let mut hash = u64::from(id).wrapping_add(0x9e37_79b9_7f4a_7c15);
    hash = (hash ^ (hash >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    hash = (hash ^ (hash >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    hash ^= hash >> 31;
    (hash >> 40) as f32 / (1u64 << 24) as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_defaults_change_nothing() {
        let plain = Scalability::default();
        let scene = ShadowSettings {
            distance: 120.0,
            cascades: 3,
            resolution: 3072,
            ..Default::default()
        };
        assert_eq!(plain.shadows(scene), scene);
        assert_eq!(plain.max_texture_size(), None);
        assert_eq!(plain.switch_distance(37.5), 37.5);
        assert!(plain.keeps_foliage([1.0, 2.0, 3.0]));
        assert!((0..1_000).all(|id| plain.keeps_particle(id)));
        assert_eq!(plain.sanitized(), plain);
    }

    #[test]
    fn the_shadow_filter_takes_the_soft_shadow_and_then_the_contact_shadow_away() {
        let scene = ShadowSettings {
            soft: true,
            contact: true,
            ..Default::default()
        };
        let filter = |shadow_filter| Scalability {
            shadow_filter,
            ..Default::default()
        };
        assert_eq!(filter(0).shadows(scene), scene, "the scene's own");
        let one = filter(1).shadows(scene);
        assert!(!one.soft && one.contact);
        let two = filter(2).shadows(scene);
        assert!(!two.soft && !two.contact);
        // Nothing is turned on that the scene left off.
        let plain = ShadowSettings::default();
        assert_eq!(filter(0).shadows(plain), plain);
        assert_eq!(filter(7).sanitized().shadow_filter, 2);
    }

    #[test]
    fn a_density_keeps_about_its_share_and_always_the_same_ones() {
        let half = Scalability {
            foliage_density: 0.4,
            ..Default::default()
        };
        let positions: Vec<[f32; 3]> = (0..10_000)
            .map(|i| [(i % 100) as f32 * 0.7, 0.0, (i / 100) as f32 * 0.9])
            .collect();
        let kept = positions.iter().filter(|p| half.keeps_foliage(**p)).count();
        assert!((3_700..4_300).contains(&kept), "{kept} of 10000 at 0.4");
        // Thinner keeps a subset of thicker: a preset change thins rather than reshuffles.
        let quarter = Scalability {
            foliage_density: 0.25,
            ..half
        };
        assert!(
            positions
                .iter()
                .filter(|p| quarter.keeps_foliage(**p))
                .all(|p| half.keeps_foliage(*p))
        );
    }

    #[test]
    fn a_particle_density_keeps_about_its_share_and_always_the_same_particles() {
        let at = |particle_density| Scalability {
            particle_density,
            ..Default::default()
        };
        let half = at(0.5);
        let kept = (0..10_000).filter(|id| half.keeps_particle(*id)).count();
        assert!((4_700..5_300).contains(&kept), "{kept} of 10000 at 0.5");
        // A small burst is thinned too, not kept whole or dropped whole.
        let burst = (0..16).filter(|id| half.keeps_particle(*id)).count();
        assert!((4..=12).contains(&burst), "{burst} of 16 at 0.5");
        // Thinner keeps a subset of thicker, and nothing at all is drawn at zero.
        let quarter = at(0.25);
        assert!(
            (0..10_000)
                .filter(|id| quarter.keeps_particle(*id))
                .all(|id| half.keeps_particle(id))
        );
        assert!((0..10_000).all(|id| !at(0.0).keeps_particle(id)));
        assert_eq!(at(f32::NAN).sanitized().particle_density, 1.0);
        assert_eq!(at(3.0).sanitized().particle_density, 1.0);
        assert_eq!(at(-1.0).sanitized().particle_density, 0.0);
    }

    #[test]
    fn overrides_lie_over_the_scene_and_values_are_kept_in_range() {
        let low = Scalability {
            texture_quality: 9,
            shadow_resolution: 1000,
            shadow_distance: 50.0,
            shadow_cascades: 2,
            lod_bias: f32::NAN,
            foliage_density: 2.0,
            light_budget: 1_000_000,
            ..Default::default()
        }
        .sanitized();
        assert_eq!(low.texture_quality, 3);
        assert_eq!(low.max_texture_size(), Some(512));
        assert_eq!(low.shadow_resolution, 1024);
        assert_eq!(low.lod_bias, 1.0);
        assert_eq!(low.foliage_density, 1.0);
        assert_eq!(low.light_budget, MAX_BUDGET);
        let shadows = low.shadows(ShadowSettings::default());
        assert_eq!(
            (shadows.resolution, shadows.distance, shadows.cascades),
            (1024, 50.0, 2)
        );
        assert_eq!(low.switch_distance(f32::MAX), f32::MAX);
    }
}
