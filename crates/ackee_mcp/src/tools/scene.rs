//! `scene.*`: reading and editing the open scene.
//!
//! Every change goes through `Editor`, so undo, prefab overrides, unique names and the
//! document's own validation come for free and each call is one step in the History panel.
//! Entities are addressed by the scene id the hierarchy reports, never by runtime bits.

use ackee_editor_core::{ComponentView, DropTarget, Editor, HierarchyRow, Preset, PropertyRow};
use ackee_engine::core::math::Vec3;
use ackee_engine::ecs::Entity;
use ackee_engine::scene::Transform;
use ackee_engine::scene::format::{EntityDesc, EnvironmentDesc, TransformDesc};
use serde_json::{Map, Value, json};

use crate::desc::{Args, Param, ParamType, Permission, ResourceDesc, ToolDesc};
use crate::progress::CallCtx;
use crate::session::{Session, Shared};
use crate::tools::{compact, failed, maybe, page};
use crate::toolset::{ResourceContents, ToolError, ToolOutput, ToolSet};
use crate::value::{self, Entities};

const PRESETS: &[&str] = &[
    "Empty",
    "Cube",
    "Sphere",
    "Plane",
    "Capsule",
    "Physics Cube",
    "Directional Light",
    "Point Light",
    "Spot Light",
    "Camera",
    "Sprite",
    "2D Camera",
    "Particle Emitter",
    "Room",
    "Portal",
];

const VEC3: ParamType = ParamType::Array(&ParamType::Number);

const WHERE: &[&str] = &["into", "before", "after"];

/// The sections of an entity's description `scene.set_section` writes: every field of
/// `EntityDesc` but the four with tools of their own (`id`, `transform`, `components`,
/// `children`) and `prefab`, which `scene.make_prefab` and `scene.instantiate` own. The
/// scene tests hold this to the struct, so a section added to the format fails them until it
/// is listed here.
pub const SECTIONS: &[&str] = &[
    "name",
    "mesh",
    "material",
    "camera",
    "directional_light",
    "point_light",
    "spot_light",
    "rect_light",
    "disc_light",
    "light_probes",
    "reflection_probe",
    "planar_reflection",
    "render_volume",
    "sky_atmosphere",
    "fog_volume",
    "decal",
    "terrain",
    "streaming_source",
    "rigid_body",
    "collider",
    "joint",
    "character_controller",
    "sprite",
    "camera_2d",
    "particles",
    "effect",
    "trail",
    "property_animation",
    "animator",
    "character",
    "socket",
    "hair",
    "cloth",
    "ragdoll",
    "replicated",
    "wind_zone",
    "nav_link",
    "nav_area",
    "reverb_zone",
    "streaming_volume",
    "blackboard",
    "behaviour",
    "perception",
    "perceivable",
    "vehicle",
    "traffic",
    "gate",
    "gate_progress",
    "snap_points",
    "road_network",
    "driving_line",
    "driver_agent",
    "deformable",
    "assembly",
    "livery",
    "water_body",
    "buoyancy",
    "swimmer",
    "weather_volume",
    "storm_cell",
    "wind_motor",
    "tags",
    "attributes",
    "smart_object",
    "state_machine",
    "abilities",
    "camera_rig",
    "cine_camera",
    "pawn",
    "room",
    "portal",
    "tilemap",
    "physics_2d",
    "light_2d",
    "skeleton_2d",
    "world_canvas",
    "destructible",
    "soft_body",
    "lens_flare",
    "vat_crowd",
    "impostor",
    "blockout",
    "spline",
    "vertex_paint",
    "procedural",
    "world_partition",
    "grid_layer",
    "data_layer",
    "painted_foliage",
    "foliage_volume",
];

