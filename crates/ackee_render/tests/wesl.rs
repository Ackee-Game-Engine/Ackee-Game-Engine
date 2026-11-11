//! WESL shader modules (Phase 92): the WESL path beside the preprocessor, its cache and hot
//! reload, its errors, and the contract that moving a shader to WESL changes nothing naga reads.
//!
//! And the built-in shaders compiled when the crate is built (`build.rs`): every build the same
//! as the run-time compiler's, and every feature set the renderer asks for among them.
//!
//! No GPU is needed except by the frame tests, which skip without one unless
//! `ACKEE_REQUIRE_GPU=1` is set.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use ackee_render::shader::modules::{self, top_level_items};
use ackee_render::shader::{
    BUILTIN_SHADERS, Compiled, SHADER_FEATURES, ShaderError, ShaderSources, checked_feature_sets,
    features, precompiled, preprocess, shader_names, wesl_compiles,
};

/// A scratch directory of its own for each test.
fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("ackee-wesl-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn write(dir: &Path, file: &str, text: &str) {
    let path = dir.join(file);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

/// naga's own WGSL for a module: its IR written out, the same for any two sources that parse
/// and validate to the same module (spans aside).
fn ir(source: &str) -> Result<String, String> {
    let module = naga::front::wgsl::parse_str(source).map_err(|e| e.emit_to_string(source))?;
    let info = naga::valid::Validator::new(
        naga::valid::ValidationFlags::all(),
        naga::valid::Capabilities::all(),
    )
    .validate(&module)
    .map_err(|e| e.emit_to_string(source))?;
    naga::back::wgsl::write_string(&module, &info, naga::back::wgsl::WriterFlags::empty())
        .map_err(|e| e.to_string())
}

const TWIN_WGSL: &str = "#include \"lib/light.wgsl\"

struct Out {
    @builtin(position) position: vec4<f32>,
#ifdef TIER_FULL
    @location(0) colour: vec4<f32>,
#endif
}

@vertex
fn vs_main(@builtin(vertex_index) index: u32) -> Out {
    var out: Out;
    out.position = vec4<f32>(f32(index), 0.0, 0.0, 1.0);
#ifdef TIER_FULL
    out.colour = vec4<f32>(light(0.5), 1.0);
#endif
    return out;
}
";

const TWIN_LIB_WGSL: &str = "// The light.
fn light(x: f32) -> vec3<f32> {
#ifdef DEPTH_PACKED
    return vec3<f32>(x * 0.5);
#else
    return vec3<f32>(x);
#endif
}
";

const TWIN_WESL: &str = "import package::lib::light::light;

struct Out {
    @builtin(position) position: vec4<f32>,
    @if(TIER_FULL)
    @location(0) colour: vec4<f32>,
}

@vertex
fn vs_main(@builtin(vertex_index) index: u32) -> Out {
    var out: Out;
    out.position = vec4<f32>(f32(index), 0.0, 0.0, 1.0);
    @if(TIER_FULL)
    out.colour = vec4<f32>(light(0.5), 1.0);
    return out;
}
";

const TWIN_LIB_WESL: &str = "// The light.
fn light(x: f32) -> vec3<f32> {
    @if(DEPTH_PACKED)
    return vec3<f32>(x * 0.5);
    @else
    return vec3<f32>(x);
}
";

/// A `.wesl` shader and its `.wgsl` twin give naga the same text, so the same module, for every
/// feature set; and in a directory the `.wesl` one is what gets built.
#[test]
fn a_wesl_shader_and_its_wgsl_twin_compile_to_the_same_module() {
    let legacy = scratch("twin-legacy");
    write(&legacy, "twin.wgsl", TWIN_WGSL);
    write(&legacy, "lib/light.wgsl", TWIN_LIB_WGSL);
    let modern = scratch("twin-wesl");
    write(&modern, "twin.wesl", TWIN_WESL);
    write(&modern, "lib/light.wesl", TWIN_LIB_WESL);
    let legacy = ShaderSources::Directory(legacy);
    let modern = ShaderSources::Directory(modern);
    assert_eq!(legacy.wesl_module("twin.wgsl"), None);
    assert_eq!(
        modern.wesl_module("twin.wgsl").as_deref(),
        Some("twin.wesl")
    );
    for features in [
        &[][..],
        &["TIER_FULL"],
        &["DEPTH_PACKED"],
        &["TIER_FULL", "DEPTH_PACKED"],
    ] {
        let old = legacy.build("twin.wgsl", features).unwrap();
        let new = modern.build("twin.wgsl", features).unwrap();
        assert_eq!(new, old, "{features:?}");
        assert_eq!(ir(&new).unwrap(), ir(&old).unwrap());
    }
}

/// Editing a module rebuilds the shaders that import it, directly or not, and only those.
#[test]
fn hot_reloading_a_module_rebuilds_the_shaders_that_import_it_and_only_those() {
    let dir = scratch("reload");
    write(&dir, "lib/a.wesl", "fn a() -> f32 { return 1.0; }\n");
    write(
        &dir,
        "lib/b.wesl",
        "import package::lib::a::a;\nfn b() -> f32 { return a(); }\n",
    );
    write(&dir, "lib/c.wesl", "fn c() -> f32 { return 2.0; }\n");
    let entry = |import: &str, call: &str| {
        format!(
            "import {import};\n@fragment\nfn fs() -> @location(0) vec4<f32> {{ return vec4<f32>({call}); }}\n"
        )
    };
    write(&dir, "uses_b.wesl", &entry("package::lib::b::b", "b()"));
    write(&dir, "uses_c.wesl", &entry("package::lib::c::c", "c()"));
    let sources = ShaderSources::Directory(dir.clone());
    let build = |name: &str| sources.build(name, &[]).unwrap();
    let compiles = || wesl_compiles();

    let (b0, c0) = (build("uses_b.wgsl"), build("uses_c.wgsl"));
    let start = compiles();
    assert_eq!(
        (build("uses_b.wgsl"), build("uses_c.wgsl")),
        (b0.clone(), c0.clone())
    );
    assert_eq!(compiles(), start, "nothing changed, nothing compiled");

    // `a` is imported by `b`, which `uses_b` imports: `uses_b` rebuilds, `uses_c` does not.
    write(&dir, "lib/a.wesl", "fn a() -> f32 { return 3.0; }\n");
    let b1 = build("uses_b.wgsl");
    assert!(b1.contains("return 3.0;") && b1 != b0);
    assert_eq!(compiles(), start + 1);
    assert_eq!(build("uses_c.wgsl"), c0);
    assert_eq!(
        compiles(),
        start + 1,
        "a shader that does not import `a` is not rebuilt"
    );
    assert_eq!(ir(&b1).map(|_| ()), Ok(()));
    std::fs::remove_dir_all(dir).unwrap();
}

/// A module that is not there, and an import cycle, are reported at the `import` that names
/// them, with its file and line.
#[test]
fn a_missing_module_or_an_import_cycle_is_reported_where_it_is_named() {
    let dir = scratch("errors");
    write(
        &dir,
        "missing.wesl",
        "// A shader.\nimport package::lib::fine::fine;\nimport package::lib::nope::thing;\n@fragment\nfn fs() -> @location(0) vec4<f32> { return vec4<f32>(thing() + fine()); }\n",
    );
    write(&dir, "lib/fine.wesl", "fn fine() -> f32 { return 1.0; }\n");
    write(
        &dir,
        "cycle.wesl",
        "import package::lib::x::x;\n@fragment\nfn fs() -> @location(0) vec4<f32> { return vec4<f32>(x()); }\n",
    );
    write(
        &dir,
        "lib/x.wesl",
        "import package::lib::y::y;\nconst X: f32 = 1.0;\nfn x() -> f32 { return y(); }\n",
    );
    write(
        &dir,
        "lib/y.wesl",
        "// y needs x's constant.\nimport package::lib::x::X;\nfn y() -> f32 { return X; }\n",
    );
    write(&dir, "lib/item.wesl", "fn there() -> f32 { return 1.0; }\n");
    write(
        &dir,
        "no_item.wesl",
        "import package::lib::item::not_there;\n@fragment\nfn fs() -> @location(0) vec4<f32> { return vec4<f32>(not_there()); }\n",
    );
    let sources = ShaderSources::Directory(dir.clone());
    let error = |name: &str| sources.build(name, &[]).unwrap_err();

    let missing = error("missing.wgsl");
    assert_eq!(
        (missing.file.as_str(), missing.line),
        ("missing.wesl", 3),
        "{missing}"
    );
    assert!(missing.message.contains("lib/nope.wesl"), "{missing}");

    let cycle = error("cycle.wgsl");
    assert_eq!(
        (cycle.file.as_str(), cycle.line),
        ("lib/y.wesl", 2),
        "{cycle}"
    );
    assert!(
        cycle
            .message
            .contains("lib/x.wesl -> lib/y.wesl -> lib/x.wesl"),
        "{cycle}"
    );

    let no_item = error("no_item.wgsl");
    assert_eq!(
        (no_item.file.as_str(), no_item.line),
        ("no_item.wesl", 1),
        "{no_item}"
    );
    assert!(no_item.message.contains("not_there"), "{no_item}");

    // A syntax error is reported in the module that has it, at its line and column.
    write(
        &dir,
        "lib/fine.wesl",
        "fn fine() -> f32 {\n    return 1.0 +;\n}\n",
    );
    write(
        &dir,
        "fine.wesl",
        "import package::lib::fine::fine;\n@fragment\nfn fs() -> @location(0) vec4<f32> { return vec4<f32>(fine()); }\n",
    );
    let syntax = error("fine.wgsl");
    assert_eq!(
        (syntax.file.as_str(), syntax.line),
        ("lib/fine.wesl", 2),
        "{syntax}"
    );
    assert!(syntax.column > 0, "{syntax}");
    std::fs::remove_dir_all(dir).unwrap();
}

/// Two engine modules may not declare the same name: they share one scope in the output.
#[test]
fn two_modules_declaring_one_name_are_refused_with_both_files() {
    let dir = scratch("duplicate");
    write(&dir, "lib/a.wesl", "fn same() -> f32 { return 1.0; }\n");
    write(
        &dir,
        "lib/b.wesl",
        "fn bee() -> f32 { return 2.0; }\nfn same() -> f32 { return 2.0; }\n",
    );
    write(
        &dir,
        "both.wesl",
        "import package::lib::a::same;\nimport package::lib::b::bee;\n@fragment\nfn fs() -> @location(0) vec4<f32> { return vec4<f32>(same() + bee()); }\n",
    );
    let sources = ShaderSources::Directory(dir.clone());
    let error = sources.build("both.wgsl", &[]).unwrap_err();
    assert_eq!(
        (error.file.as_str(), error.line),
        ("lib/b.wesl", 2),
        "{error}"
    );
    assert!(error.message.contains("lib/a.wesl"), "{error}");

    // Nor may an item be renamed, or named by its path in code: either would reach naga as
    // written.
    write(
        &dir,
        "renamed.wesl",
        "// A shader.\nimport package::lib::b::bee as b;\n@fragment\nfn fs() -> @location(0) vec4<f32> { return vec4<f32>(b()); }\n",
    );
    let renamed = sources.build("renamed.wgsl", &[]).unwrap_err();
    assert_eq!(
        (renamed.file.as_str(), renamed.line),
        ("renamed.wesl", 2),
        "{renamed}"
    );
    write(
        &dir,
        "qualified.wesl",
        "@fragment\nfn fs() -> @location(0) vec4<f32> {\n    return vec4<f32>(package::lib::b::bee());\n}\n",
    );
    let qualified = sources.build("qualified.wgsl", &[]).unwrap_err();
    assert_eq!(
        (qualified.file.as_str(), qualified.line),
        ("qualified.wesl", 3),
        "{qualified}"
    );
    std::fs::remove_dir_all(dir).unwrap();
}

// ---------------------------------------------------------------------------------------------
// The move: every shader against the build before it.
// ---------------------------------------------------------------------------------------------

/// The features the renderer can pass, and the ones single passes add (`renderer.rs`'s
/// `shader_defines`, and the `with_defines` call sites).
const AXES: &[&str] = &[
    "TIER_FULL",
    "DEPTH_PACKED",
    "RAY_QUERY",
    "MEGA_GEOMETRY",
    "OPACITY_MICROMAPS",
    "MESH_SHADERS",
    "EXPOSURE_COMPUTE",
    "TEXTURE_FEEDBACK",
    "EARLY_FEEDBACK",
    "DEFERRED",
    "OBJECT_IDS",
    "RR_GUIDES",
    "SOFTWARE_WIDE",
    "ATMOSPHERE_TRANSMITTANCE",
    "ATMOSPHERE_MULTISCATTER",
    "ATMOSPHERE_SKY_VIEW",
    "WATER_REFRACTION",
    // With a graph material's generated code (see `graph_code`).
    "MATERIAL_GRAPH",
];

/// A graph material's generated code for a tier (`generated/material_graph.wgsl`, Phase 74):
/// the lit and the masked templates drawn as graphs, the two kinds of pass the shaders branch
/// on.
fn graph_code(full: bool) -> Vec<String> {
    use ackee_material::template::{TemplateKind, TemplateMaterial, template_graph};
    [TemplateKind::Lit, TemplateKind::Masked]
        .into_iter()
        .map(|kind| {
            let material = TemplateMaterial {
                kind,
                maps: [
                    true, true, true, true, true, false, false, false, false, false,
                ],
                ..Default::default()
            };
            let graph = template_graph(&material).unwrap();
            let switches = std::collections::BTreeMap::new();
            ackee_material::compile_material(
                &graph,
                ackee_material::CompileOptions {
                    tier: if full {
                        ackee_material::Tier::Full
                    } else {
                        ackee_material::Tier::Downlevel
                    },
                    switches: &switches,
                    loader: &|p| Err(format!("no `{p}`")),
                },
            )
            .unwrap()
            .wgsl
        })
        .collect()
}

const GENERATED: &str = "generated/material_graph.wgsl";

/// The names a legacy shader's files test, by following its includes.
fn tested_names(load: &dyn Fn(&str) -> Option<String>, name: &str) -> BTreeSet<String> {
    let mut seen = vec![name.to_owned()];
    let mut names = BTreeSet::new();
    let mut i = 0;
    while i < seen.len() {
        if let Some(text) = load(&seen[i]) {
            for line in text.lines() {
                let line = line.trim();
                for directive in ["#ifdef ", "#ifndef "] {
                    if let Some(rest) = line.strip_prefix(directive) {
                        names.insert(rest.trim().to_owned());
                    }
                }
                if let Some(rest) = line.strip_prefix("#include ") {
                    let file = rest.trim().trim_matches('"').to_owned();
                    if !seen.contains(&file) {
                        seen.push(file);
                    }
                }
            }
        }
        i += 1;
    }
    names
}

/// How a shader compared with the build before it, at one feature set, best first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Same {
    /// The WGSL text naga reads is byte-identical.
    Text,
    /// The text differs (comments, blank lines, parentheses) but what naga writes from it for
    /// the GPU -- SPIR-V for Vulkan, HLSL for Direct3D 12, and its IR written back as WGSL --
    /// is byte-identical.
    Backends,
    /// The same declarations in another order: with the new text's module-scope items put back
    /// in the old text's order, naga writes the same SPIR-V and HLSL. A library that an
    /// `#include` pasted halfway down a file is written before that file now.
    Reordered,
    /// Neither build is a valid module (a feature set the renderer never asks for).
    BothInvalid,
}

