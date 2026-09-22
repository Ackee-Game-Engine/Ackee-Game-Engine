//! ABI 1.11 and 1.12 engine functions: named graphics settings, the window's resolution, raw
//! mouse motion and capture, looking inside save slots, and quitting.
//!
//! A game that wants an options menu needs to read and write the settings a scene's
//! `environment` sets up, while it runs. Settings are named rather than enumerated because the
//! renderer keeps gaining them and a name costs no ABI; an unknown name reads 0 and writes
//! false, so gameplay built against a later engine degrades instead of breaking.

use std::ffi::{c_char, c_void};

use ackee_ecs::World;
use ackee_platform::Input;
use ackee_render::{ReflectionMode, Renderer};
use ackee_scene::{
    EngineRequests, GraphicsOverrides, PendingMouseCapture, PendingResolution, PlayerSettings,
    QuitRequested, SavePeek,
};
use ackee_script_api::*;

use crate::api::with_host;
use crate::api_gameplay::text;

/// The settings that are laid over the render-volume blend rather than written to the renderer
/// (see [`GraphicsOverrides`]).
const BLENDED: [&str; 9] = [
    "dynamic_gi",
    "reflections",
    "ray_traced_reflections",
    "reflection_resolution",
    "ambient_occlusion",
    "bloom",
    "tonemapping",
    "anti_aliasing",
    "exposure",
];

/// Reads a setting: gameplay's own choice where it has made one, and otherwise what the live
/// renderer is doing. Switches read back as 0 or 1.
fn get(world: &World, name: &str) -> f32 {
    if let Some(value) = world
        .resource::<GraphicsOverrides>()
        .and_then(|overrides| overrides.0.get(name))
    {
        return *value;
    }
    let Some(renderer) = world.resource::<Renderer>() else {
        return 0.0;
    };
    let post = renderer.post_settings();
    match name {
        "dynamic_gi" => f32::from(renderer.probe_settings().enabled),
        "reflections" => f32::from(post.reflections.is_some()),
        "ray_traced_reflections" => f32::from(post.reflections.is_some_and(|r| match r.mode {
            ReflectionMode::RayTraced => true,
            ReflectionMode::Auto => renderer.caps().ray_query,
            ReflectionMode::ScreenSpace => false,
        })),
        "reflection_resolution" => f32::from(
            post.reflections
                .is_some_and(|r| r.resolution == ackee_render::ReflectionResolution::Full),
        ),
        "ambient_occlusion" => f32::from(post.ambient_occlusion.is_some()),
        "bloom" => post.bloom_intensity,
        "tonemapping" => f32::from(post.tonemapping),
        "anti_aliasing" => match post.anti_aliasing {
            ackee_render::AntiAliasing::None => 0.0,
            ackee_render::AntiAliasing::Fxaa => 1.0,
            ackee_render::AntiAliasing::Taa => 2.0,
        },
        // The multiplier of a manual exposure. A physical or a metered one has no single
        // number to give, and reads 0.
        "exposure" => match post.exposure {
            ackee_render::Exposure::Manual(value) => value,
            _ => 0.0,
        },
        "virtual_geometry_error" => renderer.virtual_geometry_settings().error,
        "render_scale" => renderer.render_scale(),
        _ => 0.0,
    }
}