pub const TOOLS: &[ToolDesc] = &[
    // ----- Reading ------------------------------------------------------------------------
    ToolDesc {
        name: "scene.hierarchy",
        title: "Scene hierarchy",
        summary: "Lists the open scene's entities, parents before their children.",
        details: "Each row carries the `id` every other `scene.*` tool takes. An entity \
                  inherited from a prefab has an id that lasts only as long as the session \
                  and cannot be edited on its own; change the instance instead.",
        permission: Permission::Read,
        params: &[
            Param::optional("offset", ParamType::COUNT, "Skip this many rows"),
            Param::optional("limit", ParamType::COUNT, "Return at most this many"),
        ],
        result: "the scene's file, environment, globals and entity count, and one row per \
                 entity with its id, label, depth, kind, prefab and whether it has children.",
        read_only: true,
        long_running: false,
    },
    ToolDesc {
        name: "scene.entity",
        title: "Inspect an entity",
        summary: "Describes one entity: its transforms, its description and its components.",
        details: "`components` is the inspector's view: every gameplay component with its \
                  reflected properties, their types, metadata, values and whether the scene \
                  overrides the component's default.",
        permission: Permission::Read,
        params: &[Param::required(
            "entity",
            ParamType::INT,
            "The entity's scene id",
        )],
        result: "the entity's id, name, kind, prefab, local and world transforms, its \
                 description as the scene stores it, its children's ids and its components.",
        read_only: true,
        long_running: false,
    },
    ToolDesc {
        name: "scene.find",
        title: "Find entities by name",
        summary: "Lists the entities whose name contains some text, ignoring case.",
        details: "The rows are `scene.hierarchy`'s, in its order, so a level builder can find \
                  what it made without paging through the whole scene.",
        permission: Permission::Read,
        params: &[Param::required(
            "name_contains",
            ParamType::Text,
            "Text the name must contain; case is ignored",
        )],
        result: "how many entities matched and one hierarchy row for each.",
        read_only: true,
        long_running: false,
    },
    ToolDesc {
        name: "scene.history",
        title: "Undo history",
        summary: "What `scene.undo` and `scene.redo` would do, and whether the scene is dirty.",
        details: "",
        permission: Permission::Read,
        params: &[],
        result: "the undo stack's labels oldest first, the next undo and redo, and whether \
                 the scene has unsaved changes.",
        read_only: true,
        long_running: false,
    },
    // ----- The scene itself ---------------------------------------------------------------
    ToolDesc {
        name: "scene.open",
        title: "Open a scene",
        summary: "Opens another scene, replacing the one in the session.",
        details: "Unsaved changes are lost unless `discard` says so on purpose.",
        permission: Permission::Edit,
        params: &[
            Param::required("path", ParamType::Path, "The scene, under the asset root"),
            Param::optional(
                "discard",
                ParamType::Bool,
                "Open it even though the current scene has unsaved changes",
            ),
        ],
        result: "the new scene's file and entity count.",
        read_only: false,
        long_running: false,
    },
    ToolDesc {
        name: "scene.save",
        title: "Save the scene",
        summary: "Writes the open scene back to its own file.",
        details: "",
        permission: Permission::Edit,
        params: &[],
        result: "the path written.",
        read_only: false,
        long_running: false,
    },
    ToolDesc {
        name: "scene.save_as",
        title: "Save the scene as",
        summary: "Writes the open scene under a new name in the asset root.",
        details: "Asset paths in a scene are relative to the asset root, so a scene cannot \
                  be saved outside it; `file_name` is a name, not a path.",
        permission: Permission::Edit,
        params: &[Param::required(
            "file_name",
            ParamType::Text,
            "The file name, with or without `.ron`",
        )],
        result: "the path written.",
        read_only: false,
        long_running: false,
    },
    ToolDesc {
        name: "scene.undo",
        title: "Undo",
        summary: "Undoes the last change.",
        details: "",
        permission: Permission::Edit,
        params: &[],
        result: "what was undone and what can be undone next.",
        read_only: false,
        long_running: false,
    },
    ToolDesc {
        name: "scene.redo",
        title: "Redo",
        summary: "Redoes the last undone change.",
        details: "",
        permission: Permission::Edit,
        params: &[],
        result: "what was redone and what can be redone next.",
        read_only: false,
        long_running: false,
    },
    // ----- Creating and removing ------------------------------------------------------------
    ToolDesc {
        name: "scene.create",
        title: "Create an entity",
        summary: "Adds one of the editor's ready-made entities to the scene.",
        details: "The name is made unique the way the editor's Create menu does.",
        permission: Permission::Edit,
        params: &[
            Param::required("preset", ParamType::Enum(PRESETS), "Which entity to create"),
            Param::optional("name", ParamType::Text, "A name for it"),
            Param::optional("position", VEC3, "Where to put it, as [x, y, z]"),
        ],
        result: "the new entity's id and name.",
        read_only: false,
        long_running: false,
    },
    ToolDesc {
        name: "scene.create_in",
        title: "Create a child",
        summary: "Adds a ready-made entity as the last child of another.",
        details: "Its position is relative to the parent.",
        permission: Permission::Edit,
        params: &[
            Param::required("parent", ParamType::INT, "The parent's scene id"),
            Param::required("preset", ParamType::Enum(PRESETS), "Which entity to create"),
            Param::optional("name", ParamType::Text, "A name for it"),
            Param::optional("position", VEC3, "Where to put it, relative to the parent"),
        ],
        result: "the new entity's id and name.",
        read_only: false,
        long_running: false,
    },
    ToolDesc {
        name: "scene.instantiate",
        title: "Place a prefab or model",
        summary: "Puts a prefab or glTF model from the asset root into the scene.",
        details: "",
        permission: Permission::Edit,
        params: &[
            Param::required("asset", ParamType::Path, "The prefab or model"),
            Param::optional("position", VEC3, "Where to put it, as [x, y, z]"),
        ],
        result: "the new entity's id and name.",
        read_only: false,
        long_running: false,
    },
    ToolDesc {
        name: "scene.duplicate",
        title: "Duplicate",
        summary: "Copies an entity and its children next to it.",
        details: "",
        permission: Permission::Edit,
        params: &[Param::required(
            "entity",
            ParamType::INT,
            "The entity's scene id",
        )],
        result: "the copy's id and name.",
        read_only: false,
        long_running: false,
    },
    ToolDesc {
        name: "scene.delete",
        title: "Delete",
        summary: "Removes an entity and its children.",
        details: "",
        permission: Permission::Edit,
        params: &[Param::required(
            "entity",
            ParamType::INT,
            "The entity's scene id",
        )],
        result: "what was deleted.",
        read_only: false,
        long_running: false,
    },
    // ----- Moving and naming ----------------------------------------------------------------
    ToolDesc {
        name: "scene.rename",
        title: "Rename",
        summary: "Gives an entity a new name, made unique if it is taken.",
        details: "",
        permission: Permission::Edit,
        params: &[
            Param::required("entity", ParamType::INT, "The entity's scene id"),
            Param::required("name", ParamType::Text, "The new name"),
        ],
        result: "the name the entity ended up with.",
        read_only: false,
        long_running: false,
    },
    ToolDesc {
        name: "scene.reorder",
        title: "Reorder",
        summary: "Moves a top-level entity to another place in the scene's order.",
        details: "Indices are into the scene's top-level entities, in file order.",
        permission: Permission::Edit,
        params: &[
            Param::required("from", ParamType::COUNT, "The entity's index now"),
            Param::required("to", ParamType::COUNT, "Where it should end up"),
        ],
        result: "the new order's top-level ids.",
        read_only: false,
        long_running: false,
    },
    ToolDesc {
        name: "scene.reparent",
        title: "Reparent",
        summary: "Moves entities under another parent, or between siblings.",
        details: "`where` is `into` (the last children of `target`, or the end of the scene \
                  when there is none), `before` or `after`.",
        permission: Permission::Edit,
        params: &[
            Param::required(
                "entities",
                ParamType::Array(&ParamType::INT),
                "The scene ids to move",
            ),
            Param::required("where", ParamType::Enum(WHERE), "Where they go"),
            Param::optional(
                "target",
                ParamType::INT,
                "The entity they go into or beside; the scene's top level with `into` and \
                 no target",
            ),
        ],
        result: "the entities that moved.",
        read_only: false,
        long_running: false,
    },
    ToolDesc {
        name: "scene.set_transform",
        title: "Move an entity",
        summary: "Sets an entity's position, rotation and scale.",
        details: "Anything left out is kept. The rotation is degrees around X, Y and Z, \
                  applied in that order. With `world` the transform is in world space, as \
                  the scene view's gizmo works; otherwise it is relative to the parent.",
        permission: Permission::Edit,
        params: &[
            Param::required("entity", ParamType::INT, "The entity's scene id"),
            Param::optional("position", VEC3, "Where it goes, as [x, y, z]"),
            Param::optional(
                "rotation",
                VEC3,
                "Euler angles in degrees, as the scene file writes them: [x, y, z] applied Y, then X, then Z",
            ),
            Param::optional("scale", VEC3, "Scale along each axis"),
            Param::optional("world", ParamType::Bool, "Read the values as world space"),
        ],
        result: "the entity's local and world transforms afterwards.",
        read_only: false,
        long_running: false,
    },
    ToolDesc {
        name: "scene.set_section",
        title: "Set an engine section",
        summary: "Writes one engine section of an entity -- a mesh, a light, a collider, a \
                  body, fog, a decal -- as the inspector does.",
        details: "`value` has the shape `scene.entity` reports the section in under \
                  `description`, so a section read there can be changed and sent back. \
                  Enums are written the way serde writes them to JSON: a variant without \
                  data is its name (`\"Cube\"`, `\"Fixed\"`), one with data an object of one \
                  key (`{\"Gltf\": \"models/rock.glb\"}`, `{\"Capsule\": {\"radius\": 0.4, \
                  \"half_height\": 0.5}}`). Fields a section leaves out take their defaults. \
                  `null` removes the section; `value` must be passed, so leaving it out is \
                  an error rather than a removal. With `merge`, `value` is an object merged \
                  into the section as it stands (or into an empty one), object by object, so \
                  `{\"intensity\": 4000}` changes one field of a light; an enum given another \
                  variant is replaced rather than merged. On a prefab instance the change is \
                  stored as the instance's override, and a section the prefab defines cannot \
                  be removed from the instance. One undo step.",
        permission: Permission::Edit,
        params: &[
            Param::required("entity", ParamType::INT, "The entity's scene id"),
            Param::required(
                "section",
                ParamType::Enum(SECTIONS),
                "Which section of the description",
            ),
            Param::optional(
                "value",
                ParamType::Any,
                "The section's new value, as `scene.entity` shows it; `null` removes it",
            ),
            Param::optional(
                "merge",
                ParamType::Bool,
                "Merge an object into the section rather than replace it",
            ),
        ],
        result: "the entity's id, the section's name and its value afterwards (absent when \
                 the entity has none), and, on a prefab instance, whether the prefab \
                 defines the section.",
        read_only: false,
        long_running: false,
    },
    ToolDesc {
        name: "scene.make_prefab",
        title: "Make a prefab",
        summary: "Writes an entity and its children to a prefab file and, by default, turns \
                  the entity into an instance of it.",
        details: "The prefab is the scene format's: one entity, at the origin, with its \
                  children and no ids; the instance keeps the entity's place, transform and \
                  id. Writing the file and replacing the entity are one undo step, and \
                  undoing takes the file away again (or back to what it held). An existing \
                  file is written over only with `overwrite`, and then every instance of it \
                  in the scene shows the new contents. Entities the prefab defines are \
                  given ids when spawned, so a property that pointed at one of the entity's \
                  children stops resolving once it is replaced.",
        permission: Permission::Edit,
        params: &[
            Param::required("entity", ParamType::INT, "The entity's scene id"),
            Param::required(
                "path",
                ParamType::Path,
                "The prefab to write under the asset root, such as `prefabs/lamp.ron`",
            ),
            Param::optional(
                "replace",
                ParamType::Bool,
                "Turn the entity into an instance of the prefab (the default)",
            ),
            Param::optional(
                "overwrite",
                ParamType::Bool,
                "Write over a file that is already there",
            ),
        ],
        result: "the prefab's path, the entity's id and name, and whether it was replaced.",
        read_only: false,
        long_running: false,
    },
    // ----- Components and properties ---------------------------------------------------------
    ToolDesc {
        name: "scene.add_component",
        title: "Add a component",
        summary: "Puts a gameplay component on an entity, with its defaults.",
        details: "`scene.entity` lists the types a loaded module defines.",
        permission: Permission::Edit,
        params: &[
            Param::required("entity", ParamType::INT, "The entity's scene id"),
            Param::required("type", ParamType::Text, "`Type` or `module.Type`"),
        ],
        result: "the component as the inspector shows it.",
        read_only: false,
        long_running: false,
    },
    ToolDesc {
        name: "scene.remove_component",
        title: "Remove a component",
        summary: "Takes a gameplay component off an entity.",
        details: "A component the entity's prefab defines cannot be removed from the \
                  instance.",
        permission: Permission::Edit,
        params: &[
            Param::required("entity", ParamType::INT, "The entity's scene id"),
            Param::required("type", ParamType::Text, "`Type` or `module.Type`"),
        ],
        result: "what was removed.",
        read_only: false,
        long_running: false,
    },
    ToolDesc {
        name: "scene.set_property",
        title: "Set a property",
        summary: "Writes one reflected property of a gameplay component.",
        details: "The value is ordinary JSON: a number, a string, `[x, y, z]` for a vector, \
                  an object for a struct, the variant's name for an enum, and an entity's \
                  scene id for an entity reference. `scene.entity` shows each property's \
                  type.",
        permission: Permission::Edit,
        params: &[
            Param::required("entity", ParamType::INT, "The entity's scene id"),
            Param::required("component", ParamType::Text, "`Type` or `module.Type`"),
            Param::required("property", ParamType::Text, "The property's name"),
            Param::required("value", ParamType::Any, "The new value"),
        ],
        result: "the property as it now stands.",
        read_only: false,
        long_running: false,
    },
    ToolDesc {
        name: "scene.reset_property",
        title: "Reset a property",
        summary: "Drops a property's scene value so the component's default applies again.",
        details: "",
        permission: Permission::Edit,
        params: &[
            Param::required("entity", ParamType::INT, "The entity's scene id"),
            Param::required("component", ParamType::Text, "`Type` or `module.Type`"),
            Param::required("property", ParamType::Text, "The property's name"),
        ],
        result: "the property as it now stands.",
        read_only: false,
        long_running: false,
    },
    // ----- Materials and the scene's own settings ----------------------------------------------
    ToolDesc {
        name: "scene.assign_material",
        title: "Assign a material",
        summary: "Gives an entity's mesh a material file from the asset root.",
        details: "",
        permission: Permission::Edit,
        params: &[
            Param::required("entity", ParamType::INT, "The entity's scene id"),
            Param::required("material", ParamType::Path, "A `*.material.ron` file"),
        ],
        result: "the entity's material afterwards.",
        read_only: false,
        long_running: false,
    },
    ToolDesc {
        name: "scene.assign_texture",
        title: "Assign a texture",
        summary: "Gives an entity's material a base colour texture from the asset root.",
        details: "",
        permission: Permission::Edit,
        params: &[
            Param::required("entity", ParamType::INT, "The entity's scene id"),
            Param::required("texture", ParamType::Path, "An image under the asset root"),
        ],
        result: "the entity's material afterwards.",
        read_only: false,
        long_running: false,
    },
    ToolDesc {
        name: "scene.set_environment",
        title: "Scene environment",
        summary: "Changes the scene's sky, exposure, gravity, post-processing, upscaler and seed.",
        details: "`environment` holds only the fields to change; the rest are kept. The \
                  field names are the ones `scene.hierarchy` reports, such as `skybox`, \
                  `exposure`, `gravity`, `tonemapping`, `dynamic_gi`, `reflections` and \
                  `seed`. With no argument nothing changes and the current settings come \
                  back. `anti_aliasing` is `None`, `Fxaa`, `Taa`, `Fsr` or `Dlss`; the last \
                  two draw below the window's size and reconstruct it, at an \
                  `upscaler_quality` of `Native` (1x), `Quality` (1.5x, the default), \
                  `Balanced` (1.7x), `Performance` (2x) or `UltraPerformance` (3x), with a \
                  `sharpness` from 0 to 1 (0.8 by default). DLSS runs only in the player, and \
                  only where the GPU and its libraries are there; everywhere else, the \
                  editor's viewport included, it draws with FSR.",
        permission: Permission::Edit,
        params: &[Param::optional(
            "environment",
            ParamType::Any,
            "The fields to change, as an object",
        )],
        result: "the environment as it now stands.",
        read_only: false,
        long_running: false,
    },
    ToolDesc {
        name: "scene.weather_get",
        title: "Read the weather",
        summary: "The scene's weather and time of day, or the running game's while it plays.",
        details: "`live` says which: attached to a game that is playing, the state is the \
                  running simulation's and includes every field's target and how long it has \
                  left to get there; otherwise it is what the scene file says. A scene \
                  without an `environment.weather` section has no weather at all, and says \
                  so rather than reporting a default one.",
        permission: Permission::Read,
        params: &[],
        result: "whether the scene has weather, whether the state is live, the preset in \
                 force, the whole state as the scene format writes it, and, while playing, \
                 each field's current value, target and seconds remaining.",
        read_only: true,
        long_running: false,
    },
    ToolDesc {
        name: "scene.weather_set",
        title: "Set the weather",
        summary: "Applies a weather preset, changes fields of the weather, or both.",
        details: "`weather` holds only the fields to change and the rest are kept, as \
                  `scene.set_environment` does: `time_of_day`, `cloud_cover`, \
                  `precipitation`, `wetness`, `snow_cover`, `fog_density`, `wind`, `storm`, \
                  `temperature`, `latitude`, `date`, `day_length` and `advance_time`. While \
                  a game is playing this sets targets on the running weather over \
                  `transition` seconds and does not touch the scene file; while editing it \
                  changes `environment.weather` as one undo step and `transition` is \
                  ignored, because a scene opens in its weather rather than easing into it. \
                  A preset is named the way the engine names one: `storm`, or a path to a \
                  `*.weather.ron` under the asset root.",
        permission: Permission::Edit,
        params: &[
            Param::optional(
                "preset",
                ParamType::Text,
                "A preset to apply, such as `storm`",
            ),
            Param::optional(
                "weather",
                ParamType::Any,
                "The fields to change, as an object",
            ),
            Param::optional(
                "transition",
                ParamType::Number,
                "Seconds the change takes while playing; 0 is at once",
            ),
        ],
        result: "the weather afterwards, in `scene.weather_get`'s shape.",
        read_only: false,
        long_running: false,
    },
    ToolDesc {
        name: "scene.resources",
        title: "Module resources",
        summary: "Lists the loaded modules' resources (Phase 26): each one's fields, types and \
                  live values, and the values the scene starts it at.",
        details: "A module resource is a plain-data singleton a module declares, read and \
                  written by its systems. Set the scene's starting values with \
                  `scene.set_resource`.",
        permission: Permission::Read,
        params: &[],
        result: "`resources`: an array of `{ name, replicated, fields: [{ name, type, value }], \
                 scene: { field: value } }`.",
        read_only: true,
        long_running: false,
    },
    ToolDesc {
        name: "scene.set_resource",
        title: "Set a module resource",
        summary: "Sets the value the scene starts a module resource's field at (Phase 26), \
                  undoably.",
        details: "The value is written as a scene file writes it: numbers, lists of numbers \
                  for vectors, names for enums, an entity's scene id.",
        permission: Permission::Edit,
        params: &[
            Param::required("resource", ParamType::Text, "The resource, `module.Name`"),
            Param::required("field", ParamType::Text, "The field's name"),
            Param::required("value", ParamType::Any, "The field's value"),
        ],
        result: "the scene's values for that resource.",
        read_only: false,
        long_running: false,
    },
    ToolDesc {
        name: "scene.schedule",
        title: "The game's schedule",
        summary: "Lists the game's schedule as it would run: every stage, its layers, and what \
                  each system declared, the modules' systems among the engine's (Phase 26).",
        details: "Systems in one layer run at the same time; an exclusive system has a layer of \
                  its own. `modules` is the loaded modules' systems with their layers.",
        permission: Permission::Read,
        params: &[],
        result: "`text`: the schedule as the engine describes it; `modules`: an array of \
                 `{ label, stage, layer, layers, parallel, main_thread, commands, predicted, \
                 queries, resources, after, before }`.",
        read_only: true,
        long_running: false,
    },
    ToolDesc {
        name: "scene.set_globals",
        title: "Scene globals",
        summary: "Replaces the scene's named numbers, which gameplay and graphs read.",
        details: "The whole table is replaced, so pass every global the scene should keep.",
        permission: Permission::Edit,
        params: &[Param::required(
            "globals",
            ParamType::Any,
            "An object of name to number",
        )],
        result: "the globals as they now stand.",
        read_only: false,
        long_running: false,
    },
    ToolDesc {
        name: "scene.rules",
        title: "The game's rules",
        summary: "Lists every rule of the game's schedule (ADR 0156): the engine's named systems \
                  and the modules', with what switches each.",
        details: "A rule switched off does not run and keeps its place in the order. While the \
                  editor plays, `on` is the running game's switch; otherwise it is what the \
                  project's `[rules]` and the scene's `rules` map make it.",
        permission: Permission::Read,
        params: &[],
        result: "`rules`: an array of `{ name, stage, module, replaced_by, project_off, scene, on }` \
                 (`module` null for the engine's own, `scene` null where the scene does not \
                 name it).",
        read_only: true,
        long_running: false,
    },
    ToolDesc {
        name: "scene.set_rule",
        title: "Switch a rule",
        summary: "Switches a rule of the game's schedule on or off (ADR 0156).",
        details: "While editing it sets the scene's `rules` map, as one undo step; leave `on` out \
                  to start the rule as the project does. While the editor plays it switches the \
                  running game's rule and leaves the scene alone. A rule a module system \
                  replaces cannot be switched on.",
        permission: Permission::Edit,
        params: &[
            Param::required(
                "name",
                ParamType::Text,
                "The rule: `physics`, `my_game.steer`",
            ),
            Param::optional(
                "on",
                ParamType::Bool,
                "On or off; left out, as the project starts it",
            ),
        ],
        result: "the rule as it now stands, as `scene.rules` gives it.",
        read_only: false,
        long_running: false,
    },
    ToolDesc {
        name: "scene.data_rules",
        title: "The scene's data rules",
        summary: "Lists the rules the scene's rules file declares (ADR 0159), what is wrong with \
                  any that would not run, and the functions a rule can call.",
        details: "A rule calls a function by name when its trigger fires, or on every run of its \
                  stage, for each entity with the components it names. Each is also a rule of the \
                  schedule, `rules.<name>`, which `scene.set_rule` switches.",
        permission: Permission::Read,
        params: &[],
        result: "`file` (null when the scene has none); `rules`: each as `scene.set_data_rule` \
                 takes it, with `problem` (null when it runs) and, while playing, `calls`; \
                 `functions`: `{ name, params: [{ name, type }], component }`.",
        read_only: true,
        long_running: false,
    },
    ToolDesc {
        name: "scene.set_data_rule",
        title: "Add or change a data rule",
        summary: "Writes a rule to the scene's rules file (ADR 0159), as one undo step.",
        details: "A rule of the same name is replaced whole; give `replaces` to rename one. A \
                  scene without a rules file gets one beside it. A rule that names something no \
                  loaded module has is still written, and `problem` says what.",
        permission: Permission::Edit,
        params: &[
            Param::required("name", ParamType::Text, "Unique in the file"),
            Param::required(
                "call",
                ParamType::Text,
                "`my_game.open_door`, or a component's function: `my_game.Door.open`",
            ),
            Param::optional(
                "params",
                ParamType::Any,
                "An object: the function's parameters by name",
            ),
            Param::optional(
                "trigger",
                ParamType::Enum(&["every_run", "event", "added", "changed", "removed"]),
                "What makes it run; `every_run` when left out",
            ),
            Param::optional(
                "subject",
                ParamType::Text,
                "The trigger's event or component: `physics.CollisionBegin`, `Health`",
            ),
            Param::optional(
                "with",
                ParamType::Array(&ParamType::Text),
                "Components an entity must have for the rule to be for it",
            ),
            Param::optional(
                "without",
                ParamType::Array(&ParamType::Text),
                "Components it must not have",
            ),
            Param::optional(
                "stage",
                ParamType::Enum(&["PreUpdate", "FixedUpdate", "Update", "PostUpdate"]),
                "`Update` when left out",
            ),
            Param::optional(
                "before",
                ParamType::Array(&ParamType::Text),
                "Rules of the stage it runs before",
            ),
            Param::optional(
                "after",
                ParamType::Array(&ParamType::Text),
                "Rules of the stage it runs after",
            ),
            Param::optional(
                "replaces",
                ParamType::Text,
                "The rule it takes the place of",
            ),
        ],
        result: "the rule as `scene.data_rules` lists it.",
        read_only: false,
        long_running: false,
    },
    ToolDesc {
        name: "scene.remove_data_rule",
        title: "Remove a data rule",
        summary: "Takes a rule out of the scene's rules file, as one undo step.",
        details: "",
        permission: Permission::Edit,
        params: &[Param::required("name", ParamType::Text, "The rule's name")],
        result: "what `scene.data_rules` gives afterwards.",
        read_only: false,
        long_running: false,
    },
    ToolDesc {
        name: "scene.set_rules_file",
        title: "Name the scene's rules file",
        summary: "Points the scene at another rules file, as one undo step.",
        details: "Several scenes may share one. Leave `path` out to take the file off the scene; \
                  the file itself stays.",
        permission: Permission::Edit,
        params: &[Param::optional(
            "path",
            ParamType::Text,
            "Relative to the asset directory: `town.data_rules.ron`",
        )],
        result: "what `scene.data_rules` gives afterwards.",
        read_only: false,
        long_running: false,
    },
];

