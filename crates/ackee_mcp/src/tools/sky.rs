//! `sky.*` (Phase 50g): sky assets made from an image, changed and previewed, through the
//! editor's undo history like every other change.

use std::path::Path;

use ackee_engine::asset::sky::{
    CookedSky, GroundShape, SkyAsset, SkyExposure, SkyGround, SkySun, SunMode,
};
use serde_json::{Value, json};

use crate::desc::{Args, Param, ParamType, Permission, ToolDesc};
use crate::progress::CallCtx;
use crate::session::{Session, Shared};
use crate::tools::{compact, failed, maybe};
use crate::toolset::{Content, ToolError, ToolOutput, ToolSet};

const TRIPLE: ParamType = ParamType::Array(&ParamType::Number);
const SUN_MODES: [&str; 3] = ["extract", "none", "manual"];
const GROUNDS: [&str; 3] = ["none", "dome", "cylinder"];

/// The settings `sky.create` and `sky.set` share: everything a `*.sky.ron` says but its image.
const SETTINGS: [Param; 13] = [
    Param::optional(
        "rotation",
        ParamType::Number,
        "Degrees around +Y, turning the image towards +X from -Z",
    ),
    Param::optional("tint", TRIPLE, "Multiplies the image, [r, g, b]"),
    Param::optional(
        "saturation",
        ParamType::Number,
        "0 is grey, 1 the image, above 1 more vivid",
    ),
    Param::optional(
        "lux",
        ParamType::Number,
        "Calibrate to this illuminance on an upward surface, sun included",
    ),
    Param::optional(
        "ev",
        ParamType::Number,
        "Or expose in stops over the image's own values",
    ),
    Param::optional(
        "backdrop_size",
        ParamType::Int {
            min: Some(1),
            max: Some(4096),
        },
        "The backdrop's face size in texels, up to 4096",
    ),
    Param::optional(
        "sun",
        ParamType::Enum(&SUN_MODES),
        "Find the sun in the image, have none, or give it",
    ),
    Param::optional(
        "sun_direction",
        TRIPLE,
        "A given sun's direction towards it, [x, y, z]",
    ),
    Param::optional("sun_color", TRIPLE, "A given sun's colour"),
    Param::optional(
        "sun_lux",
        ParamType::Number,
        "A given sun's illuminance, lux",
    ),
    Param::optional(
        "ground",
        ParamType::Enum(&GROUNDS),
        "Project the image's ground under the scene onto a dome or a wall, or not",
    ),
    Param::optional(
        "ground_radius",
        ParamType::Number,
        "How far the projected ground reaches, metres",
    ),
    Param::optional(
        "capture_height",
        ParamType::Number,
        "How high the photograph was taken, metres",
    ),
];

const CREATE_PARAMS: [Param; 15] = {
    let mut params = [Param::required("image", ParamType::Path, ""); 15];
    params[0] = Param::required(
        "image",
        ParamType::Path,
        "The HDRI under the asset directory: an equirectangular .hdr or .exr, or a cube map \
         in a .ktx2 or .dds",
    );
    params[1] = Param::optional(
        "use",
        ParamType::Bool,
        "Make it the scene's sky and match the scene's sun light to it (default true)",
    );
    let mut i = 0;
    while i < SETTINGS.len() {
        params[i + 2] = SETTINGS[i];
        i += 1;
    }
    params
};

const SET_PARAMS: [Param; 14] = {
    let mut params = [Param::required("sky", ParamType::Path, ""); 14];
    params[0] = Param::optional(
        "sky",
        ParamType::Path,
        "The sky asset (or image) to change or make the scene's sky; the scene's own sky \
         when left out",
    );
    let mut i = 0;
    while i < SETTINGS.len() {
        params[i + 1] = SETTINGS[i];
        i += 1;
    }
    params
};