/// Sets a setting. False for a name the engine doesn't know, or a setting this GPU can't do.
///
/// Most settings are not written to the renderer: they become the last layer of the
/// render-volume blend, which is what owns the renderer's settings and is worked out again
/// every frame, this one included. So the change shows in the frame it was asked for, and
/// nothing the scene or a volume does later takes it back.
fn set(world: &mut World, name: &str, value: f32) -> bool {
    // NaN hands a setting back: the override is removed and the scene, its volumes and the
    // weather's presets decide again. A game that sets its exposure at every start otherwise
    // keeps a storm from darkening anything, since the player's choice has the last word and
    // an override, once made, had no way of being unmade. Only a blended setting can be
    // handed back; the others are written to the renderer and have nothing to go back to.
    if value.is_nan() {
        if !BLENDED.contains(&name) {
            return false;
        }
        if let Some(overrides) = world.resource_mut::<GraphicsOverrides>() {
            overrides.0.remove(name);
        }
        return true;
    }
    let Some(renderer) = world.resource_mut::<Renderer>() else {
        return false;
    };
    let full_tier = renderer.caps().tier == ackee_render::Tier::Full;
    let traces = renderer.caps().ray_query;
    let on = value != 0.0;
    match name {
        // The voxel clipmap is not switched on here. The renderer builds it whenever the probes
        // are on and something traces it -- the probes themselves on a GPU without ray queries,
        // the reflection probes on any -- and asking for it by name as well made a GPU whose
        // probes trace the scene itself voxelize every frame for nobody.
        "dynamic_gi" if !full_tier => return false,
        "reflections" | "reflection_resolution" if !full_tier => return false,
        "ray_traced_reflections" if !full_tier || (on && !traces) => return false,
        "anti_aliasing" if !(0.0..3.0).contains(&value) => return false,
        "virtual_geometry_error" => {
            let mut settings = renderer.virtual_geometry_settings();
            settings.error = value.max(0.0);
            renderer.set_virtual_geometry(settings);
            return true;
        }
        // The scene's size over the window's. A game offering "render at 1080p" divides by the
        // window's height; the UI stays at the window's size either way.
        "render_scale" => {
            renderer.set_render_scale(value);
            return true;
        }
        _ => {}
    }
    if !BLENDED.contains(&name) {
        return false;
    }
    if world.resource::<GraphicsOverrides>().is_none() {
        world.insert_resource(GraphicsOverrides::default());
    }
    world
        .resource_mut::<GraphicsOverrides>()
        .expect("inserted above")
        .0
        .insert(name.to_owned(), value);
    true
}

pub(crate) unsafe extern "C" fn graphics_get(
    host: *mut c_void,
    name: *const c_char,
    length: usize,
) -> f32 {
    // SAFETY: the module passes a readable name of `length` bytes.
    let Some(name) = (unsafe { text(name, length) }) else {
        return 0.0;
    };
    with_host(host, 0.0, |_, world| get(world, name))
}

pub(crate) unsafe extern "C" fn graphics_set(
    host: *mut c_void,
    name: *const c_char,
    length: usize,
    value: f32,
) -> bool {
    // SAFETY: as above.
    let Some(name) = (unsafe { text(name, length) }) else {
        return false;
    };
    with_host(host, false, |_, world| set(world, name, value))
}

pub(crate) unsafe extern "C" fn resolution_get(host: *mut c_void, out: *mut AckeeVec2) {
    let size = with_host(host, [0.0, 0.0], |_, world| {
        world.resource::<Renderer>().map_or([0.0, 0.0], |r| {
            let (width, height) = r.size();
            [width as f32, height as f32]
        })
    });
    if !out.is_null() {
        // SAFETY: the module passes a writable `AckeeVec2`.
        unsafe {
            *out = AckeeVec2 {
                x: size[0],
                y: size[1],
            }
        };
    }
}

pub(crate) unsafe extern "C" fn resolution_set(host: *mut c_void, width: u32, height: u32) -> bool {
    if width == 0 || height == 0 {
        return false;
    }
    with_host(host, false, |_, world| {
        // The runner owns the window; it picks the request up at the end of the frame. Without
        // a renderer there is no window to ask, so the request would go nowhere.
        if world.resource::<Renderer>().is_none() {
            return false;
        }
        world.insert_resource(PendingResolution(Some((width, height))));
        true
    })
}

pub(crate) unsafe extern "C" fn mouse_delta(host: *mut c_void, out: *mut AckeeVec2) {
    let delta = with_host(host, [0.0, 0.0], |_, world| {
        world.resource::<Input>().map_or([0.0, 0.0], |input| {
            let motion = input.mouse_motion();
            [motion.x, motion.y]
        })
    });
    if !out.is_null() {
        // SAFETY: the module passes a writable `AckeeVec2`.
        unsafe {
            *out = AckeeVec2 {
                x: delta[0],
                y: delta[1],
            }
        };
    }
}

pub(crate) unsafe extern "C" fn mouse_capture(host: *mut c_void, captured: bool) {
    with_host(host, (), |_, world| {
        world.insert_resource(PendingMouseCapture(Some(captured)));
    });
}