const RESOURCES: &[ResourceDesc] = &[ResourceDesc {
    uri: "ackee://scene/current",
    name: "current scene",
    title: "The open scene",
    summary: "The scene as it stands in the session, unsaved changes included.",
    mime_type: "text/x-ron",
}];

/// The `scene.*` tools.
#[derive(Debug)]
pub struct SceneTools {
    session: Shared,
}

impl SceneTools {
    pub fn new(session: Shared) -> Self {
        Self { session }
    }
}

impl ToolSet for SceneTools {
    fn area(&self) -> &'static str {
        "scene"
    }

    fn tools(&self) -> &'static [ToolDesc] {
        TOOLS
    }

    fn call(
        &mut self,
        desc: &'static ToolDesc,
        args: &Args,
        _ctx: &CallCtx<'_>,
    ) -> Result<ToolOutput, ToolError> {
        let mut session = self.session.borrow_mut();
        let session = &mut session;
        match desc.name {
            "scene.hierarchy" => hierarchy(session, args),
            "scene.entity" => entity_info(session, args),
            "scene.find" => find(session, args),
            "scene.history" => Ok(ToolOutput::json(history(session.editor()))),
            "scene.open" => open(session, args),
            "scene.save" => save(session),
            "scene.save_as" => save_as(session, args),
            "scene.undo" => step(session, true),
            "scene.redo" => step(session, false),
            "scene.create" => create(session, args, None),
            "scene.create_in" => {
                let parent = entity_of(session.editor(), args.int("parent")?)?;
                create(session, args, Some(parent))
            }
            "scene.instantiate" => instantiate(session, args),
            "scene.duplicate" => duplicate(session, args),
            "scene.delete" => delete(session, args),
            "scene.rename" => rename(session, args),
            "scene.reorder" => reorder(session, args),
            "scene.reparent" => reparent(session, args),
            "scene.set_transform" => set_transform(session, args),
            "scene.set_section" => set_section(session, args),
            "scene.make_prefab" => make_prefab(session, args),
            "scene.add_component" => add_component(session, args),
            "scene.remove_component" => remove_component(session, args),
            "scene.set_property" => set_property(session, args),
            "scene.reset_property" => reset_property(session, args),
            "scene.assign_material" => assign(session, args, true),
            "scene.assign_texture" => assign(session, args, false),
            "scene.set_environment" => set_environment(session, args),
            "scene.weather_get" => Ok(ToolOutput::json(weather_json(session.editor()))),
            "scene.weather_set" => weather_set(session, args),
            "scene.set_globals" => set_globals(session, args),
            "scene.rules" => Ok(ToolOutput::json(rules_json(session.editor_mut()))),
            "scene.set_rule" => set_rule(session, args),
            "scene.data_rules" => data_rules_output(session),
            "scene.set_data_rule" => set_data_rule(session, args),
            "scene.remove_data_rule" => {
                let name = args.text("name")?.to_owned();
                failed(session.editor_mut().remove_data_rule(&name))?;
                data_rules_output(session)
            }
            "scene.set_rules_file" => {
                let path = args.opt_text("path")?.map(str::to_owned);
                failed(session.editor_mut().set_rules_file(path))?;
                data_rules_output(session)
            }
            "scene.resources" => Ok(ToolOutput::json(resources_json(session.editor()))),
            "scene.set_resource" => set_resource(session, args),
            "scene.schedule" => Ok(ToolOutput::json(schedule_json(session.editor_mut()))),
            other => Err(ToolError::new(format!("`{other}` has no handler"))),
        }
    }

    fn resource_descs(&self) -> &'static [ResourceDesc] {
        RESOURCES
    }

    fn read_resource(&mut self, uri: &str) -> Option<Result<Vec<ResourceContents>, ToolError>> {
        if uri != "ackee://scene/current" {
            return None;
        }
        let session = self.session.borrow();
        let text = session.editor().document().to_ron();
        Some(Ok(vec![ResourceContents::text(uri, "text/x-ron", text)]))
    }
}