/// What naga writes for the GPU from a module, each back end on its own: its SPIR-V (Vulkan)
/// and its HLSL, entry point by entry point (Direct3D 12). `Err` for a module that does not
/// validate; a back end that cannot write it (naga's HLSL writer panics on a few of the
/// engine's modules, before and after alike) is an `Err` of its own.
type Gpu = Result<(Result<Vec<u32>, String>, Result<String, String>), String>;

fn gpu(source: &str) -> Gpu {
    let module = naga::front::wgsl::parse_str(source).map_err(|e| e.emit_to_string(source))?;
    let info = naga::valid::Validator::new(
        naga::valid::ValidationFlags::all(),
        naga::valid::Capabilities::all(),
    )
    .validate(&module)
    .map_err(|e| e.emit_to_string(source))?;
    let caught = |what: &str| format!("naga's {what} writer panicked");
    let spirv = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let write = |options: &naga::back::spv::Options| {
            naga::back::spv::write_vec(&module, &info, options, None).map_err(|e| e.to_string())
        };
        // SPIR-V 1.0 unless the module needs more (the mesh stages need 1.4), as wgpu asks.
        write(&naga::back::spv::Options::default()).or_else(|error| {
            if error.contains("SPIRV-1.4") {
                write(&naga::back::spv::Options {
                    lang_version: (1, 4),
                    ..Default::default()
                })
            } else {
                Err(error)
            }
        })
    }))
    .unwrap_or_else(|_| Err(caught("SPIR-V")));
    let hlsl = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let mut hlsl = String::new();
        for entry in &module.entry_points {
            let options = naga::back::hlsl::Options {
                shader_model: naga::back::hlsl::ShaderModel::V6_5,
                ..Default::default()
            };
            let pipeline = naga::back::hlsl::PipelineOptions {
                entry_point: Some((entry.stage, entry.name.clone())),
            };
            let mut out = String::new();
            naga::back::hlsl::Writer::new(&mut out, &options, &pipeline)
                .write(&module, &info, None)
                .map_err(|e| e.to_string())?;
            hlsl.push_str(&out);
        }
        Ok(hlsl)
    }))
    .unwrap_or_else(|_| Err(caught("HLSL")));
    Ok((spirv, hlsl))
}

