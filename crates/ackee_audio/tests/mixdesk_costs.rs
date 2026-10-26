//! What Phase 83's audio-thread work costs, measured: the HRTF's convolution and the
//! convolution reverb (83c), and the numbers [`ackee_audio::debug::CostModel`] uses for a
//! voice's filters. Ignored by default (a timing, not a check); run in a release build:
//!
//! ```text
//! cargo test -p ackee_audio --release --test mixdesk_costs -- --ignored --nocapture
//! ```
//!
//! Each figure is milliseconds of one core for a second of 48 kHz stereo audio, and what that
//! is per 60 fps frame (a sixtieth of it); the best of five runs.

use std::time::Instant;

use ackee_audio::convolution::{Convolver, ImpulseResponse};
use ackee_audio::hrtf::{Binaural, Direction};

const RATE: usize = 48_000;
const BLOCK: usize = 512;

fn best_of_five(mut run: impl FnMut()) -> f64 {
    (0..5)
        .map(|_| {
            let start = Instant::now();
            run();
            start.elapsed().as_secs_f64() * 1_000.0
        })
        .fold(f64::INFINITY, f64::min)
}

fn report(what: &str, ms_per_second: f64) {
    println!(
        "{what}: {ms_per_second:.3} ms a second of audio, {:.4} ms a 60 fps frame ({:.2}% of a core)",
        ms_per_second / 60.0,
        ms_per_second / 10.0
    );
}

#[test]
#[ignore = "a timing: run in release with --ignored"]
fn measure_the_audio_thread_s_costs() {
    let input: Vec<f32> = (0..RATE)
        .map(|i| ((i * 7919) % 1000) as f32 / 1000.0 - 0.5)
        .collect();

    // One binaural voice: a second of mono in, stereo out, turning every block.
    let mut out = vec![[0.0f32; 2]; BLOCK];
    let hrtf = best_of_five(|| {
        let mut binaural = Binaural::new(Direction::AHEAD);
        for (b, chunk) in input.chunks(BLOCK).enumerate() {
            binaural.set_direction(Direction {
                azimuth: (b as f32 * 3.0) % 360.0 - 180.0,
                elevation: 0.0,
            });
            binaural.process(chunk, &mut out[..chunk.len()]);
        }
        std::hint::black_box(&out);
    });
    report("HRTF, one voice", hrtf);

    for seconds in [0.5f32, 2.0, 4.0] {
        let room = ImpulseResponse::generated(RATE as u32, seconds, 1);
        let mut frames: Vec<[f32; 2]> = input.iter().map(|&x| [x, -x]).collect();
        let reverb = best_of_five(|| {
            let mut convolver = Convolver::new(&room);
            for chunk in frames.chunks_mut(BLOCK) {
                convolver.process(chunk);
            }
            std::hint::black_box(&frames);
        });
        report(
            &format!("convolution reverb, a {seconds} s room, one bus"),
            reverb,
        );
    }

    // kira playing decoded files: sixteen at a different pitch each on its mock device, a
    // second of audio, divided by sixteen.
    {
        use kira::backend::mock::{MockBackend, MockBackendSettings};
        use kira::sound::static_sound::StaticSoundData;
        use kira::{AudioManager, AudioManagerSettings};
        let clip = StaticSoundData {
            sample_rate: 44_100,
            frames: input
                .iter()
                .map(|&x| kira::Frame::new(x, -x))
                .collect::<Vec<_>>()
                .into(),
            settings: Default::default(),
            slice: None,
        };
        let decoded = best_of_five(|| {
            let mut manager = AudioManager::<MockBackend>::new(AudioManagerSettings {
                backend_settings: MockBackendSettings {
                    sample_rate: RATE as u32,
                },
                ..Default::default()
            })
            .unwrap();
            for i in 0..16 {
                manager
                    .play(
                        clip.clone()
                            .playback_rate(0.9 + i as f64 * 0.01)
                            .loop_region(..),
                    )
                    .unwrap();
            }
            // The mock renders its internal buffer, 128 frames, a call.
            for _ in 0..RATE / 128 {
                manager.backend_mut().on_start_processing();
                manager.backend_mut().process();
            }
        }) / 16.0;
        report("kira playing a decoded file, per voice", decoded);
    }

    // Decoding a second of cooked Vorbis (q5 stereo), what a streamed voice adds on kira's
    // decoder thread.
    {
        let stereo: Vec<f32> = input
            .iter()
            .enumerate()
            .flat_map(|(i, &x)| [x * 0.5, libm::sinf(i as f32 * 0.05) * 0.3])
            .collect();
        let ogg = ackee_audio::encode::encode_vorbis(
            &stereo,
            2,
            RATE as u32,
            &ackee_audio::encode::EncodeSettings::default(),
        )
        .unwrap()
        .bytes;
        let decode = best_of_five(|| {
            std::hint::black_box(ackee_audio::encode::decode_source(&ogg).unwrap());
        });
        report("decoding cooked Vorbis (a streamed voice's extra)", decode);
    }

    let mut filters = ackee_audio::dsp::Filters::new(RATE as u32);
    filters.set(ackee_audio::FilterSettings::low_pass(2_000.0), 0.0);
    let filtered = best_of_five(|| {
        for &x in &input {
            std::hint::black_box(filters.frame([x, x]));
        }
    });
    report("a voice's own filters", filtered);
}