// ----- Addressing ----------------------------------------------------------------------------

/// The entity a scene id names.
fn entity_of(editor: &Editor, id: i64) -> Result<Entity, ToolError> {
    u64::try_from(id)
        .ok()
        .and_then(|id| editor.entity_with_scene_id(id))
        .ok_or_else(|| ToolError::new(format!("no entity in this scene has the id {id}")))
}

/// How a client and the engine name entities to each other.
struct SceneEntities<'a>(&'a Editor);

impl Entities for SceneEntities<'_> {
    fn id_of(&self, bits: u64) -> Option<u64> {
        self.0.scene_id(Entity::from_bits(bits))
    }

    fn bits_of(&self, id: u64) -> Option<u64> {
        self.0.entity_with_scene_id(id).map(Entity::to_bits)
    }
}

fn id_json(editor: &Editor, entity: Entity) -> Value {
    maybe(editor.scene_id(entity))
}

// ----- Reading -------------------------------------------------------------------------------

fn hierarchy(session: &mut Session, args: &Args) -> Result<ToolOutput, ToolError> {
    let editor = session.editor();
    let rows: Vec<Value> = editor
        .hierarchy()
        .iter()
        .map(|row| row_json(editor, row))
        .collect();
    let total = rows.len();
    let (shown, next) = page(
        &rows,
        args.opt_int("offset")?.unwrap_or(0),
        args.opt_int("limit")?,
    );
    Ok(ToolOutput::json(compact([
        ("scene", scene_json(session)),
        ("entities", json!(total)),
        ("rows", json!(shown)),
        ("nextOffset", next),
    ])))
}

fn row_json(editor: &Editor, row: &HierarchyRow) -> Value {
    compact([
        ("id", id_json(editor, row.entity)),
        ("label", json!(row.label)),
        ("depth", json!(row.depth)),
        ("hasChildren", json!(row.has_children)),
        ("kind", json!(format!("{:?}", row.kind))),
        ("prefab", maybe(row.prefab.clone())),
        (
            "index",
            match &row.path {
                Some(path) if path.len() == 1 => json!(path[0]),
                _ => Value::Null,
            },
        ),
        ("editable", json!(row.path.is_some())),
    ])
}

/// The scene's own settings, which belong to no entity.
fn scene_json(session: &Session) -> Value {
    let editor = session.editor();
    let document = editor.document();
    compact([
        (
            "path",
            maybe(editor.scene_path().map(|path| session.asset_name(path))),
        ),
        ("title", json!(editor.scene_title())),
        ("dirty", json!(editor.is_dirty())),
        (
            "environment",
            serde_json::to_value(&document.environment).unwrap_or(Value::Null),
        ),
        (
            "globals",
            serde_json::to_value(&document.globals).unwrap_or(Value::Null),
        ),
    ])
}

fn find(session: &mut Session, args: &Args) -> Result<ToolOutput, ToolError> {
    let wanted = args.text("name_contains")?.to_lowercase();
    let editor = session.editor();
    let rows: Vec<Value> = editor
        .hierarchy()
        .iter()
        .filter(|row| row.label.to_lowercase().contains(&wanted))
        .map(|row| row_json(editor, row))
        .collect();
    Ok(ToolOutput::json(json!({
        "count": rows.len(),
        "rows": rows,
    })))
}

fn entity_info(session: &mut Session, args: &Args) -> Result<ToolOutput, ToolError> {
    let entity = entity_of(session.editor(), args.int("entity")?)?;
    Ok(ToolOutput::json(describe(session, entity)))
}

fn describe(session: &mut Session, entity: Entity) -> Value {
    let components: Vec<Value> = {
        let views = session.editor_mut().components(entity);
        let editor = session.editor();
        views
            .iter()
            .map(|view| component_json(editor, view))
            .collect()
    };
    let editor = session.editor();
    let row = editor
        .hierarchy()
        .into_iter()
        .find(|row| row.entity == entity);
    compact([
        ("id", id_json(editor, entity)),
        ("label", maybe(row.as_ref().map(|row| row.label.clone()))),
        (
            "kind",
            maybe(row.as_ref().map(|row| format!("{:?}", row.kind))),
        ),
        (
            "prefab",
            maybe(row.as_ref().and_then(|row| row.prefab.clone())),
        ),
        (
            "editable",
            json!(row.as_ref().is_some_and(|row| row.path.is_some())),
        ),
        (
            "parent",
            maybe(
                editor
                    .parent_of(entity)
                    .map(|parent| editor.scene_id(parent).map_or(Value::Null, Value::from)),
            ),
        ),
        (
            "children",
            json!(
                editor
                    .children_of(entity)
                    .iter()
                    .map(|&child| id_json(editor, child))
                    .collect::<Vec<_>>()
            ),
        ),
        (
            "transform",
            maybe(editor.transform(entity).map(transform_json)),
        ),
        (
            "worldTransform",
            maybe(editor.world_transform(entity).map(transform_json)),
        ),
        (
            "description",
            editor
                .description(entity)
                .and_then(|desc| serde_json::to_value(&desc).ok())
                .unwrap_or(Value::Null),
        ),
        ("components", json!(components)),
    ])
}

fn component_json(editor: &Editor, view: &ComponentView) -> Value {
    let entities = SceneEntities(editor);
    let properties: Vec<Value> = view
        .properties
        .iter()
        .map(|property| property_json(property, &entities))
        .collect();
    compact([
        ("type", json!(view.type_name)),
        ("qualified", maybe(view.qualified.clone())),
        ("language", maybe(view.language.clone())),
        ("inherited", json!(view.inherited)),
        ("properties", json!(properties)),
    ])
}

fn property_json(property: &PropertyRow, entities: &dyn Entities) -> Value {
    compact([
        ("name", json!(property.name)),
        ("type", value::type_json(&property.ty)),
        ("meta", value::meta_json(&property.meta)),
        (
            "value",
            value::to_json_typed(&property.value, &property.ty, entities),
        ),
        ("overridden", json!(property.overridden)),
    ])
}