pub(crate) unsafe extern "C" fn save_peek(
    host: *mut c_void,
    slot: *const c_char,
    slot_length: usize,
    name: *const c_char,
    name_length: usize,
    out: *mut f64,
) -> bool {
    // SAFETY: the module passes readable strings of the given lengths.
    let Some(slot) = (unsafe { text(slot, slot_length) }) else {
        return false;
    };
    // SAFETY: as above; an empty or missing name only asks whether the slot exists.
    let name = unsafe { text(name, name_length) }.unwrap_or_default();
    let found = with_host(host, None, |_, world| {
        world
            .resource::<SavePeek>()
            .and_then(|peek| (peek.0)(slot, name))
    });
    match found {
        Some(value) => {
            if !out.is_null() {
                // SAFETY: the module passes null or a writable f64.
                unsafe { *out = value };
            }
            true
        }
        None => false,
    }
}

pub(crate) unsafe extern "C" fn quit(host: *mut c_void) {
    with_host(host, (), |_, world| {
        world.insert_resource(QuitRequested);
    });
}

// ----- ABI 1.13: settings that outlive saves, and putting the scene back ---------------------

pub(crate) unsafe extern "C" fn setting_get(
    host: *mut c_void,
    name: *const c_char,
    length: usize,
    out: *mut f64,
) -> bool {
    // SAFETY: the module passes a readable name of `length` bytes.
    let Some(name) = (unsafe { text(name, length) }) else {
        return false;
    };
    let found = with_host(host, None, |_, world| {
        world
            .resource::<PlayerSettings>()
            .and_then(|settings| settings.values.get(name).copied())
    });
    match found {
        Some(value) => {
            if !out.is_null() {
                // SAFETY: the module passes null or a writable f64.
                unsafe { *out = value };
            }
            true
        }
        None => false,
    }
}

pub(crate) unsafe extern "C" fn setting_set(
    host: *mut c_void,
    name: *const c_char,
    length: usize,
    value: f64,
) {
    // SAFETY: the module passes a readable name of `length` bytes.
    let Some(name) = (unsafe { text(name, length) }) else {
        return;
    };
    with_host(host, (), |_, world| {
        if world.resource::<PlayerSettings>().is_none() {
            world.insert_resource(PlayerSettings::default());
        }
        let settings = world
            .resource_mut::<PlayerSettings>()
            .expect("inserted above");
        // Only a change is worth a write to disk: a game may well store all it has each time
        // an options screen is left.
        let changed = if value.is_nan() {
            settings.values.remove(name).is_some()
        } else {
            settings.values.insert(name.to_owned(), value) != Some(value)
        };
        settings.dirty |= changed;
    });
}

pub(crate) unsafe extern "C" fn scene_reload(host: *mut c_void) {
    with_host(host, (), |_, world| {
        if let Some(requests) = world.resource_mut::<EngineRequests>() {
            requests.reload = true;
        }
    });
}

pub(crate) unsafe extern "C" fn scene_load(
    host: *mut c_void,
    path: *const c_char,
    length: usize,
) -> AckeeStatus {
    if path.is_null() || length == 0 {
        return ACKEE_ERROR;
    }
    // SAFETY: the module passes a pointer valid for `length` bytes.
    let bytes = unsafe { std::slice::from_raw_parts(path.cast::<u8>(), length) };
    let Ok(path) = std::str::from_utf8(bytes) else {
        return ACKEE_ERROR;
    };
    with_host(host, ACKEE_ERROR, |_, world| {
        match world.resource_mut::<EngineRequests>() {
            Some(requests) => {
                requests.load_scene = Some(path.to_owned());
                ACKEE_OK
            }
            None => ACKEE_ERROR,
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nan_hands_a_blended_setting_back_and_nothing_else() {
        let mut world = World::new();
        let mut overrides = GraphicsOverrides::default();
        overrides.0.insert("exposure".to_owned(), 1.4);
        overrides.0.insert("bloom".to_owned(), 0.3);
        world.insert_resource(overrides);
        assert!(set(&mut world, "exposure", f32::NAN));
        let left = &world.resource::<GraphicsOverrides>().expect("kept").0;
        assert!(
            !left.contains_key("exposure"),
            "the exposure is the scene's again"
        );
        assert_eq!(
            left.get("bloom").copied(),
            Some(0.3),
            "and the bloom is still the player's"
        );
        // A setting that is written to the renderer has no override to remove.
        assert!(!set(&mut world, "render_scale", f32::NAN));
        // Handing back what was never taken is not an error.
        assert!(set(&mut world, "exposure", f32::NAN));
    }
}