pub const TOOLS: &[ToolDesc] = &[
    ToolDesc {
        name: "sky.create",
        title: "Make a sky from an image",
        summary: "Writes a *.sky.ron beside an HDRI: calibrated, with its sun found, and by \
                  default makes it the scene's sky with the sun light matched.",
        details: "The sky asset is `<image>.sky.ron` beside the image. By default it is \
                  calibrated to 20,000 lux with its sun extracted; give `lux` or `ev`, `sun`, \
                  `rotation`, `tint`, `backdrop_size` or a `ground` to say otherwise. With \
                  `use` (the default) it becomes the scene's sky and the scene's sun light (the \
                  directional light flagged `sun`, made if there is none) is turned and lit to \
                  match its sun. The file, the sky and the light are one undo step.",
        permission: Permission::Edit,
        params: &CREATE_PARAMS,
        result: "the sky asset's path, its settings, and the sun it found or was given.",
        read_only: false,
        long_running: false,
    },
    ToolDesc {
        name: "sky.set",
        title: "Change the sky",
        summary: "Makes a sky asset or image the scene's sky, or changes a sky asset's \
                  rotation, tint, exposure, sun or ground.",
        details: "With only `sky`, it becomes the scene's sky (a sky asset's sun matched by the \
                  scene's sun light). With settings, the sky asset (`sky`, or the scene's own) \
                  is changed and written; when it is the scene's sky its sun light is matched \
                  again in the same step. One undo step.",
        permission: Permission::Edit,
        params: &SET_PARAMS,
        result: "the sky in force, its settings, and its sun.",
        read_only: false,
        long_running: false,
    },
    ToolDesc {
        name: "sky.preview",
        title: "Look at a sky",
        summary: "A 360° picture of a sky, or a view into it: the scene's sky or any sky \
                  asset or image.",
        details: "Cooks the sky as a loose load does and draws it on the CPU: the whole sky as \
                  an equirectangular picture `width` wide, or, with `yaw`, `pitch` and `fov`, \
                  the view a camera at its centre would have. `ev` exposes it. Also reports \
                  the backdrop's size, the exposure scale, the sun and the ground.",
        permission: Permission::Read,
        params: &[
            Param::optional(
                "sky",
                ParamType::Path,
                "The sky asset or image; the scene's sky when left out",
            ),
            Param::optional(
                "width",
                ParamType::Int {
                    min: Some(16),
                    max: Some(2048),
                },
                "The picture's width (default 512)",
            ),
            Param::optional("ev", ParamType::Number, "Stops to expose it by (default 0)"),
            Param::optional(
                "yaw",
                ParamType::Number,
                "Look this many degrees round from -Z towards +X",
            ),
            Param::optional("pitch", ParamType::Number, "And this many degrees up"),
            Param::optional(
                "fov",
                ParamType::Number,
                "Through a lens this many degrees high (default 70)",
            ),
        ],
        result: "the sky's facts, and a PNG of it.",
        read_only: true,
        long_running: false,
    },
];

/// The `sky.*` tools.
#[derive(Debug)]
pub struct SkyTools {
    session: Shared,
}

impl SkyTools {
    pub fn new(session: Shared) -> Self {
        Self { session }
    }
}

impl ToolSet for SkyTools {
    fn area(&self) -> &'static str {
        "sky"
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
        match desc.name {
            "sky.create" => create(&mut session, args),
            "sky.set" => set(&mut session, args),
            "sky.preview" => preview(&session, args),
            other => Err(ToolError::new(format!("`{other}` has no handler"))),
        }
    }
}

fn triple(args: &Args, name: &str) -> Result<Option<[f32; 3]>, ToolError> {
    let Some(list) = args.opt_array(name)? else {
        return Ok(None);
    };
    let numbers: Vec<f32> = list
        .iter()
        .map(|v| v.as_f64().map(|f| f as f32))
        .collect::<Option<_>>()
        .ok_or_else(|| ToolError::new(format!("`{name}` is a list of numbers")))?;
    match numbers.as_slice() {
        [a, b, c] => Ok(Some([*a, *b, *c])),
        _ => Err(ToolError::new(format!("`{name}` has 3 numbers"))),
    }
}