/// A transform the way the scene file writes one, so the angles a client reads are the
/// angles it would see in the `.ron`.
fn transform_json(transform: Transform) -> Value {
    let desc = TransformDesc::from_transform(&transform);
    json!({
        "position": desc.translation,
        "rotation": desc.rotation,
        "quaternion": [
            transform.rotation.x,
            transform.rotation.y,
            transform.rotation.z,
            transform.rotation.w,
        ],
        "scale": desc.scale,
    })
}

fn history(editor: &Editor) -> Value {
    let history = editor.history();
    json!({
        "undo": maybe(history.undo_label().map(str::to_string)),
        "redo": maybe(history.redo_label().map(str::to_string)),
        "stack": history.undo_labels().collect::<Vec<_>>(),
        "dirty": editor.is_dirty(),
    })
}

// ----- The scene itself -----------------------------------------------------------------------

fn open(session: &mut Session, args: &Args) -> Result<ToolOutput, ToolError> {
    let relative = args.text("path")?;
    let path = session.asset_path(relative)?;
    let discard = args.bool("discard", false)?;
    if session.editor().is_dirty() && !discard {
        return Err(ToolError::new(
            "the open scene has unsaved changes: save it, or pass `discard: true`",
        ));
    }
    failed(session.editor_mut().open_scene(&path))?;
    Ok(ToolOutput::json(json!({
        "scene": scene_json(session),
        "entities": session.editor().hierarchy().len(),
    })))
}

fn save(session: &mut Session) -> Result<ToolOutput, ToolError> {
    let path = failed(session.editor_mut().save())?;
    Ok(ToolOutput::json(json!({
        "path": session.asset_name(&path),
    })))
}

fn save_as(session: &mut Session, args: &Args) -> Result<ToolOutput, ToolError> {
    let name = args.text("file_name")?;
    let path = failed(session.editor_mut().save_as(name))?;
    Ok(ToolOutput::json(json!({
        "path": session.asset_name(&path),
    })))
}

fn step(session: &mut Session, undo: bool) -> Result<ToolOutput, ToolError> {
    let editor = session.editor_mut();
    let label = if undo {
        editor.history().undo_label().map(str::to_string)
    } else {
        editor.history().redo_label().map(str::to_string)
    };
    if label.is_none() {
        return Err(ToolError::new(if undo {
            "there is nothing to undo"
        } else {
            "there is nothing to redo"
        }));
    }
    failed(if undo { editor.undo() } else { editor.redo() })?;
    let mut result = history(session.editor());
    result["applied"] = maybe(label);
    Ok(ToolOutput::json(result))
}

// ----- Creating and removing --------------------------------------------------------------------

fn preset_named(name: &str) -> Result<Preset, ToolError> {
    Preset::ALL
        .into_iter()
        .find(|preset| preset.label() == name)
        .ok_or_else(|| ToolError::new(format!("`{name}` is not one of the editor's presets")))
}

fn vec3(args: &Args, name: &str) -> Result<Option<Vec3>, ToolError> {
    let Some(values) = args.opt_array(name)? else {
        return Ok(None);
    };
    if values.len() != 3 {
        return Err(ToolError::new(format!("`{name}` needs three numbers")));
    }
    let mut out = [0.0f32; 3];
    for (index, value) in values.iter().enumerate() {
        out[index] = value
            .as_f64()
            .ok_or_else(|| ToolError::new(format!("`{name}[{index}]` is not a number")))?
            as f32;
    }
    Ok(Some(Vec3::from(out)))
}

fn create(
    session: &mut Session,
    args: &Args,
    parent: Option<Entity>,
) -> Result<ToolOutput, ToolError> {
    let preset = preset_named(args.text("preset")?)?;
    let name = args.opt_text("name")?.map(str::to_string);
    let position = vec3(args, "position")?;
    let mut entity_desc = preset.entity();
    if let Some(name) = name {
        entity_desc.name = Some(name);
    }
    if let Some(position) = position {
        entity_desc.transform.translation = position.to_array();
    }
    let label = format!("Create {}", preset.label());
    let entity = failed(session.editor_mut().create_in(parent, entity_desc, &label))?;
    let id = scene_id(session.editor(), entity)?;
    Ok(ToolOutput::json(created(session, id)))
}

/// The id an entity is addressed by, once it has one.
fn scene_id(editor: &Editor, entity: Entity) -> Result<u64, ToolError> {
    editor
        .scene_id(entity)
        .ok_or_else(|| ToolError::new("the entity has no scene id"))
}

/// An entity as a call that has just changed it reports it.
///
/// Applying an edit rebuilds the world, so the `Entity` a call started with is stale by the
/// time it answers; the scene id is what lasts, and everything is read back through it.
fn created(session: &Session, id: u64) -> Value {
    let editor = session.editor();
    let label = editor.entity_with_scene_id(id).and_then(|entity| {
        editor
            .hierarchy()
            .into_iter()
            .find(|row| row.entity == entity)
            .map(|row| row.label)
    });
    compact([("id", json!(id)), ("name", maybe(label))])
}

fn instantiate(session: &mut Session, args: &Args) -> Result<ToolOutput, ToolError> {
    let asset = session.asset_path(args.text("asset")?)?;
    let position = vec3(args, "position")?.unwrap_or(Vec3::ZERO);
    let entity = failed(session.editor_mut().instantiate(&asset, position))?;
    let id = scene_id(session.editor(), entity)?;
    Ok(ToolOutput::json(created(session, id)))
}

fn duplicate(session: &mut Session, args: &Args) -> Result<ToolOutput, ToolError> {
    let entity = entity_of(session.editor(), args.int("entity")?)?;
    let copy = failed(session.editor_mut().duplicate(entity))?;
    let id = scene_id(session.editor(), copy)?;
    Ok(ToolOutput::json(created(session, id)))
}

fn delete(session: &mut Session, args: &Args) -> Result<ToolOutput, ToolError> {
    let id = args.int("entity")?;
    let entity = entity_of(session.editor(), id)?;
    let name = session
        .editor()
        .description(entity)
        .and_then(|desc| desc.name);
    failed(session.editor_mut().delete(entity))?;
    Ok(ToolOutput::json(compact([
        ("deleted", json!(id)),
        ("name", maybe(name)),
        ("entities", json!(session.editor().hierarchy().len())),
    ])))
}

// ----- Moving and naming ------------------------------------------------------------------------

fn rename(session: &mut Session, args: &Args) -> Result<ToolOutput, ToolError> {
    let id = args.int("entity")?;
    let entity = entity_of(session.editor(), id)?;
    let name = args.text("name")?;
    failed(session.editor_mut().rename(entity, name))?;
    Ok(ToolOutput::json(created(session, id as u64)))
}

fn reorder(session: &mut Session, args: &Args) -> Result<ToolOutput, ToolError> {
    let from = args.int("from")?.max(0) as usize;
    let to = args.int("to")?.max(0) as usize;
    failed(session.editor_mut().reorder(from, to))?;
    let editor = session.editor();
    let order: Vec<Value> = editor
        .hierarchy()
        .iter()
        .filter(|row| row.depth == 0)
        .map(|row| id_json(editor, row.entity))
        .collect();
    Ok(ToolOutput::json(json!({ "order": order })))
}

fn reparent(session: &mut Session, args: &Args) -> Result<ToolOutput, ToolError> {
    let ids: Vec<i64> = args
        .array("entities")?
        .iter()
        .filter_map(Value::as_i64)
        .collect();
    if ids.is_empty() {
        return Err(ToolError::new("`entities` needs at least one scene id"));
    }
    let entities: Vec<Entity> = ids
        .iter()
        .map(|&id| entity_of(session.editor(), id))
        .collect::<Result<_, _>>()?;
    let target = match args.opt_int("target")? {
        Some(id) => Some(entity_of(session.editor(), id)?),
        None => None,
    };
    let target = match (args.text("where")?, target) {
        ("into", target) => DropTarget::Into(target),
        (other, None) => {
            return Err(ToolError::new(format!("`{other}` needs a `target`")));
        }
        ("before", Some(target)) => DropTarget::Before(target),
        ("after", Some(target)) => DropTarget::After(target),
        (other, _) => return Err(ToolError::new(format!("`{other}` is not a place"))),
    };
    failed(session.editor_mut().reparent(&entities, target))?;
    Ok(ToolOutput::json(json!({ "moved": ids })))
}

fn set_transform(session: &mut Session, args: &Args) -> Result<ToolOutput, ToolError> {
    let entity = entity_of(session.editor(), args.int("entity")?)?;
    let world = args.bool("world", false)?;
    let editor = session.editor();
    let current = if world {
        editor.world_transform(entity)
    } else {
        editor.transform(entity)
    }
    .ok_or_else(|| ToolError::new("the entity has no transform"))?;

    let mut transform = current;
    if let Some(position) = vec3(args, "position")? {
        transform.translation = position;
    }
    if let Some(degrees) = vec3(args, "rotation")? {
        transform.rotation = TransformDesc {
            rotation: degrees.to_array(),
            ..TransformDesc::default()
        }
        .to_transform()
        .rotation;
    }
    if let Some(scale) = vec3(args, "scale")? {
        transform.scale = scale;
    }
    let id = scene_id(editor, entity)?;
    let editor = session.editor_mut();
    failed(if world {
        editor.set_world_transform(entity, transform, None)
    } else {
        editor.set_transform(entity, transform, None)
    })?;
    editor.end_interaction();
    let editor = session.editor();
    let entity = entity_of(editor, id as i64)?;
    Ok(ToolOutput::json(compact([
        ("id", json!(id)),
        (
            "transform",
            maybe(editor.transform(entity).map(transform_json)),
        ),
        (
            "worldTransform",
            maybe(editor.world_transform(entity).map(transform_json)),
        ),
    ])))
}

// ----- Engine sections and prefabs --------------------------------------------------------------

