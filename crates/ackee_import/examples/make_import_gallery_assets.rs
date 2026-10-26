//! Generates the import gallery sample's assets in `samples/import_gallery_assets`: the source
//! files a developer would have been handed by other tools, and what the import pipeline makes
//! of them.
//!
//! The sample is about the door rather than the room, so it keeps both halves. `source/` holds
//! what came from outside -- an FBX plinth in centimetres with Z up, carrying a `UCX_` collision
//! hull and a `_LOD1`, as 3ds Max or Blender would export it; an OBJ and its MTL; a glTF
//! compressed with `EXT_meshopt_compression` the way gltf-transform writes one; and a folder of
//! PBR maps named as Poly Haven names them, with a DirectX normal map among them. `models/` and
//! `textures/` hold what `ackee import --into` writes from those: plain `.glb`s with their
//! `.model.ron` settings, the level and the hull beside the plinth, and a `*.material.ron` with
//! its packed occlusion-roughness-metallic map and the side-car that turns the normal map's
//! green the right way up. The player reads only the second half.
//!
//! Nothing here was downloaded. The sources are built from arithmetic in this file -- the
//! plinth from chamfered boxes, the knot from its curve, the vase from a turned profile, the
//! tiles from a hash -- so running it again on any machine writes the same bytes, and
//! `samples/import_gallery_assets/LICENSES.md` names every file as CC0.
//!
//! cargo run --release -p ackee_import --example make_import_gallery_assets
//!
//! `crates/ackee_import/tests/import_gallery.rs` imports the committed sources again and checks
//! the committed models and material are exactly what the pipeline makes of them.
#![expect(unsafe_code, reason = "meshoptimizer's encoders are C functions")]

// The FBX writer the importer's own tests use, so the plinth is written by the same code that
// the FBX fixtures are and there is one writer to keep right rather than two.
#[path = "../tests/fbx_support/mod.rs"]
mod fbx_support;

use std::f64::consts::PI;
use std::path::{Path, PathBuf};

use ackee_import::texture_set::{DetectOptions, MaterialRequest};
use ackee_import::{AutoLods, ImportRequest, ImportSettings, ModelSettings};
use fbx_support::{Builder, CENTIMETRES_Z_UP, box_mesh, node, s};
use serde_json::{Value, json};

fn main() {
    let assets = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../samples/import_gallery_assets")
        .canonicalize()
        .expect("samples/import_gallery_assets exists");
    let source = assets.join("source");
    let tiles = source.join("tiles");
    std::fs::create_dir_all(&tiles).unwrap();

    // The sources, as the other tools would have handed them over.
    write(&source.join("plinth.fbx"), &plinth_fbx());
    let (obj, mtl) = knot_obj();
    write(&source.join("knot.obj"), obj.as_bytes());
    write(&source.join("knot.mtl"), mtl.as_bytes());
    write(&source.join("vase.glb"), &vase_glb());
    for (suffix, bytes) in tile_maps() {
        write(&tiles.join(format!("gallery_tiles_{suffix}.png")), &bytes);
    }

    // What `ackee import --into models` makes of each model. The plinth keeps the file's own
    // units and up axis and the collision and levels it names, and merges its blocks by
    // material (`ackee import --merge`): it is one static prop, so two draws are better than
    // five, and merging bakes the file's turn from Z up into the vertices, which the engine
    // draws a static model by. The knot, which names no levels, has two made for it by the
    // simplifier.
    let models = assets.join("models");
    import(
        &assets,
        &source.join("plinth.fbx"),
        ImportSettings {
            merge_meshes: true,
            ..ImportSettings::default()
        },
    );
    import(
        &assets,
        &source.join("knot.obj"),
        ImportSettings {
            lods: Some(AutoLods {
                count: 2,
                ratio: 0.5,
            }),
            ..ImportSettings::default()
        },
    );
    import(&assets, &source.join("vase.glb"), ImportSettings::default());

    // And what it makes of the folder of maps.
    let sets = ackee_import::texture_set::detect_folder(&tiles, &DetectOptions::default())
        .expect("the tile maps are readable");
    assert_eq!(sets.len(), 1, "one set of maps: {sets:?}");
    let written = ackee_import::texture_set::write_material(
        &sets[0],
        &MaterialRequest {
            asset_root: Some(assets.clone()),
            overwrite: true,
            ..MaterialRequest::new(assets.join("textures"))
        },
    )
    .expect("the tile maps make a material");
    for note in &written.notes {
        println!("  tiles: {note}");
    }

    let mut total = 0;
    for dir in [&source, &tiles, &models, &assets.join("textures")] {
        let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().path())
            .filter(|p| p.is_file())
            .collect();
        files.sort();
        for file in files {
            let size = std::fs::metadata(&file).unwrap().len();
            total += size;
            println!(
                "{:>8} {}",
                size,
                file.strip_prefix(&assets).unwrap().display()
            );
        }
    }
    println!("{total:>8} bytes in all");
}