/// Lays the settings the call gives over `asset`; whether it gave any.
fn apply_settings(asset: &mut SkyAsset, args: &Args) -> Result<bool, ToolError> {
    let mut changed = false;
    if let Some(rotation) = args.opt_number("rotation")? {
        asset.rotation = rotation as f32;
        changed = true;
    }
    if let Some(tint) = triple(args, "tint")? {
        asset.tint = tint;
        changed = true;
    }
    if let Some(saturation) = args.opt_number("saturation")? {
        asset.saturation = saturation as f32;
        changed = true;
    }
    match (args.opt_number("lux")?, args.opt_number("ev")?) {
        (Some(_), Some(_)) => return Err(ToolError::new("give `lux` or `ev`, not both")),
        (Some(lux), None) => {
            asset.exposure = SkyExposure::Lux(lux as f32);
            changed = true;
        }
        (None, Some(ev)) => {
            asset.exposure = SkyExposure::Ev(ev as f32);
            changed = true;
        }
        (None, None) => {}
    }
    if let Some(size) = args.opt_int("backdrop_size")? {
        asset.backdrop_size = size as u32;
        changed = true;
    }
    let direction = triple(args, "sun_direction")?;
    let color = triple(args, "sun_color")?;
    let sun_lux = args.opt_number("sun_lux")?;
    match args.opt_text("sun")? {
        Some("extract") => asset.sun = SunMode::Extract,
        Some("none") => asset.sun = SunMode::None,
        Some("manual") => {
            asset.sun = SunMode::Manual {
                direction: direction
                    .ok_or_else(|| ToolError::new("a given sun needs `sun_direction`"))?,
                color: color.unwrap_or([1.0; 3]),
                illuminance: sun_lux.ok_or_else(|| ToolError::new("a given sun needs `sun_lux`"))?
                    as f32,
            };
        }
        Some(other) => return Err(ToolError::new(format!("unknown sun mode `{other}`"))),
        None if direction.is_some() || color.is_some() || sun_lux.is_some() => {
            return Err(ToolError::new(
                "`sun_direction`, `sun_color` and `sun_lux` go with `sun: \"manual\"`",
            ));
        }
        None => {}
    }
    changed |= args.given("sun")?;
    let radius = args.opt_number("ground_radius")?;
    let height = args.opt_number("capture_height")?;
    match args.opt_text("ground")? {
        Some("none") => asset.ground = None,
        Some(shape) => {
            let mut ground = asset.ground.unwrap_or_default();
            ground.shape = match shape {
                "cylinder" => GroundShape::Cylinder,
                _ => GroundShape::Dome,
            };
            asset.ground = Some(ground);
        }
        None => {}
    }
    changed |= args.given("ground")?;
    if radius.is_some() || height.is_some() {
        let ground: &mut SkyGround = asset
            .ground
            .as_mut()
            .ok_or_else(|| ToolError::new("this sky has no ground; give `ground` too"))?;
        if let Some(radius) = radius {
            ground.radius = radius as f32;
        }
        if let Some(height) = height {
            ground.capture_height = height as f32;
        }
        changed = true;
    }
    asset.check().map_err(ToolError::new)?;
    Ok(changed)
}

fn sun_json(sun: Option<SkySun>) -> Value {
    maybe(sun.map(|sun| {
        json!({
            "direction": sun.direction.to_array(),
            "color": sun.color.to_array(),
            "illuminance": sun.illuminance,
        })
    }))
}

fn asset_json(asset: &SkyAsset) -> Value {
    serde_json::to_value(asset).unwrap_or(Value::Null)
}

fn create(session: &mut Session, args: &Args) -> Result<ToolOutput, ToolError> {
    let image = session.asset_path(args.text("image")?)?;
    let use_it = args.bool("use", true)?;
    let mut asset = SkyAsset {
        exposure: SkyExposure::Lux(ackee_editor_core::sky_tools::DEFAULT_SKY_LUX),
        sun: SunMode::Extract,
        ..SkyAsset::image("image")
    };
    apply_settings(&mut asset, args)?;
    let (path, sun) = failed(session.editor_mut().create_sky(
        &image,
        asset.clone(),
        use_it,
        "Make Sky",
    ))?;
    let name = session.asset_name(&path);
    let written = written(&path)?;
    Ok(ToolOutput::json(compact([
        ("path", json!(name)),
        ("sky", json!(use_it)),
        ("settings", asset_json(&written)),
        ("sun", sun_json(sun)),
    ])))
}