fn set_section(session: &mut Session, args: &Args) -> Result<ToolOutput, ToolError> {
    let id = args.int("entity")?;
    let entity = entity_of(session.editor(), id)?;
    let section = args.text("section")?.to_owned();
    if !SECTIONS.contains(&section.as_str()) {
        return Err(ToolError::new(format!(
            "`{section}` is not a section this tool writes; it writes {}",
            SECTIONS.join(", ")
        )));
    }
    if !args.given("value")? {
        return Err(ToolError::new(
            "`value` is required: the section's new value, or `null` to remove it",
        ));
    }
    let value = args.value("value")?.cloned().unwrap_or(Value::Null);
    let merge = args.bool("merge", false)?;
    let current = session
        .editor()
        .description(entity)
        .ok_or_else(|| ToolError::new("the entity has no description"))?;
    let patched = patch_section(&current, &section, value, merge)?;
    failed(
        session
            .editor_mut()
            .modify(entity, &format!("Set {section}"), None, |desc| {
                *desc = patched;
            }),
    )?;
    session.editor_mut().end_interaction();

    let editor = session.editor();
    let entity = entity_of(editor, id)?;
    let value = editor
        .description(entity)
        .and_then(|desc| serde_json::to_value(desc).ok())
        .and_then(|desc| desc.get(&section).cloned())
        .unwrap_or(Value::Null);
    let from_prefab = editor.prefab_template(entity).map(|template| {
        serde_json::to_value(template)
            .ok()
            .and_then(|template| template.get(&section).cloned())
            .is_some_and(|value| !value.is_null())
    });
    Ok(ToolOutput::json(compact([
        ("id", json!(id)),
        ("section", json!(section)),
        ("value", value),
        ("fromPrefab", maybe(from_prefab)),
    ])))
}

/// `current` with one section replaced by `value` (or removed, for `null`), or with `value`
/// merged into it.
///
/// The description goes through JSON whole, so any section serde can write is one this can
/// change without an arm of its own, and a section added to the format needs nothing here.
/// What the round trip must not do is change anything else, and that is checked rather than
/// assumed: a section whose JSON did not come back as it went would otherwise be rewritten
/// by an edit to its neighbour.
fn patch_section(
    current: &EntityDesc,
    section: &str,
    value: Value,
    merge: bool,
) -> Result<EntityDesc, ToolError> {
    let to_json = |desc: &EntityDesc| {
        serde_json::to_value(desc).map_err(|error| ToolError::new(error.to_string()))
    };
    let before = to_json(current)?;
    let mut whole = before.clone();
    let object = whole
        .as_object_mut()
        .ok_or_else(|| ToolError::new("the description is not an object"))?;
    let value = if merge {
        if !value.is_object() {
            return Err(ToolError::new(format!(
                "`merge` needs `value` to be an object of the `{section}` fields to change"
            )));
        }
        let mut merged = match object.get(section) {
            Some(existing) if !existing.is_null() => existing.clone(),
            _ => Value::Object(Map::new()),
        };
        merge_json(&mut merged, value);
        merged
    } else {
        value
    };
    match value {
        Value::Null => object.remove(section),
        value => object.insert(section.to_owned(), value),
    };
    let patched: EntityDesc = serde_json::from_value(whole)
        .map_err(|error| ToolError::new(format!("invalid `{section}`: {error}")))?;

    let after = to_json(&patched)?;
    let others = |value: &Value| {
        let mut object = value.as_object().cloned().unwrap_or_default();
        object.remove(section);
        object
    };
    let (before, after) = (others(&before), others(&after));
    if before != after {
        let changed: Vec<&str> = before
            .keys()
            .chain(after.keys())
            .filter(|key| before.get(*key) != after.get(*key))
            .map(String::as_str)
            .collect();
        return Err(ToolError::new(format!(
            "the entity's description does not survive a trip through JSON (`{}` would \
             change), so `{section}` cannot be set this way; use the editor",
            changed.join("`, `")
        )));
    }
    Ok(patched)
}

/// Merges `patch` into `base` object by object. Anything that is not an object on both sides
/// replaces what was there, and so does an enum variant: serde writes a variant with data as
/// an object of one capitalised key, and merging `{"Capsule": ..}` into `{"Ball": ..}` would
/// make an object that is neither.
fn merge_json(base: &mut Value, patch: Value) {
    fn variant(object: &Map<String, Value>) -> Option<&str> {
        let mut keys = object.keys();
        match (keys.next(), keys.next()) {
            (Some(key), None) if key.starts_with(|c: char| c.is_ascii_uppercase()) => {
                Some(key.as_str())
            }
            _ => None,
        }
    }
    match (base, patch) {
        (Value::Object(base), Value::Object(patch))
            if variant(&patch).is_none() || variant(base) == variant(&patch) =>
        {
            for (key, value) in patch {
                match base.get_mut(&key) {
                    Some(existing) => merge_json(existing, value),
                    None => {
                        base.insert(key, value);
                    }
                }
            }
        }
        (base, patch) => *base = patch,
    }
}

fn make_prefab(session: &mut Session, args: &Args) -> Result<ToolOutput, ToolError> {
    let id = args.int("entity")?;
    let entity = entity_of(session.editor(), id)?;
    let path = session.asset_path(args.text("path")?)?;
    let replace = args.bool("replace", true)?;
    let overwrite = args.bool("overwrite", false)?;
    failed(
        session
            .editor_mut()
            .make_prefab(entity, &path, replace, overwrite),
    )?;
    let mut result = created(session, id as u64);
    result["path"] = json!(session.asset_name(&path));
    result["replaced"] = json!(replace);
    Ok(ToolOutput::json(result))
}

// ----- Components and properties -------------------------------------------------------------------

/// One component of an entity, by the name the client used.
fn component_of(session: &mut Session, entity: Entity, name: &str) -> Result<Value, ToolError> {
    let views = session.editor_mut().components(entity);
    let editor = session.editor();
    views
        .iter()
        .find(|view| view.type_name == name || view.qualified.as_deref() == Some(name))
        .map(|view| component_json(editor, view))
        .ok_or_else(|| ToolError::new(format!("the entity has no `{name}`")))
}

fn add_component(session: &mut Session, args: &Args) -> Result<ToolOutput, ToolError> {
    let id = args.int("entity")?;
    let entity = entity_of(session.editor(), id)?;
    let type_name = args.text("type")?.to_string();
    failed(session.editor_mut().add_component(entity, &type_name))?;
    let entity = entity_of(session.editor(), id)?;
    Ok(ToolOutput::json(component_of(session, entity, &type_name)?))
}

fn remove_component(session: &mut Session, args: &Args) -> Result<ToolOutput, ToolError> {
    let entity = entity_of(session.editor(), args.int("entity")?)?;
    let type_name = args.text("type")?.to_string();
    failed(session.editor_mut().remove_component(entity, &type_name))?;
    Ok(ToolOutput::json(json!({ "removed": type_name })))
}

/// One property of a component, for the answer a set or a reset gives back.
fn property_of(
    session: &mut Session,
    entity: Entity,
    component: &str,
    property: &str,
) -> Result<Value, ToolError> {
    let view = component_of(session, entity, component)?;
    view["properties"]
        .as_array()
        .and_then(|properties| {
            properties
                .iter()
                .find(|row| row["name"] == property)
                .cloned()
        })
        .ok_or_else(|| ToolError::new(format!("`{component}` has no property `{property}`")))
}

fn set_property(session: &mut Session, args: &Args) -> Result<ToolOutput, ToolError> {
    let entity = entity_of(session.editor(), args.int("entity")?)?;
    let component = args.text("component")?.to_string();
    let property = args.text("property")?.to_string();
    let wanted = args
        .value("value")?
        .cloned()
        .ok_or_else(|| ToolError::new("`value` is required"))?;

    // The property's declared type is what the JSON is read as.
    let views = session.editor_mut().components(entity);
    let ty = views
        .iter()
        .find(|view| view.type_name == component || view.qualified.as_deref() == Some(&component))
        .ok_or_else(|| ToolError::new(format!("the entity has no `{component}`")))?
        .properties
        .iter()
        .find(|row| row.name == property)
        .map(|row| row.ty.clone())
        .ok_or_else(|| ToolError::new(format!("`{component}` has no property `{property}`")))?;
    let value = {
        let editor = session.editor();
        value::from_json(&ty, &wanted, &SceneEntities(editor))?
    };
    let id = scene_id(session.editor(), entity)?;
    failed(
        session
            .editor_mut()
            .set_property(entity, &component, &property, value, None),
    )?;
    session.editor_mut().end_interaction();
    let entity = entity_of(session.editor(), id as i64)?;
    Ok(ToolOutput::json(property_of(
        session, entity, &component, &property,
    )?))
}

fn reset_property(session: &mut Session, args: &Args) -> Result<ToolOutput, ToolError> {
    let entity = entity_of(session.editor(), args.int("entity")?)?;
    let component = args.text("component")?.to_string();
    let property = args.text("property")?.to_string();
    let id = scene_id(session.editor(), entity)?;
    failed(
        session
            .editor_mut()
            .reset_property(entity, &component, &property),
    )?;
    let entity = entity_of(session.editor(), id as i64)?;
    Ok(ToolOutput::json(property_of(
        session, entity, &component, &property,
    )?))
}

// ----- Materials and the scene's own settings ---------------------------------------------------------

fn assign(session: &mut Session, args: &Args, material: bool) -> Result<ToolOutput, ToolError> {
    let id = args.int("entity")?;
    let entity = entity_of(session.editor(), id)?;
    let asset = session.asset_path(args.text(if material { "material" } else { "texture" })?)?;
    let editor = session.editor_mut();
    failed(if material {
        editor.assign_material(entity, &asset)
    } else {
        editor.assign_texture(entity, &asset)
    })?;
    let editor = session.editor();
    let entity = entity_of(editor, id)?;
    Ok(ToolOutput::json(compact([
        ("id", json!(id)),
        (
            "material",
            editor
                .description(entity)
                .and_then(|desc| serde_json::to_value(desc.material).ok())
                .unwrap_or(Value::Null),
        ),
    ])))
}