/// Whether two modules' back-end output is byte-identical: each back end writes the same bytes
/// for both, or fails for both with the same error, and at least one of them writes.
fn same_gpu(a: &Gpu, b: &Gpu) -> bool {
    match (a, b) {
        (Ok((sa, ha)), Ok((sb, hb))) => (sa.is_ok() || ha.is_ok()) && sa == sb && ha == hb,
        _ => false,
    }
}

/// `text`'s module-scope items in the order `reference` declares the same names, and
/// `reference`'s own items, each joined into a module; `None` unless both declare the same
/// names.
fn in_order_of(reference: &str, text: &str) -> Option<(String, String)> {
    let old = top_level_items(reference).ok()?;
    let mut new = top_level_items(text).ok()?;
    let mut ordered = Vec::new();
    for (name, _) in &old {
        let at = new.iter().position(|(n, _)| n == name)?;
        ordered.push(new.remove(at).1);
    }
    if !new.is_empty() {
        return None;
    }
    let old: Vec<String> = old.into_iter().map(|(_, item)| item).collect();
    Some((old.join("\n"), ordered.join("\n")))
}

/// Whether the renderer can ask for this feature set: the capability axes ride on the Full
/// tier, the ray-query extras on ray queries, and the early entry points on texture feedback.
fn asked_for(features: &[&str]) -> bool {
    let has = |f: &str| features.contains(&f);
    let full_only = [
        "RAY_QUERY",
        "MESH_SHADERS",
        "TEXTURE_FEEDBACK",
        "EARLY_FEEDBACK",
        "DEFERRED",
        "SOFTWARE_WIDE",
        "RR_GUIDES",
    ];
    if !has("TIER_FULL") && full_only.iter().any(|f| has(f)) {
        return false;
    }
    if (has("MEGA_GEOMETRY") || has("OPACITY_MICROMAPS")) && !has("RAY_QUERY") {
        return false;
    }
    !(has("EARLY_FEEDBACK") && !has("TEXTURE_FEEDBACK"))
}