fn write(path: &Path, bytes: &[u8]) {
    std::fs::write(path, bytes).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
}

/// Imports one source into `models/`, as `ackee import <source> --into models` does.
///
/// The one thing done by hand afterwards is the source's path in the settings file. An import
/// writes it relative to the model only inside a project -- a folder with an `ackee.toml` --
/// and a sample's assets are shared by two projects and sit inside neither, so the importer
/// would record this machine's absolute path. Relative to the model is what it would have
/// written inside a project, and what `ackee_import::reimport` reads back just the same.
fn import(assets: &Path, source: &Path, settings: ImportSettings) {
    let models = assets.join("models");
    let imported = ackee_import::import(&ImportRequest {
        source: source.to_owned(),
        into: models.clone(),
        name: None,
        settings,
        overwrite: true,
        asset_root: Some(assets.to_owned()),
        tool_device: ackee_gpu_jobs::ToolDevice::Auto,
    })
    .unwrap_or_else(|e| panic!("{e}"));
    for warning in &imported.warnings {
        println!(
            "  {}: {warning}",
            source.file_name().unwrap().to_string_lossy()
        );
    }
    let path = &imported.settings_path;
    let mut model_settings =
        ModelSettings::parse(&std::fs::read_to_string(path).unwrap(), path).unwrap();
    let recorded = model_settings.import.as_mut().expect("an import section");
    recorded.source = format!(
        "../source/{}",
        source.file_name().unwrap().to_string_lossy()
    );
    write(
        path,
        model_settings.to_ron().replace("\r\n", "\n").as_bytes(),
    );
}

// ---------------------------------------------------------------------------------------------
// The plinth: an FBX in centimetres with Z up

/// The plinth's blocks in metres with Y up: a dark foot, a pale shaft and a pale cap, with a
/// moulding above the foot and one below the cap on the finest level. Its top is 1.06 m up,
/// which is where the level stands the exhibits.
const FOOT: ([f64; 3], [f64; 3]) = ([-0.32, 0.0, -0.32], [0.32, 0.08, 0.32]);
const SHAFT: ([f64; 3], [f64; 3]) = ([-0.24, 0.08, -0.24], [0.24, 0.98, 0.24]);
const CAP: ([f64; 3], [f64; 3]) = ([-0.3, 0.98, -0.3], [0.3, 1.06, 0.3]);
const FOOT_MOULDING: ([f64; 3], [f64; 3]) = ([-0.27, 0.08, -0.27], [0.27, 0.115, 0.27]);
const CAP_MOULDING: ([f64; 3], [f64; 3]) = ([-0.265, 0.95, -0.265], [0.265, 0.98, 0.265]);