fn set_environment(session: &mut Session, args: &Args) -> Result<ToolOutput, ToolError> {
    let current = session.editor().document().environment.clone();
    if let Some(changes) = args.object("environment")? {
        // The environment is a serde type, so the fields a client sends are merged over the
        // ones it left alone and the whole thing is read back as one value.
        let mut merged =
            serde_json::to_value(&current).map_err(|error| ToolError::new(error.to_string()))?;
        let object = merged
            .as_object_mut()
            .ok_or_else(|| ToolError::new("the environment is not an object"))?;
        let known = environment_fields();
        for (key, value) in changes {
            if !known.iter().any(|name| name == key) {
                return Err(ToolError::new(format!(
                    "the environment has no `{key}`; it has {}",
                    known.join(", ")
                )));
            }
            object.insert(key.clone(), value.clone());
        }
        let environment: EnvironmentDesc = serde_json::from_value(merged)
            .map_err(|error| ToolError::new(format!("invalid environment: {error}")))?;
        // The one number the format does not bound itself. The editor's slider and the
        // setting by name both keep it in range, and a client should not get round them.
        if !(0.0..=1.0).contains(&environment.sharpness) {
            return Err(ToolError::new(format!(
                "invalid environment: sharpness is 0 to 1, not {}",
                environment.sharpness
            )));
        }
        failed(session.editor_mut().set_environment(environment, None))?;
    }
    Ok(ToolOutput::json(
        serde_json::to_value(&session.editor().document().environment)
            .map_err(|error| ToolError::new(error.to_string()))?,
    ))
}

/// Every field name the environment takes.
///
/// A field at its default is left out of the file, so the current settings cannot be asked
/// what they are made of; this builds one where nothing is at its default and reads the names
/// off that. The value is written out field by field on purpose: adding a field to
/// `EnvironmentDesc` then stops this compiling, rather than quietly dropping out of the
/// names a client is told about.
fn environment_fields() -> Vec<String> {
    use ackee_engine::scene::format::{
        AmbientOcclusionDesc, AntiAliasingDesc, DepthOfFieldDesc, ExposureModeDesc, FogDesc,
        GradingDesc, MotionBlurDesc, ReflectionsDesc, ShadowsDesc, TonemapperDesc,
        UpscalerQualityDesc, VirtualGeometryDesc,
    };
    let probe = EnvironmentDesc {
        skybox: Some("probe".into()),
        sky_intensity: 2.0,
        image_sky_weight: 0.5,
        star_catalogue: Some("probe".into()),
        exposure: 2.0,
        exposure_mode: Some(ExposureModeDesc::Physical),
        bloom_threshold: 2.0,
        bloom_intensity: 2.0,
        gravity: [0.0, -1.0, 0.0],
        tonemapping: false,
        ambient_occlusion: Some(AmbientOcclusionDesc::default()),
        anti_aliasing: AntiAliasingDesc::Fxaa,
        upscaler_quality: UpscalerQualityDesc::Performance,
        sharpness: 0.5,
        dynamic_gi: true,
        reflections: Some(ReflectionsDesc::default()),
        virtual_geometry: VirtualGeometryDesc {
            error: 2.0,
            page_budget_mib: 256,
            max_pending_reads: 4,
            software_raster: false,
            raster: ackee_engine::scene::format::VirtualRasterDesc::Vertex,
        },
        grading: GradingDesc {
            tonemapper: TonemapperDesc::AgX,
            ..Default::default()
        },
        depth_of_field: Some(DepthOfFieldDesc::default()),
        motion_blur: Some(MotionBlurDesc::default()),
        shadows: ShadowsDesc {
            soft: true,
            ..Default::default()
        },
        fog: FogDesc {
            density: 0.01,
            ..Default::default()
        },
        toon: Some(ackee_engine::scene::format::ToonDesc::default()),
        outline: Some(ackee_engine::scene::format::OutlineDesc::default()),
        hair: ackee_engine::scene::format::SimulationModeDesc::Cpu,
        cloth: ackee_engine::scene::format::SimulationModeDesc::Cpu,
        wind: Some([1.0, 0.0, 0.0]),
        weather: Some(ackee_engine::scene::format::WeatherDesc::default()),
        volumetric_clouds: Some(ackee_engine::scene::format::VolumetricCloudsDesc::default()),
        parameters: std::collections::BTreeMap::from([("probe".to_owned(), [1.0; 4])]),
        navigation: Some(ackee_engine::scene::navigation::NavigationDesc::default()),
        floating_origin: Some(ackee_engine::scene::format::FloatingOriginDesc::default()),
        physics_2d: Some(Default::default()),
        ambient_2d: Some([0.2; 3]),
        post_effects: vec!["probe.post.ron".into()],
        rules: Some("probe.rules.ron".into()),
        seed: 1,
    };
    serde_json::to_value(&probe)
        .ok()
        .and_then(|value| {
            value
                .as_object()
                .map(|object| object.keys().cloned().collect())
        })
        .unwrap_or_default()
}

// ----- Weather -------------------------------------------------------------------------------

/// Whether the weather a call reads or writes is the running game's rather than the scene's.
///
/// Playing, the simulation owns the state and the scene file is not to be touched; editing,
/// the document owns it. The presence of the resource on its own is not the test: the editor
/// keeps one in edit mode too, rebuilt from the document every time it changes, so that the
/// sun follows the scrubber without anyone pressing Play.
fn weather_is_live(editor: &Editor) -> bool {
    !editor.is_editing() && editor.weather().is_some()
}

/// The weather in force, as both tools report it.
fn weather_json(editor: &Editor) -> Value {
    let live = weather_is_live(editor);
    let state = match live {
        true => editor.live_weather(),
        false => editor.document().environment.weather.clone(),
    };
    let Some(state) = state else {
        return json!({ "weather": false });
    };
    compact([
        ("weather", json!(true)),
        ("live", json!(live)),
        ("preset", maybe(state.preset.clone())),
        ("state", serde_json::to_value(&state).unwrap_or(Value::Null)),
        (
            "fields",
            if live {
                weather_fields_json(editor)
            } else {
                Value::Null
            },
        ),
    ])
}

/// Every transitioned field's value, where it is going and how long it has left.
///
/// Only while a game is playing: a scene file's weather is settled by definition, and a
/// target equal to a value for ten fields is ten rows of nothing.
fn weather_fields_json(editor: &Editor) -> Value {
    let Some(weather) = editor.weather() else {
        return Value::Null;
    };
    let mut fields = Map::new();
    for field in ackee_engine::weather::WEATHER_FIELDS {
        let transition = weather.transition(field);
        fields.insert(
            weather_field_name(field).to_owned(),
            json!({
                "value": transition.current(),
                "target": transition.target(),
                "remaining": transition.remaining(),
            }),
        );
    }
    Value::Object(fields)
}

/// What a field is called in the `weather` object, which is where it lives in the scene
/// format rather than what the enum's variant is spelled: a client that reads `wind.speed`
/// out of a result knows what to send back.
fn weather_field_name(field: ackee_engine::weather::WeatherField) -> &'static str {
    use ackee_engine::weather::WeatherField as F;
    match field {
        F::CloudCover => "cloud_cover",
        F::PrecipitationIntensity => "precipitation.intensity",
        F::Wetness => "wetness",
        F::SnowCover => "snow_cover",
        F::FogDensity => "fog_density",
        F::WindDirection => "wind.direction",
        F::WindSpeed => "wind.speed",
        F::WindGustiness => "wind.gustiness",
        F::LightningRate => "storm.lightning_rate",
        F::Temperature => "temperature",
    }
}

fn weather_set(session: &mut Session, args: &Args) -> Result<ToolOutput, ToolError> {
    let preset = args.opt_text("preset")?.map(str::to_owned);
    let seconds = args.opt_number("transition")?.unwrap_or(0.0) as f32;
    let changes = args.object("weather")?.cloned();
    if preset.is_none() && changes.is_none() {
        return Ok(ToolOutput::json(weather_json(session.editor())));
    }

    let live = weather_is_live(session.editor());
    let editing = session.editor().is_editing();
    let current = match live {
        true => session.editor().live_weather(),
        false => session.editor().document().environment.weather.clone(),
    };
    if !live && !editing {
        return Err(ToolError::new(
            "the game is playing and this scene has no weather to set; stop it first, or \
             give the scene an `environment.weather` section",
        ));
    }
    // A scene with no weather gains it: the section is what turns the system on, so a call
    // that sets the weather of a scene that has none means to add it rather than to fail.
    let mut desc = current.unwrap_or_default();
    if let Some(changes) = &changes {
        let mut merged =
            serde_json::to_value(&desc).map_err(|error| ToolError::new(error.to_string()))?;
        let object = merged
            .as_object_mut()
            .ok_or_else(|| ToolError::new("the weather is not an object"))?;
        let known = weather_fields();
        for (key, value) in changes {
            if !known.iter().any(|name| name == key) {
                return Err(ToolError::new(format!(
                    "the weather has no `{key}`; it has {}",
                    known.join(", ")
                )));
            }
            object.insert(key.clone(), value.clone());
        }
        desc = serde_json::from_value(merged)
            .map_err(|error| ToolError::new(format!("invalid weather: {error}")))?;
    }
    if let Some(preset) = &preset {
        desc.preset = Some(preset.clone());
        // The state is not the preset's: it is about to be walked, or snapped, there.
        desc.preset_applied = false;
    }

    if live {
        failed(session.editor_mut().set_live_weather(&desc, seconds))?;
        if let Some(preset) = &preset {
            failed(session.editor_mut().apply_weather_preset(preset, seconds))?;
        }
    } else {
        let mut environment = session.editor().document().environment.clone();
        environment.weather = Some(desc);
        failed(session.editor_mut().set_environment(environment, None))?;
    }
    Ok(ToolOutput::json(weather_json(session.editor())))
}