/// Compares every shader of the sources in `ACKEE_WESL_REFERENCE` (a copy of
/// `ackee_render/src/shaders` from before the move) with what the built-in sources build now,
/// at every combination of the features its files test. Skipped without the variable; the
/// move's own record is in ADR 0124.
#[test]
fn every_moved_shader_gives_naga_what_the_build_before_gave_it() {
    let Some(reference) = std::env::var_os("ACKEE_WESL_REFERENCE") else {
        eprintln!("skipping: ACKEE_WESL_REFERENCE names no reference shader directory");
        return;
    };
    let reference = PathBuf::from(reference);
    let load_reference = |file: &str| std::fs::read_to_string(reference.join(file)).ok();
    let only = std::env::var("ACKEE_WESL_ONLY").ok();
    // What is compared with the reference: the built-in sources, or a directory of them.
    let candidate = std::env::var_os("ACKEE_WESL_CANDIDATE")
        .map_or(ShaderSources::Builtin, |dir| {
            ShaderSources::Directory(dir.into())
        });
    let mut report = Vec::new();
    let mut failures = Vec::new();
    let mut shaders: Vec<String> = Vec::new();
    for entry in walk(&reference) {
        let name = entry
            .strip_prefix(&reference)
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/");
        if name.ends_with(".wgsl")
            && !name.starts_with("common/")
            && name != "clustered/common.wgsl"
            && only.as_deref().is_none_or(|o| name.contains(o))
        {
            shaders.push(name);
        }
    }
    shaders.sort();
    for name in &shaders {
        if candidate == ShaderSources::Builtin && candidate.wesl_module(name).is_none() {
            report.push(format!("{name}: still WGSL"));
        }
        let tested = tested_names(&load_reference, name);
        let axes: Vec<&str> = AXES
            .iter()
            .copied()
            .filter(|a| tested.contains(*a))
            .collect();
        let mut counts = std::collections::BTreeMap::new();
        let mut sets = 0;
        for mask in 0u32..(1 << axes.len()) {
            let mut features: Vec<&str> = axes
                .iter()
                .enumerate()
                .filter(|(i, _)| mask & (1 << i) != 0)
                .map(|(_, a)| *a)
                .collect();
            if !asked_for(&features) {
                continue;
            }
            if !features.contains(&"TIER_FULL") {
                features.push("TIER_DOWNLEVEL");
            }
            let graphs = match features.contains(&"MATERIAL_GRAPH") {
                true => graph_code(features.contains(&"TIER_FULL"))
                    .into_iter()
                    .map(Some)
                    .collect(),
                false => vec![None],
            };
            for graph in graphs {
                sets += 1;
                let old = preprocess(
                    name,
                    &|file| match (&graph, file) {
                        (Some(code), GENERATED) => Ok(code.clone()),
                        _ => load_reference(file).ok_or_else(|| format!("no `{file}`")),
                    },
                    &features,
                );
                let files: Vec<(&str, &str)> = graph
                    .iter()
                    .map(|code| (GENERATED, code.as_str()))
                    .collect();
                let new = candidate.build_with(name, &features, &files);
                let same = match (old, new) {
                    (Err(e), _) => {
                        failures.push(format!("{name} {features:?}: the reference fails: {e}"));
                        continue;
                    }
                    // A feature set the renderer never builds this shader with (the deferred
                    // passes on the Downlevel tier) fails both ways.
                    (Ok(old), Err(_)) if gpu(&old).is_err() => Same::BothInvalid,
                    (Ok(_), Err(e)) => {
                        failures.push(format!("{name} {features:?}: WESL fails: {e}"));
                        continue;
                    }
                    (Ok(old), Ok(new)) if old == new => Same::Text,
                    (Ok(old), Ok(new)) => match (gpu(&old), gpu(&new)) {
                        (a, b) if same_gpu(&a, &b) => Same::Backends,
                        (Ok(_), Ok(_))
                            if in_order_of(&old, &new)
                                .is_some_and(|(a, b)| a == b || same_gpu(&gpu(&a), &gpu(&b))) =>
                        {
                            Same::Reordered
                        }
                        (Err(_), Err(_)) => Same::BothInvalid,
                        (a, b) => {
                            if let Some(dump) = std::env::var_os("ACKEE_WESL_DUMP") {
                                let stem =
                                    format!("{}.{}", name.replace('/', "_"), features.join("+"));
                                let dump = PathBuf::from(dump);
                                let _ = std::fs::create_dir_all(&dump);
                                let _ = std::fs::write(dump.join(format!("{stem}.old.wgsl")), &old);
                                let _ = std::fs::write(dump.join(format!("{stem}.new.wgsl")), &new);
                                for (suffix, side) in [("old", &a), ("new", &b)] {
                                    if let Ok((_, Ok(hlsl))) = side {
                                        let _ = std::fs::write(
                                            dump.join(format!("{stem}.{suffix}.hlsl")),
                                            hlsl,
                                        );
                                    }
                                }
                            }
                            let first = match (&a, &b) {
                                (Ok((_, Ok(x))), Ok((_, Ok(y)))) => first_difference(x, y),
                                _ => String::new(),
                            };
                            failures.push(format!(
                                "{name} {features:?}: naga writes something else\n{first}\n\
                             old: {:?}\nnew: {:?}",
                                a.err(),
                                b.err()
                            ));
                            continue;
                        }
                    },
                };
                *counts.entry(same).or_insert(0) += 1;
            }
        }
        let counts: Vec<String> = counts.iter().map(|(s, n)| format!("{s:?} {n}")).collect();
        report.push(format!(
            "{name}: {sets} feature sets: {}",
            counts.join(", ")
        ));
    }
    eprintln!("{}", report.join("\n"));
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
}

