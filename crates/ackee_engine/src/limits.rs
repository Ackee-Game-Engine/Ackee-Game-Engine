//! Every limit the engine has, in one table: per model, per scene and per tier, with what
//! happens past each one and the decision record that set it.
//!
//! The book's **Limits** page is generated from this table (`cargo run -p ackee_engine --example
//! limits_reference`), and `tests/limits.rs` fails when the page on disk is not what the table
//! would write. The values are the constants themselves, not copies of them, so a constant that
//! changes changes the page and the test says so: a developer reads the number the engine
//! enforces, not the number somebody remembered to write down.
//!
//! The import report and the editor's asset inspector name limits from the same table
//! ([`limit`]), so a model over a budget says which one and links to the row that explains it.

use ackee_asset::animation::{
    JOINT_BUDGET, MAX_INFLUENCES, MAX_INFLUENCES_DOWNLEVEL, MAX_JOINTS, MAX_JOINTS_DOWNLEVEL,
};

/// How much of something a limit allows, on one tier.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Value {
    /// A count.
    Count(u64),
    /// A size in bytes.
    Bytes(u64),
    /// A distance in metres.
    Metres(f32),
    /// Whatever the device reports, and what that was on the machine the table was measured on.
    Device(&'static str),
    /// Not a limit on this tier: there is no fixed cap.
    Unlimited,
    /// The tier does not have the feature at all.
    Absent,
}

impl Value {
    /// The value as the page prints it: `65,536`, `64 KiB`, `80 m`.
    pub fn text(&self) -> String {
        match *self {
            Value::Count(count) => thousands(count),
            Value::Bytes(bytes) if bytes >= 1024 && bytes.is_multiple_of(1024) => {
                format!("{} KiB", thousands(bytes / 1024))
            }
            Value::Bytes(bytes) => format!("{} bytes", thousands(bytes)),
            Value::Metres(metres) => format!("{metres} m"),
            Value::Device(what) => format!("the device's ({what})"),
            Value::Unlimited => "no fixed cap".into(),
            Value::Absent => "—".into(),
        }
    }
}

