//! Mobile presets and device profiles (Phase 100A9).
//!
//! A phone or tablet runs one of three presets, Mobile Low, Mid and High, each a full set of
//! [`Scalability`] values (ADR 0071) and the tier and features it draws with. Which one a
//! device starts on comes from a data table, `devices.ron`, as Unreal's DeviceProfiles do:
//! rules that match the GPU's name and the device's memory, first match wins, and a game can
//! put rules of its own in front ([`DeviceTable::with_overrides`]).
//!
//! **Every feature states its mobile behaviour** ([`MobileSettings`]): forward lighting only;
//! DDGI and voxel GI off, baked GI instead; virtual geometry only on High; no ray tracing;
//! smaller shadow maps and fewer cascades; fewer 2D lights. GLES 3 phones run the Downlevel
//! tier, Vulkan phones and Apple GPUs the Full tier.

use serde::Deserialize;

use crate::Scalability;

/// The renderer tier a device draws with.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub enum MobileTier {
    /// Vulkan phones and every Apple GPU (Metal).
    Full,
    /// GLES 3 phones.
    Downlevel,
}

/// A mobile scalability preset.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Deserialize)]
pub enum MobilePreset {
    Low,
    Mid,
    High,
}

/// What a preset draws with: the scalability values and each feature's mobile behaviour.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MobileSettings {
    pub scalability: Scalability,
    /// The tier the preset is written for; a Downlevel device runs Downlevel whatever its
    /// preset says.
    pub tier: MobileTier,
    /// The share of the window's size the scene is drawn at before it is scaled up.
    pub render_scale: f32,
    /// The most pixels the scene is drawn at, whatever the screen has: a 13-inch iPad's has
    /// twice a phone's, which no share of it accounts for ([`Self::scale_for`]).
    pub max_pixels: u32,
    /// The frame rate the preset is measured at (Phase 100A12 paces to it).
    pub target_fps: u32,
    /// Lighting is forward only on every mobile preset: the deferred pipeline's G-buffer costs
    /// a tile GPU its memory bandwidth.
    pub deferred: bool,
    /// DDGI and voxel GI are off on mobile; scenes light from their baked GI.
    pub dynamic_gi: bool,
    /// Motion blur is off on mobile: its passes read the whole screen several times over.
    pub motion_blur: bool,
    /// Ray tracing (reflections, shadows, the ray scene) is off on mobile.
    pub ray_tracing: bool,
    /// Virtual geometry draws only on High, where Apple's M-class and recent Vulkan GPUs have
    /// the bandwidth; below it, meshes draw from their levels of detail.
    pub virtual_geometry: bool,
    /// The most 2D lights a view lists.
    pub lights_2d: u32,
}

impl MobilePreset {
    pub const ALL: [Self; 3] = [Self::Low, Self::Mid, Self::High];