fn walk(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut pending = vec![dir.to_path_buf()];
    while let Some(dir) = pending.pop() {
        for entry in std::fs::read_dir(&dir).unwrap().flatten() {
            let path = entry.path();
            if path.is_dir() {
                pending.push(path);
            } else {
                out.push(path);
            }
        }
    }
    out
}

fn first_difference(a: &str, b: &str) -> String {
    for (i, (x, y)) in a.lines().zip(b.lines()).enumerate() {
        if x != y {
            return format!("line {}:\n  before: {x}\n  after:  {y}", i + 1);
        }
    }
    format!(
        "one is a prefix of the other ({} and {} lines)",
        a.lines().count(),
        b.lines().count()
    )
}

/// Every built-in `.wesl` file is listed in `BUILTIN_SHADERS` and every listed one exists, so
/// a module a shader imports is in the binary.
#[test]
fn every_wesl_file_is_built_in() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src/shaders");
    for path in walk(&root) {
        let name = path
            .strip_prefix(&root)
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/");
        if name.ends_with(".wesl") || name.ends_with(".wgsl") {
            assert!(
                BUILTIN_SHADERS.iter().any(|(n, _)| *n == name),
                "{name} is not in BUILTIN_SHADERS"
            );
        }
    }
}

// ---------------------------------------------------------------------------------------------
// On a GPU: the frames.
// ---------------------------------------------------------------------------------------------

