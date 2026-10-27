//! `audio.why_silent` and `audio.mix` (Phase 83a): the audio debugger on the game being
//! played, a reason at a time.

mod support;

use ackee_engine::audio::{Audio, Bus, ContainerVoice, OcclusionSettings, SoundHandle, Spatial};
use ackee_engine::core::math::Vec3;
use ackee_mcp::session::Shared;
use serde_json::{Value, json};
use support::{failed, harness, ok};

/// Does something to the playing world's audio record.
fn with_audio<T>(session: &Shared, f: impl FnOnce(&mut Audio) -> T) -> T {
    let mut session = session.borrow_mut();
    let audio = session
        .editor_mut()
        .world_mut()
        .resource_mut::<Audio>()
        .expect("a playing world has its audio");
    f(audio)
}

fn codes(result: &Value) -> Vec<String> {
    ok(result)["reasons"]
        .as_array()
        .expect("reasons")
        .iter()
        .map(|r| r["code"].as_str().unwrap().to_owned())
        .collect()
}

fn play(harness: &mut ackee_mcp::testing::Harness) {
    let result = harness.call("editor.play", json!({}));
    assert_eq!(ok(&result)["state"], "playing", "{result}");
    harness.call("editor.pause", json!({}));
}

#[test]
fn nothing_playing_is_said_and_an_unknown_sound_is_not_playing() {
    let (_dir, session, mut harness) = harness("audio_unknown");
    let message = failed(&harness.call("audio.why_silent", json!({ "sound": "anything" })));
    assert!(message.contains("nothing is playing"), "{message}");
    play(&mut harness);
    let result = harness.call("audio.why_silent", json!({ "sound": "never_played.wav" }));
    let found = codes(&result);
    assert_eq!(found[0], "not_playing", "{result}");
    // A headless editor has no device, and says so.
    assert!(found.contains(&"no_device".to_owned()), "{result}");
    assert_eq!(ok(&result)["heard"], false);
    let _ = session;
}

#[test]
fn a_muted_bus_a_far_sound_and_a_wall_are_each_named() {
    let (_dir, session, mut harness) = harness("audio_reasons");
    play(&mut harness);
    let (music, far, walled) = with_audio(&session, |audio| {
        let music = audio.play_loop_on(Bus::Music, "music/theme.ogg", 1.0);
        audio.set_bus_volume(Bus::Music, 0.0);
        let spatial = Spatial {
            min_distance: 1.0,
            max_distance: 25.0,
            ..Spatial::default()
        };
        let listener = audio.listener().position;
        let far = audio.next_handle();
        audio.play_at(
            far,
            Bus::Sfx,
            "sounds/far_bell.wav",
            listener + Vec3::new(0.0, 0.0, -60.0),
            1.0,
            spatial,
            true,
        );
        let walled = audio.next_handle();
        audio.play_at(
            walled,
            Bus::Sfx,
            "sounds/behind_wall.wav",
            listener + Vec3::new(0.0, 0.0, -4.0),
            1.0,
            spatial,
            true,
        );
        audio.set_occlusion_settings(OcclusionSettings::default());
        audio.set_occlusion(walled, 1.0, None);
        (music, far, walled)
    });

    let result = harness.call("audio.why_silent", json!({ "sound": music.0.to_string() }));
    assert_eq!(codes(&result)[0], "bus_muted", "{result}");
    assert_eq!(ok(&result)["voice"]["bus"], "music");

    let result = harness.call("audio.why_silent", json!({ "sound": "far_bell" }));
    assert_eq!(codes(&result)[0], "out_of_range", "{result}");
    assert_eq!(ok(&result)["voice"]["handle"], far.0);

    let result = harness.call(
        "audio.why_silent",
        json!({ "sound": format!("#{}", walled.0) }),
    );
    assert_eq!(codes(&result)[0], "occluded", "{result}");

    // The mix lists all three, the muted bus and the ray.
    let result = harness.call("audio.mix", json!({}));
    let mix = ok(&result);
    assert_eq!(mix["voices"].as_array().unwrap().len(), 3, "{mix}");
    let music_bus = mix["buses"]
        .as_array()
        .unwrap()
        .iter()
        .find(|b| b["bus"] == "music")
        .unwrap();
    assert_eq!(music_bus["muted"], true);
    assert_eq!(mix["rays"].as_array().unwrap().len(), 2);
}

#[test]
fn a_voice_past_its_container_s_limit_is_virtual() {
    let (_dir, session, mut harness) = harness("audio_virtual");
    play(&mut harness);
    let quiet = with_audio(&session, |audio| {
        let mut last = SoundHandle(0);
        for priority in [5u8, 4, 1] {
            let handle = audio.next_handle();
            audio.play_container(ContainerVoice {
                handle,
                container: "sounds/rain.sound.ron".into(),
                group: 7,
                limit: 2,
                priority,
                bus: Bus::Ambience,
                path: "sounds/drop.wav".into(),
                volume: 1.0,
                pitch: 1.0,
                place: None,
                looping: true,
                length: 3.0,
            });
            last = handle;
        }
        last
    });
    let result = harness.call("audio.why_silent", json!({ "sound": quiet.0.to_string() }));
    assert_eq!(codes(&result)[0], "virtual", "{result}");
    assert_eq!(ok(&result)["voice"]["real"], false);
    assert_eq!(ok(&result)["voice"]["cost_ms_per_second"], 0.0);
}

#[test]
fn a_past_frame_is_asked_about_through_the_timeline() {
    let (_dir, session, mut harness) = harness("audio_scrub");
    play(&mut harness);
    // The first call starts the timeline; frames stepped from then on are kept.
    harness.call("audio.mix", json!({}));
    harness.call("editor.step", json!({ "frames": 2 }));
    let before = ok(&harness.call("audio.mix", json!({})))["frame"]
        .as_u64()
        .unwrap();
    with_audio(&session, |audio| {
        audio.play_loop_on(Bus::Ambience, "ambience/wind.ogg", 0.5);
    });
    harness.call("editor.step", json!({ "frames": 2 }));
    // Now the wind is playing; at the earlier frame it was not.
    let now = harness.call("audio.why_silent", json!({ "sound": "wind" }));
    assert!(!codes(&now).contains(&"not_playing".to_owned()), "{now}");
    let then = harness.call(
        "audio.why_silent",
        json!({ "sound": "wind", "frame": before }),
    );
    assert_eq!(codes(&then)[0], "not_playing", "{then}");
    assert_eq!(ok(&then)["frame"], before);
    // A frame before the timeline began is refused with what it holds.
    let timeline = ok(&harness.call("audio.mix", json!({})))["timeline"].clone();
    let first = timeline[0].as_u64().expect("the timeline's first frame");
    assert!(first <= before, "{timeline}");
    if first > 0 {
        let message = failed(&harness.call("audio.mix", json!({ "frame": first - 1 })));
        assert!(message.contains("holds"), "{message}");
    }
}
