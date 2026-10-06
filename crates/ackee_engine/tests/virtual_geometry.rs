//! Cooking virtual geometry: a model named `Virtual` or marked by a `<model>.model.ron` comes
//! out of the cook as an `*.ackgeo` header and a page per pack entry, cached between cooks by
//! the content hash of the model it was built from.

mod support;

use std::path::Path;

use ackee_engine::cook::{CookKind, CookOptions, CookReport, cook_to_file};
use ackee_engine::game::spawn_scene;
use ackee_engine::prelude::*;
use ackee_engine::render::RenderError;
use ackee_engine::scene::format::SceneFile;
use ackee_engine::vfs;

/// A model drawn as virtual geometry, and one drawn the ordinary way, so a cook has both to
/// tell apart.
const LEVEL: &str = r#"(entities: [
    (name: Some("Statue"), mesh: Some(Virtual("models/prop00.gltf"))),
    (name: Some("Crate"), transform: (translation: (4.0, 0.0, 0.0)), mesh: Some(Gltf("models/prop01.gltf"))),
])"#;

/// Lays out an asset directory with two models and a scene.
fn assets(scratch: &Path) -> std::path::PathBuf {
    let assets = scratch.join("assets");
    std::fs::create_dir_all(assets.join("models")).unwrap();
    for model in ["prop00", "prop01"] {
        std::fs::copy(
            support::root().join(format!(
                "samples/warehouse_assets/models/props/{model}.gltf"
            )),
            assets.join(format!("models/{model}.gltf")),
        )
        .unwrap();
    }
    std::fs::write(assets.join("level.ron"), LEVEL).unwrap();
    assets
}

fn cook(assets: &Path, pack: &Path, cache: Option<&Path>) -> Result<CookReport, String> {
    cook_to_file(
        &CookOptions {
            root: assets.to_owned(),
            scene: Some(assets.join("level.ron")),
            input: None,
            compress_textures: false,
            cache: cache.map(Path::to_owned),
            ..Default::default()
        },
        pack,
    )
}

#[test]
fn a_virtual_model_is_cooked_as_a_header_and_pages() {
    let scratch = support::scratch("virtual_geometry", "cook");
    let assets = assets(&scratch);
    let pack = scratch.join("game.ackpak");
    let report = cook(&assets, &pack, None).unwrap();

    // Both models are still cooked as models: the DAG is a second form of the one that is
    // virtual, not a replacement, and the loader needs the materials and textures from it.
    assert_eq!(report.count(CookKind::Model), 2);
    assert_eq!(report.count(CookKind::VirtualGeometry), 1);
    assert!(report.geometry_pages() >= 1, "no pages were written");
    let (clusters, levels) = report.clusters();
    assert!(clusters > 0, "the DAG has no clusters");
    assert!(levels >= 1, "the DAG has no levels");

    let mounted = scratch.join("mounted");
    vfs::mount(&mounted, vfs::Pack::open(&pack).unwrap());
    let header = vfs::read(mounted.join("models/prop00.gltf.ackgeo")).unwrap();
    let header = ackee_geometry::decode(&header).expect("a header");
    assert_eq!(header.clusters.len() as u32, clusters);
    assert_eq!(header.levels, levels);
    assert!(!header.roots.is_empty());
    // Every page the header names is in the pack, at the length it says.
    for (index, &words) in header.pages.iter().enumerate() {
        let page = vfs::read(mounted.join(ackee_geometry::page_name(
            "models/prop00.gltf.ackgeo",
            index as u32,
        )))
        .unwrap_or_else(|_| panic!("page {index} is missing"));
        assert_eq!(
            ackee_geometry::decode_page(&page, words as usize)
                .expect("a page")
                .len(),
            words as usize
        );
    }
    // And the proxy beside it: the same model at a detail the paths that cannot walk a DAG
    // can hold all of.
    let proxy = vfs::read(mounted.join("models/prop00.gltf.proxy")).unwrap();
    let proxy = ackee_asset::cooked::decode_model(&proxy).expect("a cooked model");
    assert_eq!(proxy.primitives.len(), 1);
    let source = ackee_asset::load_gltf(assets.join("models/prop00.gltf")).unwrap();
    let triangles: usize = source
        .primitives
        .iter()
        .map(|p| p.mesh.indices.len() / 3)
        .sum();
    assert!(
        proxy.primitives[0].mesh.indices.len() / 3 <= triangles,
        "the proxy is finer than the model it came from"
    );
    assert_eq!(report.count(CookKind::VirtualProxy), 1);

    // The model that was not named `Virtual` has no DAG at all.
    assert!(vfs::read(mounted.join("models/prop01.gltf.ackgeo")).is_err());
}