/// A lit, shadowed scene with what the forward shading branches on: a main light, a point and
/// a spot light in the clusters, a masked and a transparent material over a floor.
fn frame_scene(renderer: &mut ackee_render::Renderer) -> ackee_ecs::World {
    use ackee_core::math::Vec3;
    use ackee_render::{
        Camera, DirectionalLight, MaterialDesc, MaterialTemplate, MeshRenderer, PointLight,
        SpotLight,
    };
    use ackee_scene::Transform;
    let cube = renderer.upload_mesh(&ackee_asset::MeshData::cube(1.0));
    let floor = renderer.upload_mesh(&ackee_asset::MeshData::plane(10.0, 1.0));
    let lit = renderer.create_material(MaterialDesc::default());
    let masked = renderer.create_material(MaterialDesc {
        template: MaterialTemplate::Masked,
        base_color: [0.8, 0.3, 0.2, 0.6],
        ..Default::default()
    });
    let glass = renderer.create_material(MaterialDesc {
        template: MaterialTemplate::Transparent,
        base_color: [0.2, 0.4, 0.9, 0.5],
        ..Default::default()
    });
    let mut world = ackee_ecs::World::new();
    world.spawn_bundle((
        Transform::from_xyz(3.0, 3.0, 6.0).looking_at(Vec3::ZERO, Vec3::Y),
        Camera::default(),
    ));
    world.spawn_bundle((
        Transform::default().looking_to(Vec3::new(-0.5, -1.0, -0.8), Vec3::Y),
        DirectionalLight::default(),
    ));
    world.spawn_bundle((
        Transform::from_xyz(-1.5, 1.0, 1.0),
        PointLight {
            color: [1.0, 0.6, 0.3],
            intensity: 800.0,
            range: 6.0,
            ..Default::default()
        },
    ));
    world.spawn_bundle((
        Transform::from_xyz(1.5, 3.0, 0.5).looking_at(Vec3::ZERO, Vec3::Y),
        SpotLight {
            color: [0.4, 0.7, 1.0],
            intensity: 600.0,
            range: 8.0,
            ..Default::default()
        },
    ));
    for (x, material) in [(0.0, lit), (-1.6, masked), (1.6, glass)] {
        world.spawn_bundle((
            Transform::from_xyz(x, 0.5, 0.0),
            MeshRenderer {
                mesh: cube,
                material,
            },
        ));
    }
    world.spawn_bundle((
        Transform::default(),
        MeshRenderer {
            mesh: floor,
            material: lit,
        },
    ));
    world
}

/// The moved shaders draw byte for byte the frames the shaders before them drew (the copy of
/// `src/shaders` from before the move in `ACKEE_WESL_REFERENCE`), on both tiers, on whichever
/// back end `WGPU_BACKEND` names. Skipped without the reference, or without a GPU unless
/// `ACKEE_REQUIRE_GPU=1` is set.
#[test]
fn the_moved_shaders_draw_the_frames_the_build_before_drew() {
    use ackee_render::{RenderError, Renderer, Tier};
    let Some(reference) = std::env::var_os("ACKEE_WESL_REFERENCE") else {
        eprintln!("skipping: ACKEE_WESL_REFERENCE names no reference shader directory");
        return;
    };
    let mut renderer = match pollster::block_on(Renderer::headless(96, 64)) {
        Ok(renderer) => renderer,
        Err(RenderError::NoAdapter(e)) if std::env::var_os("ACKEE_REQUIRE_GPU").is_none() => {
            eprintln!("skipping GPU test: no adapter available ({e})");
            return;
        }
        Err(e) => panic!("failed to create headless renderer: {e}"),
    };
    let world = frame_scene(&mut renderer);
    let mut tiers = vec![Tier::Downlevel];
    if renderer.info().tier == Tier::Full {
        tiers.insert(0, Tier::Full);
    }
    for tier in tiers {
        renderer.set_tier(tier).unwrap();
        let frame = |renderer: &mut Renderer| {
            // A few frames, so what is temporal settles the same way on both.
            for _ in 0..3 {
                renderer.render_world(&world).unwrap();
            }
            renderer.read_pixels().unwrap().rgba8
        };
        let now = frame(&mut renderer);
        renderer
            .set_shader_sources(ShaderSources::Directory(PathBuf::from(&reference)))
            .unwrap();
        let before = frame(&mut renderer);
        renderer.set_shader_sources(ShaderSources::Builtin).unwrap();
        assert!(
            now.iter().any(|&c| c > 0),
            "{tier:?}: the frame drew something"
        );
        assert!(
            now == before,
            "{tier:?}: the frame differs from the build before"
        );
        eprintln!("{tier:?}: {} bytes identical", now.len());
    }
}

/// naga's errors in what a shader compiled to are reported in the module that holds the
/// mistake, however deep it is imported: its file, line and column.
#[test]
fn a_type_error_two_imports_deep_is_reported_at_that_modules_line() {
    let dir = scratch("check");
    write(
        &dir,
        "lib/deep.wesl",
        "// Two imports down.\nfn deep() -> f32 {\n    let x: f32 = 1u;\n    return x;\n}\n",
    );
    write(
        &dir,
        "lib/mid.wesl",
        "import package::lib::deep::deep;\nfn mid() -> f32 { return deep(); }\n",
    );
    write(
        &dir,
        "top.wesl",
        "import package::lib::mid::mid;\n@fragment\nfn fs() -> @location(0) vec4<f32> { return vec4<f32>(mid()); }\n",
    );
    // A validation error (not a parse one) is mapped the same way.
    write(
        &dir,
        "lib/stage.wesl",
        "\n\nfn blur() -> f32 {\n    return dpdx(1.0);\n}\n",
    );
    write(
        &dir,
        "compute.wesl",
        "import package::lib::stage::blur;\n@compute @workgroup_size(1)\nfn main() { _ = blur(); }\n",
    );
    let sources = ShaderSources::Directory(dir.clone());
    let error = sources.check("top.wgsl", &[], &[]).unwrap_err();
    assert_eq!(
        (error.file.as_str(), error.line),
        ("lib/deep.wesl", 3),
        "{error}"
    );
    assert!(error.column > 0, "{error}");
    let error = sources.check("compute.wgsl", &[], &[]).unwrap_err();
    assert_eq!(error.file, "lib/stage.wesl", "{error}");
    std::fs::remove_dir_all(dir).unwrap();
}

