//! Cooking virtual geometry: a model named `Virtual` or marked by a `<model>.model.ron` comes
//! out of the cook as an `*.ackgeo` header and a page per pack entry, cached between cooks by
//! the content hash of the model it was built from.

mod support;

use std::path::Path;

use ackee_engine::cook::{CookKind, CookOptions, CookReport, cook_to_file};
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
