//! The live link over a real socket (Phase 24j), with this test as the client the Blender
//! add-on would be: the bytes are laid out here by hand from the protocol page, so a change to
//! the editor's framing shows up as a failure rather than agreeing with itself.

use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use ackee_editor_core::live_link::{ENDPOINT_FILE, LiveLink, WRONG_TOKEN};
use ackee_editor_core::{Editor, EditorOptions};
use ackee_engine::asset::{MaterialData, MeshData, ModelData, Primitive};
use ackee_engine::core::math::{Mat4, Quat, Vec3};
use ackee_engine::ecs::World;
use ackee_engine::scene::Transform;
use ackee_engine::scene::format::MeshDesc;
use serde_json::{Value, json};

fn root() -> PathBuf {
    ackee_project::normalize(&PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")).unwrap()
}

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            if entry.file_name() != "saves" {
                copy_dir(&entry.path(), &target);
            }
        } else {
            std::fs::copy(entry.path(), target).unwrap();
        }
    }
}

/// A project folder holding a private copy of the demo assets, with the editor open on its
/// level and the live link listening.
fn setup(name: &str) -> (Editor, LiveLink, PathBuf) {
    let project = root()
        .join("target/ackee-test-scratch/live-link")
        .join(name);
    let _ = std::fs::remove_dir_all(&project);
    copy_dir(
        &root().join("samples/demo_assets"),
        &project.join("demo_assets"),
    );
    let editor = Editor::new(
        World::new(),
        EditorOptions {
            scene: Some(project.join("demo_assets/level.ron")),
            ..Default::default()
        },
    )
    .unwrap();
    let link = LiveLink::start(&project).unwrap();
    (editor, link, project)
}

fn glb(cubes: usize) -> Vec<u8> {
    let mut model = ModelData::default();
    model.materials.push(MaterialData::default());
    for index in 0..cubes {
        model.primitives.push(Primitive::new(
            MeshData::cube(1.0),
            Some(0),
            Mat4::from_translation(Vec3::X * index as f32 * 2.0).to_cols_array_2d(),
        ));
    }
    ackee_engine::asset::export_glb(&model)
}

/// One request as the protocol lays it out: `ACKL`, the header's length as a little-endian
/// `u32`, the header, then the files' bytes. Returns the editor's answer.
fn request(port: u16, header: &Value, files: &[Vec<u8>]) -> Value {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(30)))
        .unwrap();
    let header = header.to_string();
    let mut bytes = b"ACKL".to_vec();
    bytes.extend_from_slice(&(header.len() as u32).to_le_bytes());
    bytes.extend_from_slice(header.as_bytes());
    for file in files {
        bytes.extend_from_slice(file);
    }
    stream.write_all(&bytes).unwrap();
    let mut head = [0u8; 8];
    stream.read_exact(&mut head).unwrap();
    assert_eq!(&head[..4], b"ACKL", "the answer is framed like the request");
    let length = u32::from_le_bytes(head[4..].try_into().unwrap()) as usize;
    let mut answer = vec![0u8; length];
    stream.read_exact(&mut answer).unwrap();
    let mut rest = Vec::new();
    stream.read_to_end(&mut rest).unwrap();
    assert!(rest.is_empty(), "one answer, then the connection closes");
    serde_json::from_slice(&answer).unwrap()
}

/// Sends from another thread while this one runs the editor's frames, as the window would.
fn exchange(link: &mut LiveLink, editor: &mut Editor, header: Value, files: Vec<Vec<u8>>) -> Value {
    let port = link.port();
    let client = std::thread::spawn(move || request(port, &header, &files));
    let deadline = Instant::now() + Duration::from_secs(60);
    while !client.is_finished() {
        link.poll(editor);
        assert!(Instant::now() < deadline, "no answer within a minute");
        std::thread::sleep(Duration::from_millis(5));
    }
    client.join().unwrap()
}

fn header(token: &str, files: &[(&str, usize)]) -> Value {
    json!({
        "version": 1,
        "token": token,
        "name": "Crate",
        "folder": "models/blender",
        "place": true,
        "files": files.iter().map(|(path, size)| json!({"path": path, "size": size})).collect::<Vec<_>>(),
    })
}