/// Prints how long building every shader's text takes: from the built-in sources (compiled
/// when the crate was built: cold, then from the cache), the preprocessor's way (from the copy
/// in `ACKEE_WESL_REFERENCE`, when it is set) and the WESL way from a shader directory (cold,
/// then from the cache), and how long a hot reload after editing one library module takes. For
/// `docs/perf.md`; run with `--ignored --exact --nocapture` in the dev profile (dependencies,
/// `wesl` among them, are optimised there).
#[test]
#[ignore = "a measurement"]
fn shader_build_times() {
    use std::time::Instant;
    let builds: Vec<(String, Vec<&str>)> = shader_names()
        .into_iter()
        .map(|name| {
            let set = checked_feature_sets(&name)[0].to_vec();
            (name, set)
        })
        .collect();
    let build_all = |sources: &ShaderSources| {
        let started = Instant::now();
        for (name, features) in &builds {
            sources.build(name, features).unwrap();
        }
        started.elapsed().as_secs_f64() * 1000.0
    };
    // First, before anything is cached: the start-up a game pays.
    let compiles = wesl_compiles();
    let builtin_cold = build_all(&ShaderSources::Builtin);
    let builtin_compiles = wesl_compiles() - compiles;
    let builtin_warm = (0..5)
        .map(|_| build_all(&ShaderSources::Builtin))
        .fold(f64::MAX, f64::min);
    let preprocessed = std::env::var_os("ACKEE_WESL_REFERENCE").map(|reference| {
        let legacy = ShaderSources::Directory(PathBuf::from(reference));
        (0..5).map(|_| build_all(&legacy)).fold(f64::MAX, f64::min)
    });
    // A directory of its own, so nothing another test cached is reused.
    let dir = scratch("timing");
    for (name, text) in BUILTIN_SHADERS {
        write(&dir, name, text);
    }
    let sources = ShaderSources::Directory(dir.clone());
    let cold = build_all(&sources);
    let warm = (0..5).map(|_| build_all(&sources)).fold(f64::MAX, f64::min);
    let before = wesl_compiles();
    let depth = dir.join("common/depth.wesl");
    let text = std::fs::read_to_string(&depth).unwrap();
    std::fs::write(&depth, format!("{text}\n// edited\n")).unwrap();
    let reload = build_all(&sources);
    let recompiled = wesl_compiles() - before;
    let preprocessed = preprocessed.map_or("not measured (no ACKEE_WESL_REFERENCE)".into(), |ms| {
        format!("{ms:.1} ms")
    });
    eprintln!(
        "{} shader builds: built-in {builtin_cold:.1} ms cold ({builtin_compiles} compiled at run \
         time), {builtin_warm:.1} ms cached; preprocessor {preprocessed}; WESL from a directory \
         cold {cold:.1} ms, cached {warm:.1} ms; after editing common/depth.wesl {reload:.1} ms \
         ({recompiled} shaders compiled again)",
        builds.len()
    );
    std::fs::remove_dir_all(dir).unwrap();
}

// ---------------------------------------------------------------------------------------------
// The built-in shaders compiled when the crate was built (`build.rs`).
// ---------------------------------------------------------------------------------------------

/// The built-in modules, as the run-time compiler reads them.
fn builtin(file: &str) -> Result<String, String> {
    ShaderSources::Builtin.load(file)
}

/// The run-time compile of the built-in shader `name` (`forward.wgsl`) at `defines`, with the
/// features `ShaderSources::compile` adds, and every one of them handed to the compiler.
fn run_time(name: &str, defines: &[&str]) -> Result<Compiled, ShaderError> {
    let module = ShaderSources::Builtin.wesl_module(name).unwrap();
    modules::compile(&module, &builtin, &with_shader_features(name, defines))
}

fn with_shader_features<'a>(name: &str, defines: &[&'a str]) -> Vec<&'a str> {
    let mut features = defines.to_vec();
    if let Some((_, extra)) = SHADER_FEATURES.iter().find(|(n, _)| *n == name) {
        features.extend_from_slice(extra);
    }
    features.sort_unstable();
    features.dedup();
    features
}

