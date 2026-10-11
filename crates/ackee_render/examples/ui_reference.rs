//! Writes the UI's reference images (Phase 59a and 59d), which `tests/ui_reference.rs` draws
//! each case against on both tiers: `cargo run -p ackee_render --example ui_reference`.
//!
//! Drawn on the Full tier where the GPU has it (the Downlevel tier draws the same triangles).
//! Look at what changed before committing new ones.

fn main() -> Result<(), String> {
    use ackee_render::testing::{
        UI_REFERENCE_CASES, UI_REFERENCE_SIZE, draw_ui_reference, ui_reference_dir,
    };
    let (width, height) = UI_REFERENCE_SIZE;
    let mut renderer = pollster::block_on(ackee_render::Renderer::headless(width, height))
        .map_err(|e| e.to_string())?;
    println!("drawing on {:?}", renderer.caps().tier);
    let dir = ui_reference_dir();
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    for case in UI_REFERENCE_CASES {
        let image = draw_ui_reference(&mut renderer, case)?;
        let path = dir.join(format!("{case}.png"));
        image.save_png(&path).map_err(|e| e.to_string())?;
        println!("wrote {}", path.display());
    }
    Ok(())
}