/// `65536` as `65,536`.
fn thousands(value: u64) -> String {
    let digits = value.to_string();
    let mut out = String::new();
    for (i, digit) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

/// One limit.
#[derive(Debug, Clone, PartialEq)]
pub struct Limit {
    /// A stable name for links and reports: the page's anchor for the row.
    pub id: &'static str,
    /// The section of the page it is listed under.
    pub area: &'static str,
    /// What it limits, in words.
    pub what: &'static str,
    /// Per model, per scene, per frame...
    pub per: &'static str,
    pub full: Value,
    pub downlevel: Value,
    /// What happens past it.
    pub past: &'static str,
    /// The decision record that set it, as `ADR 0051`, where one did.
    pub adr: Option<&'static str>,
    /// Where the number lives in the code.
    pub constant: &'static str,
}

fn count(value: usize) -> Value {
    Value::Count(value as u64)
}

/// The whole table, in the order the page lists it.
pub fn all() -> Vec<Limit> {
    use ackee_render::{cloth, clustered, decals, fog, foliage, hair, shadows, terrain};
    let limit = |id, area, what, per, full, downlevel, past, adr, constant| Limit {
        id,
        area,
        what,
        per,
        full,
        downlevel,
        past,
        adr,
        constant,
    };
    vec![
        // Characters.
        limit(
            "joints",
            "Characters",
            "Joints in a skeleton",
            "model",
            count(MAX_JOINTS),
            count(MAX_JOINTS),
            "The import is refused with the joint count: a vertex names its joints with 16-bit \
             indices.",
            Some("ADR 0051"),
            "ackee_asset::animation::MAX_JOINTS",
        ),
        limit(
            "joints-per-draw",
            "Characters",
            "Joints one draw can pose",
            "draw",
            Value::Unlimited,
            count(MAX_JOINTS_DOWNLEVEL),
            "On Downlevel a mesh weighted to more is split at import into skin sections, runs of \
             its triangles that each fit, and drawn a section at a time; the import report says \
             how many.",
            Some("ADR 0051"),
            "ackee_asset::animation::MAX_JOINTS_DOWNLEVEL",
        ),
        limit(
            "joint-budget",
            "Characters",
            "Joints before the import report warns",
            "model",
            count(JOINT_BUDGET),
            count(JOINT_BUDGET),
            "A warning with the cost: the palette is 64 bytes a joint for each character drawn, \
             twice with last frame's for motion vectors.",
            Some("ADR 0051"),
            "ackee_asset::animation::JOINT_BUDGET",
        ),
        limit(
            "influences",
            "Characters",
            "Joints a vertex is bound to",
            "vertex",
            count(MAX_INFLUENCES),
            count(MAX_INFLUENCES_DOWNLEVEL),
            "An importer keeps the strongest twelve and renormalises; the Downlevel tier draws a \
             vertex with more than eight from a copy folded to its strongest eight.",
            Some("ADR 0051"),
            "ackee_asset::animation::MAX_INFLUENCES",
        ),
        limit(
            "morph-weights",
            "Characters",
            "Blendshape weights an entity drives",
            "entity",
            count(ackee_render::MORPH_WEIGHT_SLOTS),
            count(ackee_render::MORPH_WEIGHT_SLOTS),
            "Shapes past the model's first 256 names are not driven.",
            Some("ADR 0043"),
            "ackee_render::MORPH_WEIGHT_SLOTS",
        ),
        limit(
            "morphs-per-draw",
            "Characters",
            "Blendshapes one draw applies on the vertex path",
            "draw",
            Value::Unlimited,
            count(ackee_render::VERTEX_MORPH_SLOTS),
            "The eight with the largest weight each frame; the rest wait for a frame where they \
             are among the eight. The Full tier's skinning pass applies every shape, and takes \
             this path only with GPU skinning off.",
            Some("ADR 0043"),
            "ackee_render::VERTEX_MORPH_SLOTS",
        ),
        limit(
            "hair-children",
            "Characters",
            "Child strands grown around one hair guide",
            "groom",
            Value::Count(u64::from(hair::MAX_CHILDREN)),
            Value::Absent,
            "Clamped, with a warning at upload. Downlevel draws a groom's cards instead.",
            Some("ADR 0043"),
            "ackee_render::hair::MAX_CHILDREN",
        ),
        limit(
            "hair-capsules",
            "Characters",
            "Collision capsules a groom is pushed out of",
            "groom",
            count(hair::MAX_HAIR_CAPSULES),
            Value::Absent,
            "The first eight are used.",
            Some("ADR 0043"),
            "ackee_render::hair::MAX_HAIR_CAPSULES",
        ),
        limit(
            "cloth-capsules",
            "Characters",
            "Collision capsules a garment is pushed out of",
            "garment",
            count(cloth::MAX_CLOTH_CAPSULES),
            count(cloth::MAX_CLOTH_CAPSULES),
            "The first twelve are used.",
            Some("ADR 0043"),
            "ackee_render::cloth::MAX_CLOTH_CAPSULES",
        ),
        limit(
            "cloth-downlevel",
            "Characters",
            "Particles the CPU cloth path simulates",
            "garment",
            Value::Unlimited,
            Value::Count(u64::from(cloth::MAX_DOWNLEVEL_CLOTH_VERTICES)),
            "A larger garment is drawn skinned instead of simulated, with a warning once a mesh.",
            Some("ADR 0043"),
            "ackee_render::cloth::MAX_DOWNLEVEL_CLOTH_VERTICES",
        ),
        // Lights and shadows.
        limit(
            "local-lights",
            "Lights and shadows",
            "Point, spot, rect and disc lights shaded",
            "frame",
            count(clustered::FULL_LIGHTS),
            count(clustered::DOWNLEVEL_LIGHTS),
            "After frustum culling, the nearest to the camera are kept.",
            Some("ADR 0017"),
            "ackee_render::clustered::FULL_LIGHTS",
        ),
        limit(
            "lights-per-cluster",
            "Lights and shadows",
            "Local lights overlapping one cluster of the view",
            "cluster",
            count(clustered::FULL_LIGHTS_PER_CLUSTER),
            count(clustered::DOWNLEVEL_LIGHTS_PER_CLUSTER),
            "The first in the frame's order light the cluster; the rest do not light it.",
            Some("ADR 0017"),
            "ackee_render::clustered::FULL_LIGHTS_PER_CLUSTER",
        ),
        limit(
            "directional-lights",
            "Lights and shadows",
            "Directional lights",
            "frame",
            count(ackee_render::MAX_DIRECTIONAL_LIGHTS),
            count(ackee_render::MAX_DIRECTIONAL_LIGHTS),
            "The main light (the sun, else the first that casts shadows) and the first three \
             others.",
            None,
            "ackee_render::MAX_DIRECTIONAL_LIGHTS",
        ),
        limit(
            "cascades",
            "Lights and shadows",
            "Shadow cascades on the main light",
            "frame",
            count(shadows::FULL_CASCADES),
            count(shadows::DOWNLEVEL_CASCADES),
            "Fixed.",
            None,
            "ackee_render::shadows::FULL_CASCADES",
        ),
        limit(
            "shadow-distance",
            "Lights and shadows",
            "How far the main light's shadows reach",
            "frame",
            Value::Metres(shadows::SHADOW_DISTANCE),
            Value::Metres(shadows::SHADOW_DISTANCE),
            "Nothing past it is shadowed by the cascades.",
            None,
            "ackee_render::shadows::SHADOW_DISTANCE",
        ),
        limit(
            "local-shadows",
            "Lights and shadows",
            "Spot and point lights that cast shadows",
            "frame",
            count(shadows::FULL_LOCAL_SHADOWS),
            count(shadows::DOWNLEVEL_LOCAL_SHADOWS),
            "The nearest shadowed lights get shadow layers; the rest light without shadows.",
            None,
            "ackee_render::shadows::FULL_LOCAL_SHADOWS",
        ),
        limit(
            "fog-beams",
            "Lights and shadows",
            "Spot lights whose shafts are drawn in fog",
            "frame",
            count(fog::MAX_FOG_BEAMS),
            Value::Absent,
            "Every spot light the frame shades whose cone the camera can see with fog along it, \
             each drawn per pixel only in the 32-pixel tiles its cone reaches. Downlevel draws \
             none: its fog is analytic height fog.",
            Some("ADR 0061"),
            "ackee_render::fog::MAX_FOG_BEAMS",
        ),
        limit(
            "fog-beams-per-tile",
            "Lights and shadows",
            "Shafts one 32-pixel tile of the screen lists",
            "tile",
            Value::Device("max_storage_buffer_binding_size over the tiles, up to 4,096"),
            Value::Absent,
            "All 4,096 under a 128 MiB binding up to 3840 x 2160 (8,191 tiles). Past it the \
             brightest at the camera are kept, a light the viewer carries first; the rest draw \
             no shaft in that tile.",
            Some("ADR 0061"),
            "ackee_render::fog::beams_per_tile",
        ),
        // Scene.
        limit(
            "decals",
            "Scene",
            "Decals",
            "frame",
            count(decals::MAX_DECALS),
            Value::Absent,
            "The nearest to the camera are kept, in their order, with a warning once. They are \
             binned into the clustered light grid, so a pixel reads only the decals near it.",
            Some("ADR 0052"),
            "ackee_render::decals::MAX_DECALS",
        ),
        limit(
            "decals-per-cluster",
            "Scene",
            "Decals overlapping one cluster of the view",
            "cluster",
            count(clustered::FULL_DECALS_PER_CLUSTER),
            Value::Absent,
            "The first in the frame's order are blended there; the rest are not.",
            Some("ADR 0052"),
            "ackee_render::clustered::FULL_DECALS_PER_CLUSTER",
        ),
        limit(
            "decal-images",
            "Scene",
            "Distinct decal images",
            "renderer",
            count(decals::MAX_DECAL_IMAGES),
            Value::Absent,
            "A decal whose image does not fit paints its base colour only, with a warning. \
             Raising it needs a texture array that grows.",
            Some("ADR 0052"),
            "ackee_render::decals::MAX_DECAL_IMAGES",
        ),
        limit(
            "fog-volumes",
            "Scene",
            "Local fog volumes",
            "frame",
            count(fog::MAX_FOG_VOLUMES),
            Value::Absent,
            "The nearest are kept, in their order, with a warning once. Downlevel draws analytic \
             height fog and no volumes.",
            Some("ADR 0052"),
            "ackee_render::fog::MAX_FOG_VOLUMES",
        ),
        limit(
            "fog-volumes-per-cluster",
            "Scene",
            "Fog volumes overlapping one cluster of the view",
            "cluster",
            count(clustered::FULL_FOG_VOLUMES_PER_CLUSTER),
            Value::Absent,
            "The first in the frame's order are summed there; the rest are not.",
            Some("ADR 0052"),
            "ackee_render::clustered::FULL_FOG_VOLUMES_PER_CLUSTER",
        ),
        limit(
            "reflection-probes",
            "Scene",
            "Reflection probes",
            "frame",
            count(ackee_render::MAX_REFLECTION_PROBES),
            count(1),
            "The nearest to the camera (by distance to their boxes) are kept, with a warning \
             once; a probe keeps its slot while it stays among them. 0.5 MiB of cube array a \
             probe. The Downlevel tier traces none: a probe's cube captured at bake time \
             (Phase 50f) lights a camera inside its box, one probe at a time, the first in \
             entity order whose box holds the camera.",
            Some("ADR 0052"),
            "ackee_render::MAX_REFLECTION_PROBES",
        ),
        limit(
            "sky-backdrop",
            "Scene",
            "A sky asset's backdrop, texels a face",
            "sky",
            count(ackee_asset::sky::MAX_BACKDROP_SIZE as usize),
            count(ackee_render::DOWNLEVEL_MAX_BACKDROP_SIZE as usize),
            "A sky asset asking for more is refused when it is read. The cook writes every mip \
             (BC6H where it compresses textures); a device or tier with a smaller limit uploads \
             the first that fits, so a 4096 sky draws from its 1024 mip on the Downlevel tier.",
            Some("ADR 0087"),
            "ackee_asset::sky::MAX_BACKDROP_SIZE",
        ),
        limit(
            "photometric-profiles",
            "Scene",
            "Distinct IES light profiles",
            "renderer",
            count(ackee_render::MAX_PHOTOMETRIC_PROFILES),
            count(ackee_render::MAX_PHOTOMETRIC_PROFILES),
            "A profile past it is refused with a warning, and its light keeps a plain cone. \
             Profiles are never freed, so the count is over the renderer's whole life.",
            Some("ADR 0052"),
            "ackee_render::MAX_PHOTOMETRIC_PROFILES",
        ),
        limit(
            "ray-instances",
            "Scene",
            "Instances in the ray-traced scene",
            "frame",
            Value::Device("max_tlas_instance_count"),
            Value::Absent,
            "The instances nearest the camera are kept. The budget is the device's count or \
             what one 128 MiB storage binding holds of the 80-byte instance records, whichever \
             is smaller: 1,677,721 on an RTX 4070 under Vulkan and D3D12.",
            Some("ADR 0052"),
            "wgpu::Limits::max_tlas_instance_count",
        ),
        limit(
            "bindless-textures",
            "Scene",
            "Textures the ray-traced materials read",
            "scene",
            Value::Device("max_binding_array_elements_per_shader_stage"),
            Value::Absent,
            "A material whose maps do not fit is traced with its factors alone, warned about \
             once, and named in the Problems panel. The table starts at 4,096 and doubles as a \
             scene needs it: up to 1,048,576 on an RTX 4070 under Vulkan, 125,000 under D3D12 \
             (an eighth of its descriptor heap).",
            Some("ADR 0052"),
            "wgpu::Limits::max_binding_array_elements_per_shader_stage",
        ),
        limit(
            "material-parameters",
            "Scene",
            "Named global material parameters",
            "renderer",
            count(ackee_render::MAX_MATERIAL_PARAMETERS),
            count(ackee_render::MAX_MATERIAL_PARAMETERS),
            "A new name past it is ignored, with a warning.",
            Some("ADR 0037"),
            "ackee_render::MAX_MATERIAL_PARAMETERS",
        ),
        limit(
            "diffusion-profiles",
            "Scene",
            "Subsurface diffusion profiles",
            "renderer",
            count(ackee_render::MAX_DIFFUSION_PROFILES),
            count(ackee_render::MAX_DIFFUSION_PROFILES),
            "A material past it scatters with the last profile, with a warning.",
            None,
            "ackee_render::MAX_DIFFUSION_PROFILES",
        ),
        // Models and textures.
        limit(
            "uv-sets",
            "Models and textures",
            "UV sets a mesh carries",
            "mesh",
            Value::Count(2),
            Value::Count(2),
            "`TEXCOORD_2` and later are not read, and a map on one of them samples the first.",
            None,
            "ackee_asset::MeshData::uvs1",
        ),
        limit(
            "texture-size",
            "Models and textures",
            "Pixels on a texture's side",
            "texture",
            Value::Device("max_texture_dimension_2d"),
            Value::Count(u64::from(crate::import_report::DOWNLEVEL_MAX_TEXTURE)),
            "A cooked texture loses its top mips and an image is halved until it fits, with a \
             warning. Above 4,096 the import report warns anyway.",
            None,
            "ackee_engine::import_report::DOWNLEVEL_MAX_TEXTURE",
        ),
        // Terrain.
        limit(
            "terrain-tiles",
            "Terrain",
            "Tiles on a side of a terrain",
            "terrain",
            count(ackee_terrain::manifest::MAX_TILES as usize),
            count(ackee_terrain::manifest::MAX_TILES as usize),
            "The manifest is refused; a larger terrain lists the tiles it has (`sparse`).",
            Some("ADR 0028"),
            "ackee_terrain::manifest::MAX_TILES",
        ),
        limit(
            "terrain-sparse-tiles",
            "Terrain",
            "Tiles on a side of a sparse terrain",
            "terrain",
            count(ackee_terrain::manifest::MAX_SPARSE_TILES as usize),
            count(ackee_terrain::manifest::MAX_SPARSE_TILES as usize),
            "The manifest is refused. A sparse terrain lists at most 65,536 tiles.",
            Some("ADR 0092"),
            "ackee_terrain::manifest::MAX_SPARSE_TILES",
        ),
        limit(
            "terrain-layers",
            "Terrain",
            "Splat layers",
            "terrain",
            count(ackee_terrain::tile::MAX_LAYERS),
            count(4),
            "The manifest is refused past eight; Downlevel blends the first four.",
            Some("ADR 0028"),
            "ackee_terrain::tile::MAX_LAYERS",
        ),
        limit(
            "terrain-trees",
            "Terrain",
            "Painted trees",
            "tile",
            count(ackee_terrain::tile::MAX_TREES),
            count(ackee_terrain::tile::MAX_TREES),
            "Painting stops at it, and a tile file with more is refused.",
            None,
            "ackee_terrain::tile::MAX_TREES",
        ),
        limit(
            "terrain-slots",
            "Terrain",
            "Tiles resident on the GPU",
            "terrain",
            Value::Count(u64::from(terrain::MAX_TERRAIN_SLOTS)),
            Value::Count(u64::from(terrain::MAX_TERRAIN_SLOTS)),
            "The streaming budget is clamped to it; the nearest tiles stream in first.",
            Some("ADR 0028"),
            "ackee_render::terrain::MAX_TERRAIN_SLOTS",
        ),
        limit(
            "foliage-lods",
            "Terrain",
            "Levels of detail in a foliage layer",
            "layer",
            count(foliage::MAX_FOLIAGE_LODS),
            count(foliage::MAX_FOLIAGE_LODS),
            "Later levels are not drawn.",
            None,
            "ackee_render::foliage::MAX_FOLIAGE_LODS",
        ),
        limit(
            "vat-texels",
            "Scene",
            "Texels in a vertex animation texture (vertices times frames)",
            "baked asset",
            Value::Count(
                u64::from(ackee_asset::vat::VAT_WIDTH) * u64::from(ackee_asset::vat::VAT_MAX_ROWS),
            ),
            Value::Count(
                u64::from(ackee_asset::vat::VAT_WIDTH) * u64::from(ackee_asset::vat::VAT_MAX_ROWS),
            ),
            concat!(
                "The bake is refused: fewer frames a second, or fewer clips. On a GPU whose 2D ",
                "textures are smaller, the rows are narrowed to fit, and an asset still too large ",
                "is refused when its crowd is drawn, with what it would need, and the crowd is left out."
            ),
            Some("ADR 0098"),
            "ackee_asset::vat::VAT_MAX_ROWS",
        ),
        limit(
            "post-effect-parameters",
            "Scene",
            "Parameters of a game post effect",
            "effect",
            count(ackee_scene::render_extras::MAX_POST_PARAMETERS),
            count(ackee_scene::render_extras::MAX_POST_PARAMETERS),
            "The effect is refused when it loads.",
            Some("ADR 0098"),
            "ackee_scene::render_extras::MAX_POST_PARAMETERS",
        ),
        // Physics, networking and scripting.
        limit(
            "physics-layers",
            "Physics, networking and scripting",
            "Collision layers",
            "project",
            count(ackee_physics::MAX_LAYERS),
            count(ackee_physics::MAX_LAYERS),
            "The project's configuration is refused.",
            None,
            "ackee_physics::MAX_LAYERS",
        ),
        limit(
            "clients",
            "Physics, networking and scripting",
            "Clients one server accepts",
            "server",
            count(ackee_net::config::NetConfig::MAX_CLIENTS as usize),
            count(ackee_net::config::NetConfig::MAX_CLIENTS as usize),
            "The configuration is refused.",
            Some("ADR 0020"),
            "ackee_net::config::NetConfig::MAX_CLIENTS",
        ),
        limit(
            "message-size",
            "Physics, networking and scripting",
            "Bytes in one network message",
            "message",
            Value::Bytes(ackee_net::transport::MAX_MESSAGE_BYTES as u64),
            Value::Bytes(ackee_net::transport::MAX_MESSAGE_BYTES as u64),
            "Sending it fails with `TooLarge`.",
            Some("ADR 0019"),
            "ackee_net::transport::MAX_MESSAGE_BYTES",
        ),
        limit(
            "rpc-size",
            "Physics, networking and scripting",
            "Bytes in one RPC",
            "call",
            Value::Bytes(ackee_net::rpc::MAX_RPC_BYTES as u64),
            Value::Bytes(ackee_net::rpc::MAX_RPC_BYTES as u64),
            "Refused at both ends with `TooLarge`.",
            Some("ADR 0022"),
            "ackee_net::rpc::MAX_RPC_BYTES",
        ),
        limit(
            "input-actions",
            "Physics, networking and scripting",
            "Networked input actions",
            "input map",
            count(ackee_net::input::MAX_ACTIONS),
            count(ackee_net::input::MAX_ACTIONS),
            "The rest, in name order, are not sent.",
            None,
            "ackee_net::input::MAX_ACTIONS",
        ),
        limit(
            "graph-instructions",
            "Physics, networking and scripting",
            "Instructions one graph event runs",
            "event",
            Value::Count(u64::from(ackee_graph::vm::INSTRUCTION_BUDGET)),
            Value::Count(u64::from(ackee_graph::vm::INSTRUCTION_BUDGET)),
            "The event stops with a runtime error.",
            Some("ADR 0024"),
            "ackee_graph::vm::INSTRUCTION_BUDGET",
        ),
        limit(
            "graph-call-depth",
            "Physics, networking and scripting",
            "Nested graph calls",
            "event",
            count(ackee_graph::vm::MAX_CALL_DEPTH),
            count(ackee_graph::vm::MAX_CALL_DEPTH),
            "The event stops with a runtime error.",
            Some("ADR 0024"),
            "ackee_graph::vm::MAX_CALL_DEPTH",
        ),
        limit(
            "graph-expansion",
            "Physics, networking and scripting",
            "Nodes in a graph after its macros expand",
            "graph",
            count(ackee_graph::compile::MAX_EXPANSION),
            count(ackee_graph::compile::MAX_EXPANSION),
            "The graph does not compile.",
            Some("ADR 0024"),
            "ackee_graph::compile::MAX_EXPANSION",
        ),
    ]
}

/// One limit by its id. Panics on an id the table does not have, which is a typo in the engine
/// rather than anything a user can cause.
pub fn limit(id: &str) -> Limit {
    all()
        .into_iter()
        .find(|limit| limit.id == id)
        .unwrap_or_else(|| panic!("no limit named `{id}`"))
}

/// Where a warning sends its reader for one limit: the page and the row.
pub fn link(id: &str) -> String {
    format!("limits.md#{id}")
}

/// Where the book keeps the generated page, relative to the repository.
pub fn book_page_path() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/book/src/limits.md")
}