/// The plinth as a 3ds Max or Blender user would export it for an engine that follows Unreal's
/// naming: `Plinth_LOD0` with its mouldings, `Plinth_LOD1` the same blocks without them, and
/// `UCX_Plinth_00` a box around the lot for physics. Built in metres with Y up and written in
/// the file's centimetres with Z up, so the import has a conversion to do.
fn plinth_fbx() -> Vec<u8> {
    let axes = CENTIMETRES_Z_UP;
    let units = 100.0 / axes.unit_scale;
    // Metres, Y up, facing +Z, into centimetres, Z up, facing -Y: (right, up, front) goes to
    // (right, -front, up). A proper rotation, so the faces keep their winding.
    let convert = |p: [f64; 3]| [p[0] * units, -p[2] * units, p[1] * units];
    let mut b = Builder::new(axes);

    let add_blocks = |b: &mut Builder, name: &str, blocks: Vec<(Mesh, i32)>| {
        let model = b.model(name, "Mesh", 0, [0.0; 3], [0.0; 3]);
        let mut positions = Vec::new();
        let mut polygons = Vec::new();
        let mut materials = Vec::new();
        for ((points, faces), material) in blocks {
            let base = positions.len() as i32;
            positions.extend(points.into_iter().map(convert));
            for face in faces {
                polygons.push(face.into_iter().map(|i| i + base).collect::<Vec<_>>());
                materials.push(material);
            }
        }
        b.geometry(
            model,
            name,
            &positions,
            &polygons,
            &fbx_support::QUAD_UVS,
            &materials,
        );
        model
    };

    // Every edge is chamfered on both levels: a bevel is what catches a line of light along an
    // edge, and the coarser level is what the camera sees from across the room.
    let lod0 = add_blocks(
        &mut b,
        "Plinth_LOD0",
        vec![
            (chamfered_box(FOOT.0, FOOT.1, 0.012), 1),
            (chamfered_box(FOOT_MOULDING.0, FOOT_MOULDING.1, 0.01), 0),
            (chamfered_box(SHAFT.0, SHAFT.1, 0.008), 0),
            (chamfered_box(CAP_MOULDING.0, CAP_MOULDING.1, 0.01), 0),
            (chamfered_box(CAP.0, CAP.1, 0.012), 0),
        ],
    );
    let lod1 = add_blocks(
        &mut b,
        "Plinth_LOD1",
        vec![
            (chamfered_box(FOOT.0, FOOT.1, 0.012), 1),
            (chamfered_box(SHAFT.0, SHAFT.1, 0.008), 0),
            (chamfered_box(CAP.0, CAP.1, 0.012), 0),
        ],
    );
    // 3ds Max's physical material, which the importer maps straight onto metallic and
    // roughness: honed limestone for the shaft and cap, black lacquer for the foot. One of
    // each, shared by both levels, as an exporter writes a material the two meshes both use.
    let limestone = b.max_pbr_material(lod0, "Limestone", [0.46, 0.44, 0.4], 0.0, 0.55);
    let lacquer = b.max_pbr_material(lod0, "Lacquer", [0.02, 0.02, 0.022], 0.0, 0.26);
    b.connect(limestone, lod1);
    b.connect(lacquer, lod1);

    // The hull is a mesh like any other in the file; its name is what makes it collision.
    let hull = b.model("UCX_Plinth_00", "Mesh", 0, [0.0; 3], [0.0; 3]);
    let (points, faces) = box_mesh(
        [FOOT.0[0], 0.0, FOOT.0[2]],
        [FOOT.1[0], CAP.1[1], FOOT.1[2]],
    );
    let points: Vec<[f64; 3]> = points.into_iter().map(convert).collect();
    b.geometry(
        hull,
        "UCX_Plinth_00",
        &points,
        &faces,
        &fbx_support::QUAD_UVS,
        &[0; 6],
    );

    let mut document = b.document(6);
    // Say who wrote the file, as an exporter does, rather than the tests' own name.
    if let Some(header) = document
        .nodes
        .iter_mut()
        .find(|n| n.name == "FBXHeaderExtension")
    {
        header.children.retain(|n| n.name != "Creator");
        header.children.push(node(
            "Creator",
            vec![s("make_import_gallery_assets (Ackee engine), CC0 1.0")],
            vec![],
        ));
    }
    document.binary()
}

/// Points and faces (counter-clockwise from outside).
type Mesh = (Vec<[f64; 3]>, Vec<Vec<i32>>);

/// A box from `min` to `max` with every edge bevelled `c` deep: six faces, twelve bevels and
/// eight corner triangles. The bevels are what catch a highlight along each edge, which is
/// the difference between a plinth and a grey box.
fn chamfered_box(min: [f64; 3], max: [f64; 3], c: f64) -> Mesh {
    let centre: [f64; 3] = std::array::from_fn(|k| (min[k] + max[k]) * 0.5);
    let half: [f64; 3] = std::array::from_fn(|k| (max[k] - min[k]) * 0.5);
    let signs = |corner: usize| [0, 1, 2].map(|k| if corner >> k & 1 == 1 { 1.0 } else { -1.0 });
    // Each corner has one point on each of the three faces that meet there, pulled back from
    // the other two by the chamfer: point `3 * corner + axis` lies on the face across `axis`.
    let mut points = Vec::new();
    for corner in 0..8 {
        let sign = signs(corner);
        for axis in 0..3 {
            points.push(std::array::from_fn(|k| {
                let reach = if k == axis { half[k] } else { half[k] - c };
                centre[k] + sign[k] * reach
            }));
        }
    }
    let mut faces = Vec::new();
    let mut face = |members: Vec<i32>, normal: [f64; 3]| {
        faces.push(counter_clockwise(&points, members, normal));
    };
    for axis in 0..3 {
        for side in [-1.0, 1.0] {
            let members = (0..8)
                .filter(|&corner| signs(corner)[axis] == side)
                .map(|corner| (3 * corner + axis) as i32)
                .collect();
            let mut normal = [0.0; 3];
            normal[axis] = side;
            face(members, normal);
        }
    }
    for (a, b) in [(0, 1), (1, 2), (0, 2)] {
        for side_a in [-1.0, 1.0] {
            for side_b in [-1.0, 1.0] {
                let mut members = Vec::new();
                for corner in 0..8 {
                    let sign = signs(corner);
                    if sign[a] == side_a && sign[b] == side_b {
                        members.push((3 * corner + a) as i32);
                        members.push((3 * corner + b) as i32);
                    }
                }
                let mut normal = [0.0; 3];
                normal[a] = side_a;
                normal[b] = side_b;
                face(members, normal);
            }
        }
    }
    for corner in 0..8 {
        let members = (0..3).map(|axis| (3 * corner + axis) as i32).collect();
        face(members, signs(corner));
    }
    (points, faces)
}