/// Every build compiled with the crate is what the run-time compiler gives for its shader and
/// features: the same WGSL byte for byte, the same files read, with the same hashes, and the
/// same line map.
#[test]
fn every_precompiled_shader_is_what_the_run_time_compiler_gives() {
    // The build read the modules the binary holds.
    let wesl: BTreeSet<&str> = BUILTIN_SHADERS
        .iter()
        .map(|(n, _)| *n)
        .filter(|n| n.ends_with(".wesl"))
        .collect();
    assert_eq!(
        precompiled::files(),
        wesl.into_iter().collect::<Vec<_>>().as_slice()
    );
    let mut shaders = BTreeSet::new();
    let mut count = 0;
    for (module, features) in precompiled::builds() {
        let expected = modules::compile(module, &builtin, features)
            .unwrap_or_else(|e| panic!("{module} {features:?}: {e}"));
        let got = precompiled::find(module, features).unwrap();
        assert!(
            got == expected,
            "{module} {features:?}: {}",
            first_difference(&expected.wgsl, &got.wgsl)
        );
        shaders.insert(module);
        count += 1;
    }
    let wesl_shaders = shader_names()
        .iter()
        .filter(|name| ShaderSources::Builtin.wesl_module(name).is_some())
        .count();
    assert_eq!(
        shaders.len(),
        wesl_shaders,
        "every WESL shader is precompiled"
    );
    eprintln!("{count} precompiled builds of {wesl_shaders} shaders match");
}

/// Every feature set the renderer can ask a WESL shader for is among the builds compiled with
/// the crate, or does not compile at all (the deferred passes on the Downlevel tier): nothing
/// the renderer asks for runs `wesl` at run time. And at every feature set `ackee shaders
/// check` builds a shader at, the built-in sources give what the run-time compiler gives with
/// every feature handed to it, so leaving out the features no module of the shader tests
/// changes nothing.
#[test]
fn every_feature_set_the_renderer_asks_for_is_precompiled() {
    let mut missing = Vec::new();
    let mut failing: BTreeSet<(String, Vec<&str>)> = BTreeSet::new();
    let mut requests = 0;
    for name in shader_names() {
        let Some(module) = ShaderSources::Builtin.wesl_module(&name) else {
            continue;
        };
        let tested = precompiled::tested_features(&module).unwrap();
        for defines in features::requests(&name) {
            requests += 1;
            let all = with_shader_features(&name, &defines);
            if precompiled::find(&module, &all).is_some() {
                continue;
            }
            let key: Vec<&str> = all.iter().copied().filter(|f| tested.contains(f)).collect();
            if failing.contains(&(module.clone(), key.clone())) {
                continue;
            }
            match modules::compile(&module, &builtin, &all) {
                Ok(_) => missing.push(format!("{name} {defines:?}")),
                Err(_) => {
                    failing.insert((module.clone(), key));
                }
            }
        }
    }
    assert!(
        missing.is_empty(),
        "asked for, compiles, and not precompiled: {missing:#?}"
    );
    let mut compared = 0;
    for name in shader_names() {
        if ShaderSources::Builtin.wesl_module(&name).is_none() {
            continue;
        }
        for set in checked_feature_sets(&name) {
            let got = ShaderSources::Builtin.compile(&name, set, &[]);
            match (got, run_time(&name, set)) {
                (Ok(got), Ok(expected)) => assert!(
                    *got == expected,
                    "{name} {set:?}: {}",
                    first_difference(&expected.wgsl, &got.wgsl)
                ),
                (Err(_), Err(_)) => {}
                (got, expected) => panic!(
                    "{name} {set:?}: built in {:?}, at run time {:?}",
                    got.map(|_| ()),
                    expected.map(|_| ())
                ),
            }
            compared += 1;
        }
    }
    eprintln!(
        "{requests} requests: {} feature sets do not compile; {compared} builds compared",
        failing.len()
    );
}

/// The frames the built-in shaders draw, compiled with the crate, are byte for byte the frames
/// the same sources draw compiled at run time (`src/shaders` as a shader directory), on both
/// tiers; and building the renderer's shaders from the built-in sources runs `wesl` for none of
/// them. Skipped without a GPU unless `ACKEE_REQUIRE_GPU=1` is set.
#[test]
fn the_precompiled_shaders_draw_what_the_run_time_compiler_draws() {
    use ackee_render::{RenderError, Renderer, Tier};
    let mut compiles = wesl_compiles();
    let mut renderer = match pollster::block_on(Renderer::headless(96, 64)) {
        Ok(renderer) => renderer,
        Err(RenderError::NoAdapter(e)) if std::env::var_os("ACKEE_REQUIRE_GPU").is_none() => {
            eprintln!("skipping GPU test: no adapter available ({e})");
            return;
        }
        Err(e) => panic!("failed to create headless renderer: {e}"),
    };
    let world = frame_scene(&mut renderer);
    let mut tiers = vec![Tier::Downlevel];
    if renderer.info().tier == Tier::Full {
        tiers.insert(0, Tier::Full);
    }
    let checkout = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src/shaders");
    for tier in tiers {
        renderer.set_tier(tier).unwrap();
        let frame = |renderer: &mut Renderer| {
            for _ in 0..3 {
                renderer.render_world(&world).unwrap();
            }
            renderer.read_pixels().unwrap().rgba8
        };
        let precompiled = frame(&mut renderer);
        assert_eq!(
            wesl_compiles(),
            compiles,
            "{tier:?}: the built-in shaders ran `wesl`"
        );
        renderer
            .set_shader_sources(ShaderSources::Directory(checkout.clone()))
            .unwrap();
        let run_time = frame(&mut renderer);
        assert!(
            wesl_compiles() > compiles,
            "{tier:?}: the directory compiled"
        );
        renderer.set_shader_sources(ShaderSources::Builtin).unwrap();
        compiles = wesl_compiles();
        assert!(
            precompiled.iter().any(|&c| c > 0),
            "{tier:?}: the frame drew something"
        );
        assert!(
            precompiled == run_time,
            "{tier:?}: the precompiled shaders draw another frame"
        );
        eprintln!("{tier:?}: {} bytes identical", precompiled.len());
    }
}