#[test]
fn a_first_send_imports_and_places_and_a_second_reimports_where_it_stands() {
    let (mut editor, mut link, project) = setup("round-trip");
    let assets = editor.asset_root().to_path_buf();

    // The endpoint file says where to connect, and nothing else can learn the token.
    let endpoint: Value =
        serde_json::from_str(&std::fs::read_to_string(project.join(ENDPOINT_FILE)).unwrap())
            .unwrap();
    assert_eq!(endpoint["version"], 1);
    assert_eq!(endpoint["port"], u64::from(link.port()));
    assert_eq!(endpoint["pid"], u64::from(std::process::id()));
    let token = endpoint["token"].as_str().unwrap().to_owned();
    assert_eq!(token.len(), 32);
    assert!(endpoint["project"].as_str().unwrap().contains("round-trip"));

    let first = glb(1);
    let sidecar = b"(note: \"from Blender\")".to_vec();
    let answer = exchange(
        &mut link,
        &mut editor,
        header(
            &token,
            &[
                ("Crate.glb", first.len()),
                ("Crate.glb.notes.ron", sidecar.len()),
            ],
        ),
        vec![first.clone(), sidecar.clone()],
    );
    assert_eq!(answer["ok"], true, "{answer}");
    assert_eq!(answer["model"], "models/blender/Crate.glb");
    assert_eq!(answer["reimported"], false);
    assert!(answer["warnings"].is_array());

    let model = assets.join("models/blender/Crate.glb");
    assert_eq!(std::fs::read(&model).unwrap(), first);
    assert_eq!(
        std::fs::read(assets.join("models/blender/Crate.glb.notes.ron")).unwrap(),
        sidecar,
        "side-cars go beside the model"
    );
    assert!(project.join(".ackee/livelink/Crate/Crate.glb").is_file());
    let entity = editor
        .hierarchy()
        .into_iter()
        .find(|row| row.label == "Crate")
        .expect("placed in front of the camera")
        .entity;
    assert_eq!(
        editor.description(entity).unwrap().mesh,
        Some(MeshDesc::Gltf("models/blender/Crate.glb".into()))
    );
    assert_eq!(editor.history().undo_label(), Some("Live link Crate"));

    // Someone puts it where it belongs.
    let placed = Transform {
        translation: Vec3::new(3.0, 0.5, -4.0),
        rotation: Quat::from_rotation_y(1.1),
        scale: Vec3::splat(2.0),
    };
    editor.set_transform(entity, placed, None).unwrap();
    let before = editor.transform(entity).unwrap();
    let crates = editor
        .hierarchy()
        .into_iter()
        .filter(|row| row.label.starts_with("Crate"))
        .count();

    // Blender saves again: a changed mesh arrives, and the entity stays where it was put.
    let second = glb(3);
    let answer = exchange(
        &mut link,
        &mut editor,
        header(&token, &[("Crate.glb", second.len())]),
        vec![second.clone()],
    );
    assert_eq!(answer["ok"], true, "{answer}");
    assert_eq!(answer["reimported"], true);
    assert_eq!(std::fs::read(&model).unwrap(), second);
    assert_eq!(editor.transform(entity).unwrap(), before);
    assert_eq!(
        editor
            .hierarchy()
            .into_iter()
            .filter(|row| row.label.starts_with("Crate"))
            .count(),
        crates,
        "a reimport places nothing new"
    );

    // Each send is one step: undoing the second brings the first mesh back.
    editor.undo().unwrap();
    assert_eq!(std::fs::read(&model).unwrap(), first);

    drop(link);
    assert!(
        !project.join(ENDPOINT_FILE).exists(),
        "the endpoint file goes with the link"
    );
}

#[test]
fn a_wrong_token_is_refused_in_the_protocols_words() {
    let (mut editor, mut link, _) = setup("wrong-token");
    let model = glb(1);
    let answer = exchange(
        &mut link,
        &mut editor,
        header(
            "0123456789abcdef0123456789abcdef",
            &[("Crate.glb", model.len())],
        ),
        vec![model],
    );
    assert_eq!(answer, json!({"ok": false, "error": WRONG_TOKEN}));
    assert_eq!(
        WRONG_TOKEN, "the token does not match .ackee/livelink.json",
        "as the protocol page words it"
    );
    assert!(!editor.asset_root().join("models/blender").exists());
}

#[test]
fn a_path_that_climbs_out_is_refused() {
    let (mut editor, mut link, project) = setup("climb");
    let token = ackee_editor_core::live_link::Endpoint::read(&project)
        .unwrap()
        .token;
    let model = glb(1);
    let evil = b"()".to_vec();
    let answer = exchange(
        &mut link,
        &mut editor,
        header(
            &token,
            &[("Crate.glb", model.len()), ("../../evil.ron", evil.len())],
        ),
        vec![model.clone(), evil],
    );
    assert_eq!(answer["ok"], false);
    assert!(
        answer["error"].as_str().unwrap().contains("../../evil.ron"),
        "{answer}"
    );
    assert!(!project.join(".ackee/evil.ron").exists());

    // And a folder that climbs out of the asset directory.
    let mut outside = header(&token, &[("Crate.glb", model.len())]);
    outside["folder"] = "../outside".into();
    let answer = exchange(&mut link, &mut editor, outside, vec![model]);
    assert_eq!(answer["ok"], false);
    assert!(!project.join("outside").exists());
}