/// The asset a sky file holds now.
fn written(path: &Path) -> Result<SkyAsset, ToolError> {
    let text = std::fs::read_to_string(path)
        .map_err(|e| ToolError::new(format!("`{}`: {e}", path.display())))?;
    SkyAsset::parse(&text).map_err(ToolError::new)
}

/// The sky a call names, or the scene's own; relative to the asset directory.
fn named_sky(session: &Session, args: &Args) -> Result<String, ToolError> {
    match args.opt_text("sky")? {
        Some(sky) => {
            let path = session.asset_path(sky)?;
            Ok(session.asset_name(&path))
        }
        None => session
            .editor()
            .environment()
            .skybox
            .ok_or_else(|| ToolError::new("the scene has no sky; name one with `sky`")),
    }
}

fn set(session: &mut Session, args: &Args) -> Result<ToolOutput, ToolError> {
    let target = named_sky(session, args)?;
    // Whether the call changes the asset at all, read once on a copy.
    let mut probe = SkyAsset::image("probe");
    let has_settings = apply_settings(&mut probe, args)?;
    let mut change = |asset: &mut SkyAsset| {
        apply_settings(asset, args)
            .map(|_| ())
            .map_err(|e| e.message)
    };
    let (written, sun) = failed(session.editor_mut().set_sky(
        &target,
        match has_settings {
            true => Some(&mut change),
            false => None,
        },
    ))?;
    Ok(ToolOutput::json(compact([
        ("sky", json!(target)),
        ("settings", maybe(written.as_ref().map(asset_json))),
        ("sun", sun_json(sun)),
    ])))
}

fn preview(session: &Session, args: &Args) -> Result<ToolOutput, ToolError> {
    let target = named_sky(session, args)?;
    let sky: CookedSky = failed(session.editor().cooked_sky(&target))?;
    let width = args.opt_int("width")?.unwrap_or(512).clamp(16, 2048) as u32;
    let ev = args.opt_number("ev")?.unwrap_or(0.0) as f32;
    let yaw = args.opt_number("yaw")?;
    let pitch = args.opt_number("pitch")?;
    let fov = args.opt_number("fov")?;
    let picture = match (yaw, pitch, fov) {
        (None, None, None) => ackee_engine::asset::sky::preview(&sky, width, ev),
        _ => ackee_editor_core::sky_tools::panorama(
            &sky,
            yaw.unwrap_or(0.0) as f32,
            pitch.unwrap_or(0.0) as f32,
            fov.unwrap_or(70.0) as f32,
            (width, (width * 9 / 16).max(9)),
            ev,
        ),
    };
    let mut png = Vec::new();
    image::RgbaImage::from_raw(picture.width, picture.height, picture.rgba8)
        .ok_or_else(|| ToolError::new("the picture has the wrong size"))?
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .map_err(|e| ToolError::new(e.to_string()))?;
    let ground = sky.ground.map(|g| {
        json!({
            "shape": match g.shape {
                GroundShape::Dome => "dome",
                GroundShape::Cylinder => "cylinder",
            },
            "radius": g.radius,
            "capture_height": g.capture_height,
        })
    });
    let facts = compact([
        ("sky", json!(target)),
        ("backdrop_size", json!(sky.backdrop_size())),
        ("scale", json!(sky.scale)),
        ("tint", json!(sky.tint)),
        ("sun", sun_json(sky.sun)),
        ("ground", maybe(ground)),
        ("size", json!([picture.width, picture.height])),
    ]);
    Ok(ToolOutput::json(facts).with(Content::image(&png, "image/png")))
}