/// A `<model>.model.ron` marks a model for every reference there is, which is the point of it:
/// a model of millions of triangles must not land on the vertex path because one scene said
/// `Gltf`.
#[test]
fn a_settings_file_makes_a_model_virtual_wherever_it_is_named() {
    let scratch = support::scratch("virtual_geometry", "settings");
    let assets = assets(&scratch);
    std::fs::write(
        assets.join("models/prop01.gltf.model.ron"),
        "(virtual: true, error: Some(2.0))",
    )
    .unwrap();
    let report = cook(&assets, &scratch.join("game.ackpak"), None).unwrap();
    assert_eq!(
        report.count(CookKind::VirtualGeometry),
        2,
        "the scene names one and the settings file the other"
    );
    assert_eq!(report.count(CookKind::ModelSettings), 1);

    // Settings that do not parse, and settings for a model that is not there, fail the cook
    // rather than being quietly ignored — a typo in `virtual` would otherwise cost a silent
    // fall back to the vertex path.
    std::fs::write(
        assets.join("models/prop01.gltf.model.ron"),
        "(error: Some(0.0))",
    )
    .unwrap();
    let error = cook(&assets, &scratch.join("broken.ackpak"), None).unwrap_err();
    assert!(error.contains("above zero"), "{error}");
    std::fs::remove_file(assets.join("models/prop01.gltf.model.ron")).unwrap();
    std::fs::write(
        assets.join("models/ghost.gltf.model.ron"),
        "(virtual: true)",
    )
    .unwrap();
    let error = cook(&assets, &scratch.join("broken.ackpak"), None).unwrap_err();
    assert!(error.contains("ghost.gltf"), "{error}");
}

/// The cache has to be transparent: a cook that hits it must produce the same pack as a cook
/// that built the DAG, byte for byte, or `ackee parity` would fail depending on whether the
/// cache was warm.
#[test]
fn the_cache_gives_back_exactly_what_a_build_would_have() {
    let scratch = support::scratch("virtual_geometry", "cache");
    let assets = assets(&scratch);
    let cache = scratch.join("cache");

    let cold = scratch.join("cold.ackpak");
    cook(&assets, &cold, Some(&cache)).unwrap();
    assert!(
        std::fs::read_dir(&cache).unwrap().count() >= 2,
        "the cache holds a header and at least one page"
    );
    let warm = scratch.join("warm.ackpak");
    let report = cook(&assets, &warm, Some(&cache)).unwrap();
    assert_eq!(report.count(CookKind::VirtualGeometry), 1);
    assert_eq!(
        std::fs::read(&cold).unwrap(),
        std::fs::read(&warm).unwrap(),
        "a cache hit and a build give different packs"
    );

    // And without a cache at all, twice, which is the determinism the parity tests rest on.
    let once = scratch.join("once.ackpak");
    let again = scratch.join("again.ackpak");
    cook(&assets, &once, None).unwrap();
    cook(&assets, &again, None).unwrap();
    assert_eq!(
        std::fs::read(&once).unwrap(),
        std::fs::read(&again).unwrap()
    );
    assert_eq!(
        std::fs::read(&cold).unwrap(),
        std::fs::read(&once).unwrap(),
        "the cache changed the pack"
    );

    // A cache file that will not decode costs a rebuild, not a failed cook: an interrupted
    // cook leaves half-written files behind.
    for entry in std::fs::read_dir(&cache).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_some_and(|e| e == "ackgeo") {
            std::fs::write(&path, b"nonsense").unwrap();
        }
    }
    let rebuilt = scratch.join("rebuilt.ackpak");
    cook(&assets, &rebuilt, Some(&cache)).unwrap();
    assert_eq!(
        std::fs::read(&cold).unwrap(),
        std::fs::read(&rebuilt).unwrap()
    );
}

