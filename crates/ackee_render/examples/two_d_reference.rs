//! Writes the 2D reference images (Phase 58c), which `tests/two_d_reference.rs` draws each
//! case against: `cargo run -p ackee_render --example two_d_reference [case ...]`.
//!
//! Each case is drawn on both tiers where the GPU has the Full tier, into
//! `tests/reference/two_d/<case>_<tier>.png`. With case names, only those are written: the
//! `unlit` images are what the renderer drew before 2D lights were per pixel, and are not
//! meant to be written again. Look at what changed before committing new ones.

fn main() -> Result<(), String> {
    use ackee_render::testing::{
        TWO_D_REFERENCE_CASES, TWO_D_REFERENCE_SIZE, draw_2d_reference, two_d_reference_dir,
    };
    use ackee_render::{Renderer, Tier};
    let (width, height) = TWO_D_REFERENCE_SIZE;
    let asked: Vec<String> = std::env::args().skip(1).collect();
    let cases: Vec<&str> = TWO_D_REFERENCE_CASES
        .iter()
        .copied()
        .filter(|case| asked.is_empty() || asked.iter().any(|a| a == case))
        .collect();
    let probe = pollster::block_on(Renderer::headless(width, height)).map_err(|e| e.to_string())?;
    let tiers: &[Tier] = if probe.caps().tier == Tier::Full {
        &[Tier::Full, Tier::Downlevel]
    } else {
        &[Tier::Downlevel]
    };
    drop(probe);
    let dir = two_d_reference_dir();
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    for &tier in tiers {
        let mut renderer =
            pollster::block_on(Renderer::headless(width, height)).map_err(|e| e.to_string())?;
        renderer.set_tier(tier)?;
        for case in &cases {
            let image = draw_2d_reference(&mut renderer, case)?;
            let path = dir.join(format!("{case}_{}.png", tier_name(tier)));
            image.save_png(&path).map_err(|e| e.to_string())?;
            println!("wrote {}", path.display());
        }
    }
    Ok(())
}

fn tier_name(tier: ackee_render::Tier) -> &'static str {
    match tier {
        ackee_render::Tier::Full => "full",
        ackee_render::Tier::Downlevel => "downlevel",
    }
}
