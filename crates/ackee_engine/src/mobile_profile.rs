//! The mobile preset a device starts on (Phase 100A9), from the device table
//! ([`ackee_render::mobile`]): on a phone or tablet the window picks it once the GPU is known,
//! before the first scene loads, so that scene uploads what the preset keeps.
//!
//! A preset is where a game starts, not a ceiling: the player's own settings are read after it
//! and gameplay that sets a graphics setting by name has the last word. A game's
//! `devices.ron`, at its assets' root, puts rules of its own in front of the engine's.
//! `ACKEE_MOBILE_PRESET=mobile_low` (or `mobile_mid`, `mobile_high`) picks one by hand, on a
//! desktop too. A run that must reproduce itself takes none.

use ackee_ecs::World;
use ackee_render::Renderer;
use ackee_render::mobile::{DeviceInfo, DeviceTable, MobilePreset};

/// The variable that picks a preset by hand.
pub const PRESET_ENV: &str = "ACKEE_MOBILE_PRESET";

/// The preset the device started on; the heat controller steps down from it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MobileProfile(pub MobilePreset);

/// A device's memory as it is sold, in GiB, from the bytes the system reports, which leave out
/// what the hardware keeps (an iPhone 14's 6 GB reads as about 5.5).
pub fn sold_memory_gb(bytes: u64) -> f32 {
    let gb = bytes as f64 / f64::from(1u32 << 30);
    [2.0, 3.0, 4.0, 6.0, 8.0, 12.0, 16.0, 24.0, 32.0]
        .into_iter()
        .find(|size| gb <= *size + 0.01)
        .unwrap_or(gb) as f32
}

/// The preset to start on: the one picked by hand, or on a phone or tablet the table's.
pub fn choose(
    forced: Option<&str>,
    handheld: bool,
    device: &DeviceInfo,
    game: Option<&str>,
) -> Option<MobilePreset> {
    if let Some(name) = forced.filter(|name| !name.is_empty()) {
        let preset = MobilePreset::parse(name);
        if preset.is_none() {
            ackee_core::log::warn!(name, "{PRESET_ENV} names no mobile preset");
        }
        return preset;
    }
    if !handheld {
        return None;
    }
    let mut table = DeviceTable::engine();
    match game.map(DeviceTable::parse) {
        Some(Ok(rules)) => table = table.with_overrides(rules),
        Some(Err(error)) => ackee_core::log::error!(%error, "the game's device table"),
        None => {}
    }
    Some(table.choose(device).0)
}

/// Starts the game on its device's preset.
pub(crate) fn start(world: &mut World) {
    let game = world
        .resource::<crate::game::GameAssets>()
        .and_then(|assets| ackee_vfs::read_to_string(assets.root.join("devices.ron")).ok());
    let memory = ackee_platform::power::memory().and_then(|memory| memory.physical);
    let Some(renderer) = world.resource_mut::<Renderer>() else {
        return;
    };
    let device = DeviceInfo {
        gpu: renderer.info().adapter_name.clone(),
        memory_gb: memory.map_or(0.0, sold_memory_gb),
        full_tier_api: renderer.caps().tier == ackee_render::Tier::Full,
    };
    let forced = std::env::var(PRESET_ENV).ok();
    let handheld = cfg!(any(target_os = "ios", target_os = "android"));
    let Some(preset) = choose(forced.as_deref(), handheld, &device, game.as_deref()) else {
        return;
    };
    let settings = preset.settings();
    renderer.set_scalability(settings.scalability);
    if !renderer.dynamic_resolution() {
        let scale = settings.scale_for(renderer.size());
        renderer.set_render_scale(scale);
    }
    if renderer.frame_rate_limit() == 0.0 {
        renderer.set_frame_rate_limit(settings.target_fps as f32);
    }
    ackee_core::log::info!(
        preset = preset.name(),
        gpu = %device.gpu,
        memory_gb = device.memory_gb,
        "the device's mobile preset"
    );
    // The features a mobile preset leaves out, where a menu's choices go: gameplay that sets
    // one afterwards has the last word.
    if world.resource::<ackee_scene::GraphicsOverrides>().is_none() {
        world.insert_resource(ackee_scene::GraphicsOverrides::default());
    }
    if let Some(overrides) = world.resource_mut::<ackee_scene::GraphicsOverrides>() {
        for (name, on) in [
            ("dynamic_gi", settings.dynamic_gi),
            ("motion_blur", settings.motion_blur),
            ("ray_traced_reflections", settings.ray_tracing),
        ] {
            if !on {
                overrides.0.entry(name.to_owned()).or_insert(0.0);
            }
        }
    }
    world.insert_resource(MobileProfile(preset));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn iphone_14() -> DeviceInfo {
        DeviceInfo {
            gpu: "Apple A15 GPU".into(),
            memory_gb: sold_memory_gb(5_900_000_000),
            full_tier_api: true,
        }
    }

    #[test]
    fn a_phone_starts_on_the_tables_preset_and_a_desktop_on_none() {
        assert_eq!(iphone_14().memory_gb, 6.0);
        let device = iphone_14();
        assert_eq!(
            choose(None, true, &device, None),
            Some(MobilePreset::Mid),
            "the iPhone 14"
        );
        assert_eq!(choose(None, false, &device, None), None);
        assert_eq!(
            choose(Some("mobile_high"), false, &device, None),
            Some(MobilePreset::High)
        );
        assert_eq!(choose(Some("ultra"), true, &device, None), None);
    }

    #[test]
    fn a_games_rules_come_first() {
        let game = "(rules: [(gpu: \"A15\", preset: Low, tier: Full)], fallback: Low, \
                    fallback_tier: Full)";
        assert_eq!(
            choose(None, true, &iphone_14(), Some(game)),
            Some(MobilePreset::Low)
        );
        // One that does not parse leaves the engine's.
        assert_eq!(
            choose(None, true, &iphone_14(), Some("nonsense")),
            Some(MobilePreset::Mid)
        );
    }
}