/// A model with nothing static to cluster cannot be virtual, and saying so is better than
/// shipping a scene whose statue never appears.
#[test]
fn a_skinned_model_cannot_be_virtual() {
    let scratch = support::scratch("virtual_geometry", "skinned");
    let assets = scratch.join("assets");
    std::fs::create_dir_all(assets.join("models")).unwrap();
    std::fs::copy(
        support::root().join("samples/character_assets/models/character.glb"),
        assets.join("models/character.glb"),
    )
    .unwrap();
    std::fs::write(
        assets.join("level.ron"),
        r#"(entities: [(mesh: Some(Virtual("models/character.glb")))])"#,
    )
    .unwrap();
    let error = cook(&assets, &scratch.join("game.ackpak"), None).unwrap_err();
    assert!(error.contains("vertex path"), "{error}");
}

/// The proxy is what a virtual model resolves to for everything that wants triangles: a
/// collider, the light bake, the editor's picking, a GPU that cannot drive itself.
#[test]
fn a_virtual_model_resolves_to_its_proxy() {
    let scratch = support::scratch("virtual_geometry", "proxy");
    let assets = assets(&scratch);
    let pack = scratch.join("game.ackpak");
    cook(&assets, &pack, None).unwrap();
    let mounted = scratch.join("mounted");
    vfs::mount(&mounted, vfs::Pack::open(&pack).unwrap());

    let virtual_model = mounted.join("models/prop00.gltf");
    let resolved = ackee_engine::game::mesh_source(&virtual_model);
    assert_eq!(
        resolved,
        mounted.join("models/prop00.gltf.proxy"),
        "a virtual model resolves to its proxy"
    );
    let proxy = ackee_asset::load_gltf(&resolved).unwrap();
    let source = ackee_asset::load_gltf(&virtual_model).unwrap();
    let count = |model: &ackee_asset::ModelData| -> usize {
        model
            .primitives
            .iter()
            .map(|p| p.mesh.indices.len() / 3)
            .sum()
    };
    assert!(
        count(&proxy) <= count(&source),
        "the proxy is finer than the model: {} against {}",
        count(&proxy),
        count(&source)
    );

    // A model that is not virtual has no proxy and stays itself.
    let plain = mounted.join("models/prop01.gltf");
    assert_eq!(ackee_engine::game::mesh_source(&plain), plain);
}

/// The gallery, end to end: cooked, mounted, spawned and drawn.
///
/// Everything the phase does has to hold together for this to draw anything at all — the DAG is
/// built at cook time, the header and its pages land in the pack, the scene's `Virtual` meshes
/// find them, the traversal picks a cut and the rasterizer draws it. A frame with clusters in
/// its counters is the whole pipeline saying yes at once.
///
/// Skips (passes with a message) when no GPU adapter is available, unless `ACKEE_REQUIRE_GPU=1`
/// is set; virtual geometry needs the Full tier.
#[test]
fn the_gallery_cooks_and_draws() {
    let renderer = match pollster::block_on(ackee_engine::render::Renderer::headless(320, 180)) {
        Ok(renderer) => renderer,
        Err(RenderError::NoAdapter(e)) if std::env::var_os("ACKEE_REQUIRE_GPU").is_none() => {
            eprintln!("skipping GPU test: no adapter available ({e})");
            return;
        }
        Err(e) => panic!("failed to create headless renderer: {e}"),
    };
    if renderer.caps().tier != ackee_engine::render::Tier::Full {
        eprintln!("skipping: virtual geometry needs the Full tier");
        return;
    }
    let assets = support::root().join("samples/gallery_assets");
    let scratch = support::scratch("virtual_geometry", "gallery");
    let pack = scratch.join("gallery.ackpak");
    let report = cook_to_file(
        &CookOptions {
            root: assets.clone(),
            scene: Some(assets.join("level.ron")),
            input: Some(assets.join("input.ron")),
            compress_textures: false,
            // The statues take a while to cluster; a second run of the test should not pay for
            // it again.
            cache: Some(scratch.parent().unwrap().join("gallery-cache")),
            ..Default::default()
        },
        &pack,
    )
    .unwrap();
    let (clusters, levels) = report.clusters();
    assert!(clusters > 0, "the statues were not cooked as cluster DAGs");
    assert!(levels >= 4, "a statue's DAG is only {levels} levels deep");

    let mounted = scratch.join("mounted");
    vfs::mount(&mounted, vfs::Pack::open(&pack).unwrap());
    let mut world = World::new();
    ackee_engine::render::insert_renderer(&mut world, renderer);
    let text = vfs::read_to_string(mounted.join("level.ron")).unwrap();
    let file = SceneFile::parse(&text, &mounted.join("level.ron")).unwrap();
    spawn_scene(&mut world, &file, &mounted).unwrap();
    // The scene's statues are placed by the sample's `Gallery` component, which needs the
    // sample's module; the prefab it would place is spawned here instead, which is the same
    // entity by the time the renderer sees it.
    let placed = SceneFile::parse(
        r#"(entities: [(prefab: Some("prefabs/statue0.ron"), transform: (translation: (0.0, 0.6, -24.0)))])"#,
        &mounted.join("level.ron"),
    )
    .unwrap()
    .resolve_prefabs(&mounted)
    .unwrap();
    spawn_scene(&mut world, &placed, &mounted).unwrap();
    let mut renderer = world
        .remove_resource::<ackee_engine::render::Renderer>()
        .unwrap();

    for _ in 0..24 {
        renderer.render_world(&world).unwrap();
        renderer.finish_virtual_streaming();
    }
    let stats = renderer.stats();
    assert!(
        stats.vg_instances > 0,
        "no virtual models reached the traversal"
    );
    assert!(stats.vg_clusters > 0, "the traversal selected no clusters");
    assert!(stats.vg_pages_resident > 0, "no cluster pages are resident");
    if let Some(dir) = std::env::var_os("ACKEE_TEST_OUTPUT") {
        renderer
            .read_pixels()
            .unwrap()
            .save_png(std::path::PathBuf::from(dir).join("gallery.png"))
            .unwrap();
    }
    vfs::unmount(&mounted);
}