    /// The name a menu and `ackee.toml` use.
    pub fn name(self) -> &'static str {
        match self {
            Self::Low => "mobile_low",
            Self::Mid => "mobile_mid",
            Self::High => "mobile_high",
        }
    }

    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|preset| preset.name() == name)
    }

    /// The preset's settings.
    pub fn settings(self) -> MobileSettings {
        let (scalability, tier, render_scale, target_fps, virtual_geometry, lights_2d) = match self
        {
            Self::Low => (
                Scalability {
                    texture_quality: 2, // 1024
                    mesh_quality: 2,
                    lod_bias: 0.5,
                    foliage_density: 0.35,
                    foliage_distance: 0.5,
                    shadow_resolution: 512,
                    shadow_distance: 30.0,
                    shadow_cascades: 1,
                    light_budget: 32,
                    fog_beams: 0,
                    shadow_filter: 2,
                    texture_budget_mb: 384,
                    particle_density: 0.35,
                    terrain_detail: crate::scalability::TERRAIN_DETAIL,
                },
                MobileTier::Downlevel,
                0.75,
                60,
                false,
                8,
            ),
            Self::Mid => (
                Scalability {
                    texture_quality: 1, // 2048
                    mesh_quality: 1,
                    lod_bias: 0.75,
                    foliage_density: 0.6,
                    foliage_distance: 0.75,
                    shadow_resolution: 1024,
                    shadow_distance: 50.0,
                    shadow_cascades: 2,
                    light_budget: 64,
                    fog_beams: 2,
                    shadow_filter: 1,
                    texture_budget_mb: 768,
                    particle_density: 0.6,
                    terrain_detail: crate::scalability::TERRAIN_DETAIL,
                },
                MobileTier::Full,
                0.85,
                60,
                false,
                16,
            ),
            Self::High => (
                Scalability {
                    texture_quality: 1,
                    mesh_quality: 0,
                    lod_bias: 1.0,
                    foliage_density: 0.85,
                    foliage_distance: 1.0,
                    shadow_resolution: 2048,
                    shadow_distance: 80.0,
                    shadow_cascades: 3,
                    light_budget: 128,
                    fog_beams: 4,
                    shadow_filter: 1,
                    texture_budget_mb: 1536,
                    particle_density: 1.0,
                    terrain_detail: crate::scalability::TERRAIN_DETAIL,
                },
                MobileTier::Full,
                1.0,
                30,
                true,
                32,
            ),
        };
        MobileSettings {
            scalability,
            tier,
            render_scale,
            max_pixels: match self {
                Self::Low => 1_700_000,
                Self::Mid => 2_200_000,
                Self::High => 2_400_000,
            },
            target_fps,
            deferred: false,
            dynamic_gi: false,
            motion_blur: false,
            ray_tracing: false,
            virtual_geometry,
            lights_2d,
        }
    }
}

impl MobileSettings {
    /// The share of a window of `size` the scene is drawn at: [`Self::render_scale`], or less
    /// where that is more than [`Self::max_pixels`].
    pub fn scale_for(&self, size: (u32, u32)) -> f32 {
        let pixels = (f64::from(size.0) * f64::from(size.1)).max(1.0);
        let most = (f64::from(self.max_pixels) / pixels).sqrt() as f32;
        self.render_scale.min(most)
    }
}

/// One rule of the device table.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct DeviceRule {
    /// Matched against the GPU's name, case ignored, anywhere in it: "Apple M", "Adreno (TM) 7",
    /// "Mali-G7", "Xclipse".
    pub gpu: String,
    /// The least memory, in GiB, the device must have for the rule to match.
    #[serde(default)]
    pub min_memory_gb: f32,
    pub preset: MobilePreset,
    pub tier: MobileTier,
}

/// `devices.ron`: the rules, first match wins, and what a device no rule matches gets.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct DeviceTable {
    pub rules: Vec<DeviceRule>,
    pub fallback: MobilePreset,
    pub fallback_tier: MobileTier,
}

/// The device a profile is chosen for.
#[derive(Debug, Clone, PartialEq)]
pub struct DeviceInfo {
    /// The adapter's name as wgpu reports it ("Apple A15 GPU", "Adreno (TM) 740").
    pub gpu: String,
    pub memory_gb: f32,
    /// Whether the device has Vulkan or Metal; a GLES-only device runs Downlevel whatever its
    /// rule says.
    pub full_tier_api: bool,
}

/// The table the engine ships, `content/devices.ron`.
pub const ENGINE_DEVICES: &str = include_str!("../../../content/devices.ron");

impl DeviceTable {
    pub fn parse(text: &str) -> Result<Self, String> {
        ron::from_str(text).map_err(|e| format!("devices.ron: {e}"))
    }

    /// The engine's own table.
    pub fn engine() -> Self {
        Self::parse(ENGINE_DEVICES).expect("the engine's devices.ron parses")
    }