/// Every field name the `weather` object takes.
///
/// Read off a probe, as [`environment_fields`] is, and for the same reason: a field at its
/// default is still serialized (the struct's `serde(default)` governs reading, not writing),
/// so the only names missing from a default value are the four that are skipped when unset.
/// Three of those are set on the probe. The fourth, `transitions`, is left out on purpose: it
/// is a save's record of what it caught in flight, not a setting, and a client that wrote one
/// would be telling the engine a lie about a change it never made.
fn weather_fields() -> Vec<String> {
    let probe = ackee_engine::scene::format::WeatherDesc {
        thunder: Some("probe".into()),
        preset: Some("probe".into()),
        preset_applied: true,
        ..Default::default()
    };
    serde_json::to_value(&probe)
        .ok()
        .and_then(|value| {
            value
                .as_object()
                .map(|object| object.keys().cloned().collect::<Vec<String>>())
        })
        .unwrap_or_default()
        .into_iter()
        .filter(|name| name != "transitions")
        .collect()
}

fn resources_json(editor: &Editor) -> Value {
    let world = editor.world();
    let Some(host) = world.resource::<ackee_engine::ScriptHost>() else {
        return serde_json::json!({ "resources": [] });
    };
    let resources: Vec<Value> = host
        .resource_names()
        .into_iter()
        .map(|name| {
            let fields = host.resource_fields(&name);
            let values = host.resource_properties(world, &name);
            let fields: Vec<Value> = fields
                .iter()
                .map(|f| {
                    let value = values
                        .iter()
                        .find(|(n, _)| *n == f.name)
                        .map(|(_, v)| {
                            crate::value::to_json_typed(v, &f.ty, &crate::value::NoEntities)
                        })
                        .unwrap_or(Value::Null);
                    serde_json::json!({ "name": f.name, "type": f.ty.to_string(), "value": value })
                })
                .collect();
            let scene = editor
                .document()
                .resources
                .get(&name)
                .map(|fields| serde_json::to_value(fields).unwrap_or(Value::Null))
                .unwrap_or(Value::Object(Map::new()));
            serde_json::json!({
                "name": name,
                "replicated": host.resource_replicated(&name),
                "fields": fields,
                "scene": scene,
            })
        })
        .collect();
    serde_json::json!({ "resources": resources })
}

fn set_resource(session: &mut Session, args: &Args) -> Result<ToolOutput, ToolError> {
    let resource = args.text("resource")?.to_owned();
    let field = args.text("field")?.to_owned();
    let value = args
        .value("value")?
        .ok_or_else(|| ToolError::new("`value` is required"))?;
    let literal: ackee_engine::scene::format::PropertyLiteral =
        serde_json::from_value(value.clone())
            .map_err(|e| ToolError::new(format!("`value` is not a scene value: {e}")))?;
    failed(
        session
            .editor_mut()
            .set_scene_resource(&resource, &field, literal),
    )?;
    Ok(ToolOutput::json(
        session
            .editor()
            .document()
            .resources
            .get(&resource)
            .map(|fields| serde_json::to_value(fields).unwrap_or(Value::Null))
            .unwrap_or(Value::Null),
    ))
}

fn schedule_json(editor: &mut Editor) -> Value {
    let modules: Vec<Value> = editor
        .module_systems()
        .into_iter()
        .map(|row| {
            let s = row.summary;
            serde_json::json!({
                "label": s.label,
                "stage": s.stage,
                "layer": row.layer.map(|l| l.0),
                "layers": row.layer.map(|l| l.1),
                "parallel": s.parallel,
                "main_thread": s.main_thread,
                "commands": s.commands,
                "predicted": s.predicted,
                "queries": s.queries,
                "resources": s.resources,
                "trigger": s.trigger,
                "after": s.after,
                "before": s.before,
            })
        })
        .collect();
    serde_json::json!({ "text": editor.describe_schedule(), "modules": modules })
}

fn rule_json(rule: &ackee_editor_core::RuleRow) -> Value {
    serde_json::json!({
        "name": rule.name,
        "stage": format!("{:?}", rule.stage),
        "module": rule.module,
        "replaced_by": rule.replaced_by,
        "project_off": rule.project_off,
        "scene": rule.scene,
        "on": rule.on,
    })
}

fn rules_json(editor: &mut Editor) -> Value {
    let rules: Vec<Value> = editor.rules().iter().map(rule_json).collect();
    serde_json::json!({ "rules": rules })
}

fn set_rule(session: &mut Session, args: &Args) -> Result<ToolOutput, ToolError> {
    let name = args.text("name")?.to_owned();
    let on = match args.given("on")? {
        true => Some(args.bool("on", true)?),
        false => None,
    };
    let editor = session.editor_mut();
    if !editor.rules().iter().any(|r| r.name == name) {
        return Err(ToolError::new(format!(
            "no rule is called `{name}`; `scene.rules` lists them"
        )));
    }
    failed(editor.set_rule(&name, on))?;
    let rule = editor
        .rules()
        .into_iter()
        .find(|r| r.name == name)
        .expect("checked above");
    Ok(ToolOutput::json(rule_json(&rule)))
}

fn data_rule_json(row: &ackee_editor_core::DataRuleRow) -> Value {
    use ackee_engine::scene::rules_file::RuleTrigger as On;
    let rule = &row.desc;
    let (trigger, subject) = match &rule.on {
        On::EveryRun => ("every_run", None),
        On::Event(name) => ("event", Some(name)),
        On::Added(name) => ("added", Some(name)),
        On::Changed(name) => ("changed", Some(name)),
        On::Removed(name) => ("removed", Some(name)),
    };
    let params: Map<String, Value> = rule
        .params
        .iter()
        .map(|(name, literal)| (name.clone(), value::literal_json(literal)))
        .collect();
    serde_json::json!({
        "name": rule.name,
        "stage": format!("{:?}", rule.stage),
        "trigger": trigger,
        "subject": subject,
        "with": rule.with,
        "without": rule.without,
        "call": rule.call,
        "params": params,
        "before": rule.before,
        "after": rule.after,
        "problem": row.problem,
        "calls": row.calls,
    })
}

fn data_rules_output(session: &mut Session) -> Result<ToolOutput, ToolError> {
    let editor = session.editor_mut();
    let rules: Vec<Value> = failed(editor.data_rules())?
        .iter()
        .map(data_rule_json)
        .collect();
    let functions: Vec<Value> = editor
        .rule_functions()
        .iter()
        .map(|f| {
            let params: Vec<Value> = f
                .desc
                .params
                .iter()
                .map(|p| serde_json::json!({ "name": p.name, "type": p.ty.to_string() }))
                .collect();
            serde_json::json!({ "name": f.name, "params": params, "component": f.component })
        })
        .collect();
    Ok(ToolOutput::json(serde_json::json!({
        "file": editor.rules_file(),
        "rules": rules,
        "functions": functions,
    })))
}

fn set_data_rule(session: &mut Session, args: &Args) -> Result<ToolOutput, ToolError> {
    use ackee_engine::scene::rules_file::{RuleDesc, RuleStage, RuleTrigger};
    let names = |key: &str| -> Result<Vec<String>, ToolError> {
        Ok(args
            .array(key)?
            .iter()
            .filter_map(|v| v.as_str().map(str::to_owned))
            .collect())
    };
    let subject = args.opt_text("subject")?.map(str::to_owned);
    let trigger = args.opt_text("trigger")?.unwrap_or("every_run");
    let on = match (trigger, subject) {
        ("every_run", None) => RuleTrigger::EveryRun,
        ("every_run", Some(_)) => {
            return Err(ToolError::new(
                "`subject` needs a `trigger` other than `every_run`",
            ));
        }
        (kind, None) => {
            return Err(ToolError::new(format!(
                "the trigger `{kind}` needs a `subject`: the event or component it is about"
            )));
        }
        ("event", Some(name)) => RuleTrigger::Event(name),
        ("added", Some(name)) => RuleTrigger::Added(name),
        ("changed", Some(name)) => RuleTrigger::Changed(name),
        (_, Some(name)) => RuleTrigger::Removed(name),
    };
    let stage = args.opt_text("stage")?.unwrap_or("Update");
    let stage = RuleStage::ALL
        .into_iter()
        .find(|s| format!("{s:?}") == stage)
        .ok_or_else(|| ToolError::new(format!("no stage is called `{stage}`")))?;
    let params = match args.value("params")? {
        None => Default::default(),
        Some(Value::Object(given)) => given
            .iter()
            .map(|(name, v)| Ok((name.clone(), value::literal_from_json(v)?)))
            .collect::<Result<_, ToolError>>()?,
        Some(_) => {
            return Err(ToolError::new(
                "`params` must be an object of name to value",
            ));
        }
    };
    let rule = RuleDesc {
        name: args.text("name")?.to_owned(),
        stage,
        on,
        with: names("with")?,
        without: names("without")?,
        call: args.text("call")?.to_owned(),
        params,
        before: names("before")?,
        after: names("after")?,
    };
    let replaces = args.opt_text("replaces")?.map(str::to_owned);
    let editor = session.editor_mut();
    let problem = failed(editor.set_data_rule(replaces.as_deref(), rule.clone()))?;
    Ok(ToolOutput::json(data_rule_json(
        &ackee_editor_core::DataRuleRow {
            desc: rule,
            problem,
            calls: None,
        },
    )))
}

fn set_globals(session: &mut Session, args: &Args) -> Result<ToolOutput, ToolError> {
    let wanted = args
        .object("globals")?
        .ok_or_else(|| ToolError::new("`globals` must be an object of name to number"))?;
    let mut globals = std::collections::BTreeMap::new();
    for (name, value) in wanted {
        let number = value
            .as_f64()
            .ok_or_else(|| ToolError::new(format!("`{name}` is not a number")))?;
        globals.insert(name.clone(), number);
    }
    failed(session.editor_mut().set_globals(globals))?;
    Ok(ToolOutput::json(
        serde_json::to_value(&session.editor().document().globals)
            .unwrap_or(Value::Object(Map::new())),
    ))
}