/// A model that has not been cooked gets its DAG built at load, so a loose run and a packaged
/// one draw the same scene.
///
/// Cooking is where a DAG is meant to be built — it is content, hashed and cached and reported.
/// But the editor has no pack and neither does `ackee run` on a loose project, and a model that
/// is virtual geometry in a package and a plain mesh in the editor is a scene that looks
/// different in the two places. `ackee parity` compares exactly those two pictures, which is
/// what turned this up.
#[test]
fn an_uncooked_model_builds_its_dag_at_load() {
    let renderer = match pollster::block_on(ackee_engine::render::Renderer::headless(160, 120)) {
        Ok(renderer) => renderer,
        Err(RenderError::NoAdapter(e)) if std::env::var_os("ACKEE_REQUIRE_GPU").is_none() => {
            eprintln!("skipping GPU test: no adapter available ({e})");
            return;
        }
        Err(e) => panic!("failed to create headless renderer: {e}"),
    };
    if renderer.caps().tier != ackee_engine::render::Tier::Full {
        eprintln!("skipping: virtual geometry needs the Full tier");
        return;
    }
    // Loose: the asset directory as it is on disk, with nothing cooked and nothing mounted.
    let scratch = support::scratch("virtual_geometry", "loose");
    let assets = assets(&scratch);
    assert!(
        !assets.join("models/prop00.gltf.ackgeo").exists(),
        "the point of this test is that nothing has been cooked"
    );

    let mut world = World::new();
    ackee_engine::render::insert_renderer(&mut world, renderer);
    // The scene the cook tests use, with a camera in front of it: the traversal is per view,
    // so a scene nobody looks at selects nothing.
    let file = SceneFile::parse(LEVEL, &assets.join("level.ron")).unwrap();
    spawn_scene(&mut world, &file, &assets).unwrap();
    let camera = SceneFile::parse(
        r#"(entities: [
            (name: Some("Camera"), transform: (translation: (0.0, 1.0, 5.0), look_at: Some((0.0, 0.0, 0.0))), camera: Some(())),
            (name: Some("Sun"), transform: (rotation: (-50.0, 30.0, 0.0)), directional_light: Some(())),
        ])"#,
        &assets.join("level.ron"),
    )
    .unwrap();
    spawn_scene(&mut world, &camera, &assets).unwrap();
    let mut renderer = world
        .remove_resource::<ackee_engine::render::Renderer>()
        .unwrap();
    for _ in 0..24 {
        renderer.render_world(&world).unwrap();
        renderer.finish_virtual_streaming();
    }
    let stats = renderer.stats();
    assert!(
        stats.vg_instances > 0 && stats.vg_clusters > 0,
        "a loose model drew {} clusters of {} instances: it fell back to the vertex path",
        stats.vg_clusters,
        stats.vg_instances
    );
}