    /// The engine's table with a game's rules in front, so a game's rule wins where both
    /// match; the game's fallback replaces the engine's.
    pub fn with_overrides(mut self, game: Self) -> Self {
        let mut rules = game.rules;
        rules.append(&mut self.rules);
        Self {
            rules,
            fallback: game.fallback,
            fallback_tier: game.fallback_tier,
        }
    }

    /// The preset and tier `device` starts on.
    pub fn choose(&self, device: &DeviceInfo) -> (MobilePreset, MobileTier) {
        let gpu = device.gpu.to_ascii_lowercase();
        let (preset, tier) = self
            .rules
            .iter()
            .find(|rule| {
                gpu.contains(&rule.gpu.to_ascii_lowercase())
                    && device.memory_gb + 0.01 >= rule.min_memory_gb
            })
            .map_or((self.fallback, self.fallback_tier), |rule| {
                (rule.preset, rule.tier)
            });
        if device.full_tier_api {
            (preset, tier)
        } else {
            (preset.min(MobilePreset::Low), MobileTier::Downlevel)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The recorded table of each preset's settings: a change to a preset is a change here.
    #[test]
    fn a_big_screen_is_drawn_at_no_more_than_the_presets_pixels() {
        let mid = MobilePreset::Mid.settings();
        // An iPhone 14's screen is within it, at the preset's own share.
        assert_eq!(mid.scale_for((1170, 2532)), mid.render_scale);
        // A 12.9-inch iPad Pro's is not.
        let high = MobilePreset::High.settings();
        let scale = high.scale_for((2732, 2048));
        let drawn = (2732.0 * scale) * (2048.0 * scale);
        assert!(
            (drawn / high.max_pixels as f32 - 1.0).abs() < 0.01,
            "{drawn}"
        );
    }

    #[test]
    fn each_preset_has_its_recorded_settings() {
        let table: Vec<_> = MobilePreset::ALL
            .iter()
            .map(|preset| {
                let s = preset.settings();
                let v = s.scalability;
                format!(
                    "{} {:?} scale {} {} fps | tex {} mesh {} lod {} foliage {}/{} shadow {} {}m x{} \
                     filter {} lights {} beams {} particles {} budget {} MB | vg {} 2d {}",
                    preset.name(),
                    s.tier,
                    s.render_scale,
                    s.target_fps,
                    v.texture_quality,
                    v.mesh_quality,
                    v.lod_bias,
                    v.foliage_density,
                    v.foliage_distance,
                    v.shadow_resolution,
                    v.shadow_distance,
                    v.shadow_cascades,
                    v.shadow_filter,
                    v.light_budget,
                    v.fog_beams,
                    v.particle_density,
                    v.texture_budget_mb,
                    s.virtual_geometry,
                    s.lights_2d,
                )
            })
            .collect();
        assert_eq!(
            table,
            [
                "mobile_low Downlevel scale 0.75 60 fps | tex 2 mesh 2 lod 0.5 foliage 0.35/0.5 \
                 shadow 512 30m x1 filter 2 lights 32 beams 0 particles 0.35 budget 384 MB | vg false 2d 8",
                "mobile_mid Full scale 0.85 60 fps | tex 1 mesh 1 lod 0.75 foliage 0.6/0.75 \
                 shadow 1024 50m x2 filter 1 lights 64 beams 2 particles 0.6 budget 768 MB | vg false 2d 16",
                "mobile_high Full scale 1 30 fps | tex 1 mesh 0 lod 1 foliage 0.85/1 \
                 shadow 2048 80m x3 filter 1 lights 128 beams 4 particles 1 budget 1536 MB | vg true 2d 32",
            ]
        );
    }

    #[test]
    fn every_preset_keeps_to_the_mobile_rules() {
        for preset in MobilePreset::ALL {
            let s = preset.settings();
            assert!(!s.deferred, "{preset:?}: forward lighting only");
            assert!(!s.dynamic_gi, "{preset:?}: baked GI, not DDGI or voxel GI");
            assert!(!s.ray_tracing, "{preset:?}: no ray tracing");
            assert_eq!(
                s.virtual_geometry,
                preset == MobilePreset::High,
                "{preset:?}: virtual geometry only on High"
            );
            // Its values are ones the renderer keeps as they are.
            assert_eq!(s.scalability.sanitized(), s.scalability, "{preset:?}");
            assert!(s.scalability.shadow_cascades <= 3);
            assert!(s.scalability.shadow_resolution <= 2048);
        }
        assert_eq!(MobilePreset::parse("mobile_mid"), Some(MobilePreset::Mid));
        assert_eq!(MobilePreset::parse("ultra"), None);
    }

    fn device(gpu: &str, memory_gb: f32) -> DeviceInfo {
        DeviceInfo {
            gpu: gpu.into(),
            memory_gb,
            full_tier_api: true,
        }
    }

    #[test]
    fn the_engine_table_picks_the_expected_preset_for_listed_gpus() {
        let table = DeviceTable::engine();
        use MobilePreset::*;
        use MobileTier::*;
        for (gpu, memory, expected) in [
            // The devices in hand: the iPad Pro (M2), the iPhone 14 (A15), the MacBook Pro (M1).
            ("Apple M2", 8.0, (High, Full)),
            ("Apple M1", 8.0, (High, Full)),
            ("Apple A15 GPU", 6.0, (Mid, Full)),
            ("Apple A17 Pro GPU", 8.0, (High, Full)),
            ("Apple A13 GPU", 4.0, (Low, Full)),
            ("Adreno (TM) 750", 12.0, (High, Full)),
            ("Adreno (TM) 740", 8.0, (High, Full)),
            ("Adreno (TM) 660", 8.0, (Mid, Full)),
            ("Adreno (TM) 618", 4.0, (Low, Full)),
            ("Mali-G715", 8.0, (High, Full)),
            ("Mali-G78", 8.0, (Mid, Full)),
            ("Mali-G57", 4.0, (Low, Full)),
            ("Samsung Xclipse 940", 8.0, (High, Full)),
            ("Samsung Xclipse 920", 8.0, (Mid, Full)),
            ("PowerVR BXM-8-256", 4.0, (Low, Full)),
        ] {
            assert_eq!(
                table.choose(&device(gpu, memory)),
                expected,
                "{gpu} with {memory} GB"
            );
        }
    }

    #[test]
    fn too_little_memory_steps_down_and_gles_runs_downlevel() {
        let table = DeviceTable::engine();
        // The same GPU with less memory than its rule wants falls to a later rule.
        assert_eq!(
            table.choose(&device("Adreno (TM) 740", 4.0)).0,
            MobilePreset::Mid
        );
        let gles = DeviceInfo {
            full_tier_api: false,
            ..device("Adreno (TM) 740", 8.0)
        };
        assert_eq!(
            table.choose(&gles),
            (MobilePreset::Low, MobileTier::Downlevel)
        );
    }

    #[test]
    fn a_games_rules_win() {
        let game = DeviceTable::parse(
            r#"(
                rules: [(gpu: "Apple A15", min_memory_gb: 6.0, preset: High, tier: Full)],
                fallback: Low,
                fallback_tier: Downlevel,
            )"#,
        )
        .unwrap();
        let table = DeviceTable::engine().with_overrides(game);
        assert_eq!(
            table.choose(&device("Apple A15 GPU", 6.0)).0,
            MobilePreset::High
        );
        // The engine's rules still apply behind the game's.
        assert_eq!(table.choose(&device("Apple M2", 8.0)).0, MobilePreset::High);
        assert_eq!(
            table.choose(&device("Unknown GPU", 2.0)),
            (MobilePreset::Low, MobileTier::Downlevel)
        );
        assert!(DeviceTable::parse("(rules: [], fallback: Ultra)").is_err());
    }
}