/// The book's Limits page.
pub fn book_page() -> String {
    const HEADER: &str = r#"<!-- Generated by `cargo run -p ackee_engine --example limits_reference`.
Edit the table in `crates/ackee_engine/src/limits.rs`, not this file. -->

# Limits

Every limit the engine has, in one place: how many of something a model, a scene, a frame or a
tier can have, what happens past it, and the decision record that set it. The **Full** column is
a desktop GPU with compute and storage buffers; **Downlevel** is a WebGL2-class device (see
[3D rendering](rendering.md)). A dash is a feature that tier does not have.

This page is generated from the engine's own constants, and a test fails when the two disagree,
so the numbers here are the numbers the engine enforces. `ackee import` and the editor's asset
inspector link to the row a model runs into.

Where a limit is **the device's**, it is whatever the GPU reports, and drivers differ by orders
of magnitude: an RTX 4070 under Vulkan or D3D12 reports millions of ray-traced instances and
hundreds of thousands of bindless textures, while integrated GPUs and older drivers report far
fewer. The engine asks for what the adapter offers and falls back as the row says when a scene
needs more.
"#;
    let mut text = String::from(HEADER);
    let mut area = "";
    for limit in all() {
        if limit.area != area {
            area = limit.area;
            text.push_str(&format!(
                "\n## {area}\n\n| Limit | Full | Downlevel | Per | Past it | Set by |\n\
                 |---|---|---|---|---|---|\n"
            ));
        }
        text.push_str(&format!(
            "| <a id=\"{}\"></a>{} | {} | {} | {} | {} | {} |\n",
            limit.id,
            limit.what,
            limit.full.text(),
            limit.downlevel.text(),
            limit.per,
            limit.past,
            match limit.adr {
                Some(adr) => format!("{adr}; `{}`", limit.constant),
                None => format!("`{}`", limit.constant),
            },
        ));
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_print_the_way_the_page_says_them() {
        assert_eq!(Value::Count(65_536).text(), "65,536");
        assert_eq!(Value::Count(192).text(), "192");
        assert_eq!(Value::Count(1_000_000).text(), "1,000,000");
        assert_eq!(Value::Bytes(64 * 1024).text(), "64 KiB");
        assert_eq!(Value::Bytes(1000).text(), "1,000 bytes");
    }

    #[test]
    fn every_id_is_unique_and_every_row_says_what_happens_past_it() {
        let limits = all();
        for (i, limit) in limits.iter().enumerate() {
            assert!(
                limits[..i].iter().all(|other| other.id != limit.id),
                "`{}` twice",
                limit.id
            );
            assert!(
                limit.past.ends_with('.'),
                "`{}` says what happens",
                limit.id
            );
            assert!(!limit.what.is_empty() && !limit.constant.is_empty());
        }
    }
}
