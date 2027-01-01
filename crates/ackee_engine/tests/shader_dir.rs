//! A headless run draws with the shaders it is given (ADR 0163). Alone in its file: console
//! variables are the process's.

use ackee_core::cvar;
use ackee_engine::App;

#[test]
fn a_headless_run_draws_with_the_shaders_it_is_given() {
    let shaders = concat!(env!("CARGO_MANIFEST_DIR"), "/../ackee_render/src/shaders");
    let post = std::fs::read_to_string(format!("{shaders}/post.wesl")).expect("the engine's own");
    let entry = post.find("fn fs_composite").expect("the last pass");
    let body = entry + post[entry..].find("{\n").expect("its body") + 2;
    let red = format!(
        "{}    if true {{ return vec4<f32>(1.0, 0.0, 0.0, 1.0); }}\n{}",
        &post[..body],
        &post[body..]
    );
    let dir = std::env::temp_dir().join(format!("ackee_shader_dir_{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("a directory for them");
    std::fs::write(dir.join("post.wesl"), red).expect("written");

    let picture = || {
        let image = App::new().run_headless(32, 32, 2).expect("a frame");
        image.rgba8[..3].to_vec()
    };
    let plain = picture();
    cvar::set(
        "r.shader_dir",
        &dir.to_string_lossy(),
        cvar::Source::CommandLine,
    )
    .expect("a variable of the engine's");
    let given = picture();
    std::fs::remove_dir_all(&dir).expect("removed");
    assert_ne!(plain, [255, 0, 0]);
    assert_eq!(given, [255, 0, 0]);
}