/// The corners of a flat convex face in counter-clockwise order seen from `normal`'s side.
fn counter_clockwise(points: &[[f64; 3]], mut members: Vec<i32>, normal: [f64; 3]) -> Vec<i32> {
    let length = normal.iter().map(|v| v * v).sum::<f64>().sqrt();
    let n = normal.map(|v| v / length);
    let count = members.len() as f64;
    let centre: [f64; 3] = std::array::from_fn(|k| {
        members.iter().map(|&i| points[i as usize][k]).sum::<f64>() / count
    });
    // Any direction across the face, and the one a quarter turn on from it about the normal.
    let first = points[members[0] as usize];
    let u = normalize(sub(first, centre));
    let v = cross(n, u);
    let angle = |i: &i32| {
        let d = sub(points[*i as usize], centre);
        dot(d, v).atan2(dot(d, u))
    };
    members.sort_by(|a, b| angle(a).total_cmp(&angle(b)));
    members
}

fn sub(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn normalize(a: [f64; 3]) -> [f64; 3] {
    let length = dot(a, a).sqrt();
    a.map(|v| v / length)
}

// ---------------------------------------------------------------------------------------------
// The knot: an OBJ with an MTL

/// A (2, 3) torus knot in gold, as OBJ and MTL text: positions and faces only, since OBJ's
/// normals are the part exporters most often leave out and the importer makes its own. The
/// MTL uses the PBR extension (`Pr`, `Pm`) that Blender writes, so the gold arrives as a metal
/// rather than as Phong's nearest guess.
fn knot_obj() -> (String, String) {
    const RINGS: usize = 144;
    const SIDES: usize = 12;
    let (big, small, tube) = (0.2, 0.08, 0.036);
    // Standing on its edge: the knot winds round the Z axis, which in OBJ's Y-up frame puts
    // the loops face on to a camera looking along Z, and its lowest point is at the origin.
    let curve = |t: f64| {
        let r = big + small * (3.0 * t).cos();
        [
            r * (2.0 * t).cos(),
            r * (2.0 * t).sin(),
            small * (3.0 * t).sin(),
        ]
    };
    let lift = big + small + tube;
    let mut text = String::from(
        "# A (2, 3) torus knot, written by make_import_gallery_assets for the Ackee engine.\n\
         # CC0 1.0: no rights reserved.\n\
         mtllib knot.mtl\no Knot\n",
    );
    for ring in 0..RINGS {
        let t = ring as f64 / RINGS as f64 * 2.0 * PI;
        // The Frenet frame, from the curve's first two derivatives by central differences:
        // the knot's curvature never vanishes, so it is defined all the way round.
        let h = 1e-4;
        let (before, at, after) = (curve(t - h), curve(t), curve(t + h));
        let tangent = normalize(sub(after, before));
        let bend = [0, 1, 2].map(|k| after[k] - 2.0 * at[k] + before[k]);
        let normal = normalize(sub(bend, tangent.map(|v| v * dot(bend, tangent))));
        let binormal = cross(tangent, normal);
        for side in 0..SIDES {
            let a = side as f64 / SIDES as f64 * 2.0 * PI;
            let p: [f64; 3] = std::array::from_fn(|k| {
                at[k] + tube * (a.cos() * normal[k] + a.sin() * binormal[k])
            });
            text += &format!("v {:.5} {:.5} {:.5}\n", p[0], p[1] + lift, p[2]);
        }
    }
    text += "usemtl Gold\n";
    let index = |ring: usize, side: usize| (ring % RINGS) * SIDES + side % SIDES + 1;
    for ring in 0..RINGS {
        for side in 0..SIDES {
            // Round the tube first and along it second: with (tangent, normal, binormal)
            // right-handed that is counter-clockwise from outside.
            text += &format!(
                "f {} {} {} {}\n",
                index(ring, side),
                index(ring, side + 1),
                index(ring + 1, side + 1),
                index(ring + 1, side)
            );
        }
    }
    let mtl = "# The knot's gold, written by make_import_gallery_assets for the Ackee engine.\n\
               # CC0 1.0: no rights reserved.\n\
               newmtl Gold\n\
               Kd 1.000 0.766 0.336\n\
               Pr 0.24\n\
               Pm 1.0\n"
        .to_owned();
    (text, mtl)
}

// ---------------------------------------------------------------------------------------------
// The vase: a glTF compressed with EXT_meshopt_compression

/// The vase's outline, `(height, radius)` in metres, which the surface is turned from.
const OUTLINE: [(f64, f64); 10] = [
    (0.0, 0.066),
    (0.025, 0.07),
    (0.1, 0.118),
    (0.19, 0.142),
    (0.28, 0.124),
    (0.36, 0.078),
    (0.42, 0.054),
    (0.47, 0.058),
    (0.51, 0.074),
    (0.53, 0.08),
];

/// The outline's radius at `y`, through the points above by Catmull-Rom.
fn outline(y: f64) -> f64 {
    let last = OUTLINE.len() - 1;
    let segment = (0..last)
        .find(|&i| y <= OUTLINE[i + 1].0)
        .unwrap_or(last - 1);
    let at = |i: isize| OUTLINE[i.clamp(0, last as isize) as usize];
    let i = segment as isize;
    let (p0, p1, p2, p3) = (at(i - 1), at(i), at(i + 1), at(i + 2));
    let t = ((y - p1.0) / (p2.0 - p1.0)).clamp(0.0, 1.0);
    let (t2, t3) = (t * t, t * t * t);
    0.5 * (2.0 * p1.1
        + (-p0.1 + p2.1) * t
        + (2.0 * p0.1 - 5.0 * p1.1 + 4.0 * p2.1 - p3.1) * t2
        + (-p0.1 + 3.0 * p1.1 - 3.0 * p2.1 + p3.1) * t3)
}

/// A fluted vase in a teal glaze, turned from [`OUTLINE`], as gltf-transform's `meshopt`
/// command would leave it: every vertex stream and the index buffer in meshoptimizer's
/// encoding, normals octahedral-filtered into bytes (which needs `KHR_mesh_quantization` too),
/// texture coordinates exponential-filtered, and a fallback buffer with no data in it, so a
/// loader that cannot decode the extension has nothing to fall back on.
fn vase_glb() -> Vec<u8> {
    const SIDES: usize = 40;
    const FLUTES: f64 = 10.0;
    // The path the lathe follows: up the outside, over the lip and down the inside to a
    // floor, each point with whether the flutes are cut into it.
    let mut path: Vec<(f64, f64, f64)> = Vec::new();
    let outside = 34;
    for i in 0..=outside {
        let y = OUTLINE[OUTLINE.len() - 1].0 * i as f64 / outside as f64;
        // The flutes run up the belly and fade out at the foot and the neck.
        let flute = ((y - 0.03) / 0.33).clamp(0.0, 1.0);
        let flute = (flute * PI).sin().powi(2);
        path.push((outline(y), y, flute));
    }
    let top = OUTLINE[OUTLINE.len() - 1];
    path.push((top.1 - 0.003, top.0 + 0.004, 0.0));
    path.push((top.1 - 0.008, top.0, 0.0));
    for i in 1..=6 {
        let y = top.0 - 0.02 * i as f64;
        path.push((outline(y) - 0.008, y, 0.0));
    }
    let floor = top.0 - 0.13;
    path.push((0.0, floor, 0.0));

    // A grid of points without the seam, for the normals, which are area-weighted face normals
    // so the flutes shade as the shape they are.
    let rows = path.len();
    let point = |row: usize, side: usize| -> [f64; 3] {
        let (r, y, flute) = path[row];
        let a = side as f64 / SIDES as f64 * 2.0 * PI;
        let r = r * (1.0 - 0.045 * flute * (0.5 - 0.5 * (FLUTES * a).cos()));
        [r * a.cos(), y, r * a.sin()]
    };
    let mut normals = vec![[0.0f64; 3]; rows * SIDES];
    for row in 0..rows - 1 {
        for side in 0..SIDES {
            let corners = [
                (row, side),
                (row + 1, side),
                (row + 1, (side + 1) % SIDES),
                (row, (side + 1) % SIDES),
            ];
            let [a, b, c, d] = corners.map(|(r, s)| point(r, s));
            // Up the path then round it: see the note on the triangles below.
            let n = cross(sub(c, a), sub(d, b));
            for (r, s) in corners {
                let slot = &mut normals[r * SIDES + s];
                *slot = [0, 1, 2].map(|k| slot[k] + n[k]);
            }
        }
    }

    // With the seam: one more column, a copy of the first, with the coordinates wrapped.
    let columns = SIDES + 1;
    let mut positions = Vec::new();
    let mut normal_out = Vec::new();
    let mut uvs = Vec::new();
    let length: f64 = path
        .windows(2)
        .map(|w| ((w[1].0 - w[0].0).powi(2) + (w[1].1 - w[0].1).powi(2)).sqrt())
        .sum();
    let mut along = 0.0;
    for row in 0..rows {
        if row > 0 {
            along += ((path[row].0 - path[row - 1].0).powi(2)
                + (path[row].1 - path[row - 1].1).powi(2))
            .sqrt();
        }
        for column in 0..columns {
            let side = column % SIDES;
            positions.push(point(row, side).map(|v| v as f32));
            let n = normals[row * SIDES + side];
            let n = if dot(n, n) > 0.0 {
                normalize(n)
            } else {
                // The floor's centre, where every face around it is a sliver: straight up.
                [0.0, 1.0, 0.0]
            };
            normal_out.push(n.map(|v| v as f32));
            uvs.push([
                (column as f64 / SIDES as f64) as f32,
                (along / length) as f32,
            ]);
        }
    }
    // Up the path (row) then round it (side): the cross of those two runs along the outline's
    // normal for a path going up the outside and into the pot on the way back down, which is
    // counter-clockwise from the side each surface is seen from.
    let mut indices: Vec<u32> = Vec::new();
    for row in 0..rows - 1 {
        for column in 0..SIDES {
            let at = |r: usize, c: usize| (r * columns + c) as u32;
            let (a, b, c, d) = (
                at(row, column),
                at(row + 1, column),
                at(row + 1, column + 1),
                at(row, column + 1),
            );
            indices.extend([a, b, c, a, c, d]);
        }
    }
    let count = positions.len();

    let position_bytes: Vec<u8> = positions
        .iter()
        .flatten()
        .flat_map(|c| c.to_le_bytes())
        .collect();
    let normal_input: Vec<f32> = normal_out
        .iter()
        .flat_map(|n| [n[0], n[1], n[2], 0.0])
        .collect();
    let uv_input: Vec<f32> = uvs.iter().flatten().copied().collect();
    let mut normal_bytes = vec![0u8; count * 4];
    let mut uv_bytes = vec![0u8; count * 8];
    // SAFETY: each destination holds `count * stride` bytes, and each input `count` vectors of
    // the four (or two) floats the filter reads.
    unsafe {
        meshopt::ffi::meshopt_encodeFilterOct(
            normal_bytes.as_mut_ptr().cast(),
            count,
            4,
            8,
            normal_input.as_ptr(),
        );
        meshopt::ffi::meshopt_encodeFilterExp(
            uv_bytes.as_mut_ptr().cast(),
            count,
            8,
            15,
            uv_input.as_ptr(),
            meshopt::ffi::meshopt_EncodeExpMode_meshopt_EncodeExpSeparate,
        );
    }
    let encoded_indices = meshopt::encode_index_buffer(&indices, count).unwrap();
    let streams = [
        (
            meshopt_vertices(&position_bytes, count, 12),
            12,
            count,
            "ATTRIBUTES",
            "NONE",
        ),
        (
            meshopt_vertices(&normal_bytes, count, 4),
            4,
            count,
            "ATTRIBUTES",
            "OCTAHEDRAL",
        ),
        (
            meshopt_vertices(&uv_bytes, count, 8),
            8,
            count,
            "ATTRIBUTES",
            "EXPONENTIAL",
        ),
        (encoded_indices, 2, indices.len(), "TRIANGLES", "NONE"),
    ];
    let mut bin = Vec::new();
    let mut fallback = 0;
    let mut views = Vec::new();
    for (data, stride, count, mode, filter) in &streams {
        bin.resize(bin.len().next_multiple_of(4), 0);
        let offset = bin.len();
        bin.extend_from_slice(data);
        let byte_length = count * stride;
        let mut view = json!({
            "buffer": 1,
            "byteOffset": fallback,
            "byteLength": byte_length,
            "extensions": { "EXT_meshopt_compression": {
                "buffer": 0, "byteOffset": offset, "byteLength": data.len(),
                "byteStride": stride, "count": count, "mode": mode, "filter": filter,
            }},
        });
        if *mode == "ATTRIBUTES" {
            view["byteStride"] = json!(stride);
        }
        views.push(view);
        fallback = (fallback + byte_length).next_multiple_of(4);
    }
    let mut min = [f32::MAX; 3];
    let mut max = [f32::MIN; 3];
    for p in &positions {
        for k in 0..3 {
            min[k] = min[k].min(p[k]);
            max[k] = max[k].max(p[k]);
        }
    }
    let document = json!({
        "asset": {
            "version": "2.0",
            "generator": "make_import_gallery_assets (Ackee engine)",
            "copyright": "CC0 1.0, made for the Ackee engine",
        },
        "extensionsUsed": ["EXT_meshopt_compression", "KHR_mesh_quantization"],
        "extensionsRequired": ["EXT_meshopt_compression", "KHR_mesh_quantization"],
        "scene": 0,
        "scenes": [{ "nodes": [0] }],
        "nodes": [{ "name": "Vase", "mesh": 0 }],
        "meshes": [{ "name": "Vase", "primitives": [{
            "attributes": { "POSITION": 0, "NORMAL": 1, "TEXCOORD_0": 2 },
            "indices": 3,
            "material": 0,
        }]}],
        "materials": [{
            "name": "Glaze",
            "pbrMetallicRoughness": {
                "baseColorFactor": [0.018, 0.16, 0.19, 1.0],
                "metallicFactor": 0.0,
                "roughnessFactor": 0.14,
            },
        }],
        "accessors": [
            { "bufferView": 0, "componentType": 5126, "count": count, "type": "VEC3",
              "min": min, "max": max },
            { "bufferView": 1, "componentType": 5120, "normalized": true, "count": count,
              "type": "VEC3" },
            { "bufferView": 2, "componentType": 5126, "count": count, "type": "VEC2" },
            { "bufferView": 3, "componentType": 5123, "count": indices.len(),
              "type": "SCALAR" },
        ],
        "bufferViews": views,
        "buffers": [
            { "byteLength": bin.len().next_multiple_of(4) },
            { "byteLength": fallback,
              "extensions": { "EXT_meshopt_compression": { "fallback": true } } },
        ],
    });
    glb(&document, &bin)
}

/// One vertex stream in meshoptimizer's encoding, at the version the extension allows.
fn meshopt_vertices(data: &[u8], count: usize, stride: usize) -> Vec<u8> {
    // SAFETY: the buffer is sized by meshoptimizer's own bound and `data` holds
    // `count * stride` bytes.
    unsafe {
        let bound = meshopt::ffi::meshopt_encodeVertexBufferBound(count, stride);
        let mut out = vec![0u8; bound];
        let size = meshopt::ffi::meshopt_encodeVertexBufferLevel(
            out.as_mut_ptr(),
            out.len(),
            data.as_ptr().cast(),
            count,
            stride,
            2,
            0,
        );
        assert!(size > 0, "meshoptimizer could not encode a stream");
        out.truncate(size);
        out
    }
}

/// A `.glb` from a JSON document and its binary chunk.
fn glb(document: &Value, bin: &[u8]) -> Vec<u8> {
    let mut text = serde_json::to_vec(document).unwrap();
    text.resize(text.len().next_multiple_of(4), b' ');
    let mut bin = bin.to_vec();
    bin.resize(bin.len().next_multiple_of(4), 0);
    let mut out = Vec::new();
    out.extend_from_slice(b"glTF");
    out.extend_from_slice(&2u32.to_le_bytes());
    out.extend_from_slice(&((12 + 8 + text.len() + 8 + bin.len()) as u32).to_le_bytes());
    out.extend_from_slice(&(text.len() as u32).to_le_bytes());
    out.extend_from_slice(b"JSON");
    out.extend_from_slice(&text);
    out.extend_from_slice(&(bin.len() as u32).to_le_bytes());
    out.extend_from_slice(b"BIN\0");
    out.extend_from_slice(&bin);
    out
}

// ---------------------------------------------------------------------------------------------
// The tiles: a PBR texture set in Poly Haven's naming

/// Texels on a side of every map.
const TEXELS: u32 = 256;
/// Tiles on a side of the texture. The level repeats the texture every two metres, so a tile
/// is half a metre.
const TILES: u32 = 4;

/// A hash of a few integers to `[0, 1)`: the same everywhere, which is all the randomness
/// here needs to be.
fn hash(values: &[u32]) -> f64 {
    let mut h: u64 = 0x9e37_79b9_7f4a_7c15;
    for &v in values {
        h ^= u64::from(v);
        h = h.wrapping_mul(0xbf58_476d_1ce4_e5b9);
        h ^= h >> 31;
        h = h.wrapping_mul(0x94d0_49bb_1331_11eb);
        h ^= h >> 29;
    }
    (h >> 11) as f64 / (1u64 << 53) as f64
}

/// Smooth value noise in `[-1, 1]` with `cells` lattice cells across the texture, wrapping at
/// its edges so the texture tiles.
fn noise(x: f64, y: f64, cells: u32, seed: u32) -> f64 {
    let scale = f64::from(cells) / f64::from(TEXELS);
    let (fx, fy) = (x * scale, y * scale);
    let (ix, iy) = (fx.floor(), fy.floor());
    let (tx, ty) = (fx - ix, fy - iy);
    let smooth = |t: f64| t * t * (3.0 - 2.0 * t);
    let (sx, sy) = (smooth(tx), smooth(ty));
    let lattice = |dx: f64, dy: f64| {
        let wrap = |v: f64| (v as i64).rem_euclid(i64::from(cells)) as u32;
        hash(&[wrap(ix + dx), wrap(iy + dy), seed]) * 2.0 - 1.0
    };
    let top = lattice(0.0, 0.0) + (lattice(1.0, 0.0) - lattice(0.0, 0.0)) * sx;
    let bottom = lattice(0.0, 1.0) + (lattice(1.0, 1.0) - lattice(0.0, 1.0)) * sx;
    top + (bottom - top) * sy
}

/// What every texel of the tiles is: its height (0 the grout's floor, 1 a tile's face), how
/// far it is onto a tile's face (0 in the grout, 1 past the bevel), and which tile it is on.
fn tile_texel(x: u32, y: u32) -> (f64, f64, [u32; 2]) {
    let size = TEXELS / TILES;
    let tile = [x / size, y / size];
    let (u, v) = (f64::from(x % size) + 0.5, f64::from(y % size) + 0.5);
    let size = f64::from(size);
    let edge = u.min(size - u).min(v).min(size - v);
    // At half a metre a tile, grout two and a half centimetres wide between two tiles and a
    // bevel of two.
    let (grout, bevel) = (1.6, 2.6);
    let onto = ((edge - grout) / bevel).clamp(0.0, 1.0);
    let onto = onto * onto * (3.0 - 2.0 * onto);
    // Each tile sits a little proud or a little low, and its face is not quite flat.
    let proud = 0.94 + 0.06 * hash(&[tile[0], tile[1], 7]);
    let wave = 0.02 * noise(f64::from(x), f64::from(y), 16, 3);
    let height = 0.3 + (proud - 0.3 + wave) * onto;
    (height, onto, tile)
}

/// The five maps of the set, by Poly Haven's suffixes: `diff`, `nor_dx`, `rough`, `ao` and
/// `disp`, each a PNG.
fn tile_maps() -> Vec<(&'static str, Vec<u8>)> {
    let n = TEXELS;
    let mut heights = vec![0.0; (n * n) as usize];
    let mut colour = image::RgbImage::new(n, n);
    let mut rough = image::GrayImage::new(n, n);
    let mut occlusion = image::GrayImage::new(n, n);
    let mut height_map = image::GrayImage::new(n, n);
    let byte = |v: f64| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    for y in 0..n {
        for x in 0..n {
            let (height, onto, tile) = tile_texel(x, y);
            heights[(y * n + x) as usize] = height;
            let (fx, fy) = (f64::from(x), f64::from(y));
            // Slate, warm and dark, each tile its own shade of it, clouded a little.
            let shade = hash(&[tile[0], tile[1], 1]);
            let cloud = 0.6 * noise(fx, fy, 8, 11) + 0.4 * noise(fx, fy, 32, 12);
            let stone = [
                0.40 - 0.07 * shade + 0.03 * cloud,
                0.375 - 0.07 * shade + 0.028 * cloud,
                0.345 - 0.065 * shade + 0.026 * cloud,
            ];
            let grout_tone = 0.5 + 0.02 * noise(fx, fy, 64, 13);
            let grout = [grout_tone, grout_tone * 0.96, grout_tone * 0.9];
            let rgb: [f64; 3] = std::array::from_fn(|k| grout[k] + (stone[k] - grout[k]) * onto);
            colour.put_pixel(x, y, image::Rgb(rgb.map(byte)));
            // Honed rather than polished: rough enough to spread a highlight, smooth enough to
            // hold one. The grout is dull.
            let face = 0.3 + 0.1 * hash(&[tile[0], tile[1], 2]) + 0.05 * cloud;
            rough.put_pixel(x, y, image::Luma([byte(0.92 + (face - 0.92) * onto)]));
            occlusion.put_pixel(x, y, image::Luma([byte(0.55 + 0.45 * onto)]));
            height_map.put_pixel(x, y, image::Luma([byte(height)]));
        }
    }
    // The normals come from the heights by central differences, wrapping at the edges. A
    // DirectX map, as Unreal and Substance's DirectX presets write them: green points down the
    // texture, which is the other way up from glTF, and the importer's side-car turns it over.
    let mut normal = image::RgbImage::new(n, n);
    let at = |x: i64, y: i64| {
        let (x, y) = (x.rem_euclid(i64::from(n)), y.rem_euclid(i64::from(n)));
        heights[(y * i64::from(n) + x) as usize]
    };
    let strength = 3.5;
    for y in 0..n {
        for x in 0..n {
            let (xi, yi) = (i64::from(x), i64::from(y));
            let across = (at(xi + 1, yi) - at(xi - 1, yi)) * 0.5;
            let down = (at(xi, yi + 1) - at(xi, yi - 1)) * 0.5;
            // OpenGL's green is the slope up the texture, which is minus the slope down it;
            // DirectX's is its negation.
            let opengl = normalize([-across * strength, down * strength, 1.0]);
            let directx = [opengl[0], -opengl[1], opengl[2]];
            normal.put_pixel(x, y, image::Rgb(directx.map(|v| byte(v * 0.5 + 0.5))));
        }
    }
    let png = |image: image::DynamicImage| {
        let mut bytes = std::io::Cursor::new(Vec::new());
        image
            .write_to(&mut bytes, image::ImageFormat::Png)
            .expect("writing a PNG into memory cannot fail");
        bytes.into_inner()
    };
    vec![
        ("diff", png(colour.into())),
        ("nor_dx", png(normal.into())),
        ("rough", png(rough.into())),
        ("ao", png(occlusion.into())),
        ("disp", png(height_map.into())),
    ]
}
