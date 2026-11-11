//! Running the game, testing it, profiling it and reading its logs.
//!
//! Everything here shells out to the `ackee` tool beside the server, the way a person would,
//! and streams what it printed as progress. The long ones honor cancellation.

use std::path::{Path, PathBuf};
use std::process::Command;

use ackee_core::log::LogBuffer;
use ackee_editor_core::build::{BuildEvent, BuildJob, ackee_executable};
use serde_json::{Value, json};

use crate::desc::{Args, Param, ParamType, Permission, ResourceDesc, ToolDesc};
use crate::progress::CallCtx;
use crate::session::{Session, Shared};
use crate::tools::{compact, maybe};
use crate::toolset::{Content, ResourceContents, ToolError, ToolOutput, ToolSet};

/// How long a run may take before the tool gives up on it.
const TIMEOUT: std::time::Duration = std::time::Duration::from_secs(20 * 60);

/// Where the tools put the files a run produces. Inside the project, and git-ignored.
const SCRATCH: &str = ".ackee/mcp";

/// The largest screenshot a client may ask for, so an answer stays readable.
const MAX_SIDE: i64 = 2048;

const KEY_EVENT: &[Param] = &[
    Param::required("frame", ParamType::COUNT, "The frame it happens on"),
    Param::required("key", ParamType::Text, "The key, such as `Space` or `KeyW`"),
    Param::required("down", ParamType::Bool, "Pressed, or released"),
];

pub const TOOLS: &[ToolDesc] = &[
    ToolDesc {
        name: "game.run",
        title: "Run the game",
        summary: "Runs the project headless for a number of frames and returns its report.",
        details: "The run is a simulation: no window, no GPU, no sound. The report is what \
                  the parity tests compare: the frame count, the scene's globals, every \
                  named entity's position, the sounds played and each ragdoll's pose hash. \
                  With a replay it is deterministic, so two runs of the same replay report \
                  the same numbers. A project with no `[game]` scene runs the demo cube and \
                  writes no report; the answer says so. `game.screenshot` is the one that \
                  draws.",
        permission: Permission::Run,
        params: &[
            Param::optional(
                "frames",
                ParamType::COUNT,
                "How many frames to run; 60 by default",
            ),
            Param::optional(
                "replay",
                ParamType::Path,
                "An input recording to play back, under the asset root",
            ),
            Param::optional(
                "record",
                ParamType::Path,
                "Write the run's input to this recording",
            ),
            Param::optional(
                "output",
                ParamType::Bool,
                "Also return what the run printed",
            ),
        ],
        result: "the report, whether the run succeeded, and the output when it was asked for.",
        read_only: false,
        long_running: true,
    },
    ToolDesc {
        name: "game.screenshot",
        title: "Screenshot the game",
        summary: "Runs the game headless and returns a picture of the last frame.",
        details: "The picture comes back as image content, and is also written under the \
                  asset root when `path` says where.",
        permission: Permission::Run,
        params: &[
            Param::optional(
                "frames",
                ParamType::COUNT,
                "How many frames to run first; 60 by default",
            ),
            Param::optional("replay", ParamType::Path, "An input recording to play back"),
            Param::optional(
                "size",
                ParamType::Array(&ParamType::COUNT),
                "The picture's size, as [width, height]",
            ),
            Param::optional(
                "path",
                ParamType::Path,
                "Also keep it here, under the asset root",
            ),
        ],
        result: "the picture as image content, its size, and the report of the run.",
        read_only: false,
        long_running: true,
    },
    ToolDesc {
        name: "input.write_recording",
        title: "Write a replay",
        summary: "Builds an input recording from key presses and releases.",
        details: "A recording makes a run repeatable: `game.run` and `game.screenshot` take \
                  one, and so do the parity tests.",
        permission: Permission::Edit,
        params: &[
            Param::required(
                "path",
                ParamType::Path,
                "Where to write it, under the asset root",
            ),
            Param::required(
                "events",
                ParamType::Array(&ParamType::Object(KEY_EVENT)),
                "The key events, in any order; they are sorted by frame",
            ),
        ],
        result: "the path written and how many events it holds.",
        read_only: false,
        long_running: false,
    },
    ToolDesc {
        name: "profile.capture",
        title: "Profile the game",
        summary: "Runs the game with the profiler on and summarizes where the time went.",
        details: "The whole Chrome trace is written beside the project (`.ackee/mcp`) and \
                  can be opened in a browser's trace viewer; what comes back is the total \
                  and the average per frame for each scope, the heaviest first.",
        permission: Permission::Run,
        params: &[
            Param::optional(
                "frames",
                ParamType::COUNT,
                "How many frames to run; 120 by default",
            ),
            Param::optional("replay", ParamType::Path, "An input recording to play back"),
            Param::optional(
                "top",
                ParamType::COUNT,
                "How many scopes to return; 20 by default",
            ),
        ],
        result: "the frames captured, each scope's total, average and share of the time, and \
                 where the trace was written.",
        read_only: false,
        long_running: true,
    },
    ToolDesc {
        name: "render.stats",
        title: "Render statistics",
        summary: "What the renderer drew in the last frame.",
        details: "Only a session with a renderer has these — `ackee edit --mcp` does. A \
                  headless `ackee mcp` says so instead.",
        permission: Permission::Read,
        params: &[],
        result: "the adapter, backend and tier; under `native`, the hardware's own tiers \
                 (D3D12's feature level, shader model, raytracing, variable-rate shading, mesh \
                 shader and sampler feedback tiers, or Vulkan's equivalents; descriptive only); \
                 the meshes drawn and culled, the draw calls, the shadow and light counts, the \
                 particles, and the terrain and foliage counts; what every texture takes on \
                 the GPU (`textureBytes`), and under `textureStreaming` what texture streaming \
                 is doing: its budget, what is resident, the reads, swaps and evictions so far, \
                 and whether it has settled.",
        read_only: true,
        long_running: false,
    },
    ToolDesc {
        name: "test.parity",
        title: "Run the parity tests",
        summary: "Runs the samples in C++ and Rust with the same input and compares them.",
        details: "This is `ackee parity`: every sample in the samples directory's \
                  `parity.toml`, or the ones named, run in both languages and checked for \
                  identical reports and screenshots.",
        permission: Permission::Run,
        params: &[
            Param::optional(
                "samples",
                ParamType::Path,
                "The samples directory; the engine's own by default",
            ),
            Param::optional(
                "names",
                ParamType::Array(&ParamType::Text),
                "Only these samples",
            ),
        ],
        result: "whether every sample matched, and what the run printed.",
        read_only: false,
        long_running: true,
    },
    ToolDesc {
        name: "test.cargo",
        title: "Run the project's tests",
        summary: "Runs `cargo test` in the project and summarizes what passed.",
        details: "For a Rust project. The summary is the counts; `output` returns the lines \
                  behind them.",
        permission: Permission::Build,
        params: &[
            Param::optional("package", ParamType::Text, "Only this package"),
            Param::optional(
                "filter",
                ParamType::Text,
                "Only tests whose name contains this",
            ),
            Param::optional("output", ParamType::Bool, "Also return every line"),
        ],
        result: "how many tests passed and failed, the names that failed, and the output \
                 when it was asked for.",
        read_only: false,
        long_running: true,
    },
    ToolDesc {
        name: "test.game",
        title: "Run the game's own tests",
        summary: "Runs the tests the project's modules contain (`ackee test`) and summarizes them.",
        details: "A test is a component (`#[ackee::test]` in Rust, `ACKEE_TEST` in C++) that \
                  loads a scene headless, plays it for a number of frames (replaying an input \
                  recording if it names one) and checks the world. Each runs in a process of \
                  its own, with save slots of its own. A failure names its frame and message.",
        permission: Permission::Build,
        params: &[
            Param::optional(
                "filter",
                ParamType::Text,
                "Only tests whose name contains this",
            ),
            Param::optional("output", ParamType::Bool, "Also return every line"),
        ],
        result: "how many tests passed and failed, and each failure's test, frame and message.",
        read_only: false,
        long_running: true,
    },
    ToolDesc {
        name: "build.cook",
        title: "Cook the assets",
        summary: "Cooks the game's assets into a content pack.",
        details: "This is `ackee cook`.",
        permission: Permission::Build,
        params: &[Param::optional(
            "out",
            ParamType::Path,
            "Where to write the pack; `dist/<name>.ackpak` by default",
        )],
        result: "whether it succeeded and what it printed.",
        read_only: false,
        long_running: true,
    },
    ToolDesc {
        name: "build.package",
        title: "Package the game",
        summary: "Builds the module in release, cooks the assets and assembles a runnable game.",
        details: "This is `ackee package`.",
        permission: Permission::Build,
        params: &[
            Param::optional("out", ParamType::Path, "Where to assemble it"),
            Param::optional(
                "mode",
                ParamType::Enum(&["dynamic", "static", "server"]),
                "`static` links the module into a player, `server` adds the dedicated server",
            ),
        ],
        result: "whether it succeeded and what it printed.",
        read_only: false,
        long_running: true,
    },
    ToolDesc {
        name: "build.bake",
        title: "Bake the lighting",
        summary: "Traces the scene's light at every probe and writes each volume's file.",
        details: "This is `ackee bake`. The open scene is reloaded afterwards, so what the \
                  session sees is what was baked.",
        permission: Permission::Build,
        params: &[Param::optional(
            "scene",
            ParamType::Path,
            "The scene to bake; the open one by default",
        )],
        result: "whether it succeeded and what it printed.",
        read_only: false,
        long_running: true,
    },
    ToolDesc {
        name: "render.pipeline",
        title: "Render pipeline",
        summary: "Reads, or sets, the pipeline that draws the opaque scene: forward or deferred.",
        details: "ADR 0069. `pipeline` sets the `render_pipeline` graphics setting, which goes over \
                  the active camera's and the project's choice; `default` hands it back. Deferred \
                  draws on the Full tier only, and a frame that cannot take it draws forward and \
                  says why. Only a session with a renderer has one.",
        permission: Permission::Live,
        params: &[Param::optional(
            "pipeline",
            ParamType::Enum(&["forward", "deferred", "default"]),
            "The pipeline to ask for, or `default` for the camera's and the project's",
        )],
        result: "the setting, the project's choice, what the last frame drew and why a deferred \
                 frame fell back, whether deferred is available, and the materials a deferred \
                 frame draws forward with the reason for each.",
        read_only: false,
        long_running: false,
    },
    ToolDesc {
        name: "render.debug_view",
        title: "Render debug view",
        summary: "Reads, or sets, what the viewport shows in place of the lit frame.",
        details: "The renderer's debug views by name (`Normals`, `Overdraw`, `Light clusters`, ...) \
                  in either pipeline, and the deferred pipeline's G-buffer views \
                  (`gbuffer_base_color`, `gbuffer_shading_normal`, ...; ADR 0069), which show in a \
                  frame drawn deferred. `none` shows the lit frame.",
        permission: Permission::Live,
        params: &[Param::optional(
            "view",
            ParamType::Text,
            "A debug view's label, a G-buffer view's name, or `none`",
        )],
        result: "the debug view and the G-buffer view in force, and every name either takes.",
        read_only: false,
        long_running: false,
    },
    ToolDesc {
        name: "logs.read",
        title: "Read the log",
        summary: "The engine's most recent log lines, as the editor's console shows them.",
        details: "",
        permission: Permission::Read,
        params: &[
            Param::optional("limit", ParamType::COUNT, "Return at most this many lines"),
            Param::optional("contains", ParamType::Text, "Only lines holding this text"),
        ],
        result: "the lines, oldest first, and how many the buffer holds.",
        read_only: true,
        long_running: false,
    },
    ToolDesc {
        name: "logs.clear",
        title: "Clear the log",
        summary: "Empties the log buffer, so what follows stands on its own.",
        details: "",
        permission: Permission::Read,
        params: &[],
        result: "how many lines were dropped.",
        read_only: false,
        long_running: false,
    },
];

const RESOURCES: &[ResourceDesc] = &[ResourceDesc {
    uri: "ackee://logs",
    name: "logs",
    title: "Engine log",
    summary: "The engine's most recent log lines.",
    mime_type: "text/plain",
}];

/// The `game.*`, `test.*`, `profile.*`, `build.*` and `logs.*` tools.
#[derive(Debug)]
pub struct RunTools {
    session: Shared,
    logs: Option<LogBuffer>,
}

impl RunTools {
    pub fn new(session: Shared) -> Self {
        Self {
            session,
            logs: None,
        }
    }

    /// The buffer `logs.read` reads, which is the one the server's logger fills.
    pub fn with_logs(mut self, logs: Option<LogBuffer>) -> Self {
        self.logs = logs;
        self
    }

    fn lines(&self) -> Vec<String> {
        self.logs.as_ref().map(LogBuffer::lines).unwrap_or_default()
    }
}

impl ToolSet for RunTools {
    fn area(&self) -> &'static str {
        "run"
    }

    fn tools(&self) -> &'static [ToolDesc] {
        TOOLS
    }

    fn call(
        &mut self,
        desc: &'static ToolDesc,
        args: &Args,
        ctx: &CallCtx<'_>,
    ) -> Result<ToolOutput, ToolError> {
        match desc.name {
            "logs.read" => return self.read_logs(args),
            "logs.clear" => {
                let dropped = self.lines().len();
                if let Some(logs) = &self.logs {
                    logs.clear();
                }
                return Ok(ToolOutput::json(json!({ "dropped": dropped })));
            }
            "render.stats" => return render_stats(&self.session.borrow()),
            "render.pipeline" => return render_pipeline(&mut self.session.borrow_mut(), args),
            "render.debug_view" => {
                return render_debug_view(&mut self.session.borrow_mut(), args);
            }
            "input.write_recording" => return write_recording(&self.session.borrow(), args),
            _ => {}
        }
        // Everything else runs a child process, so nothing is held while it does.
        let (dir, asset_root) = {
            let session = self.session.borrow();
            (
                session.root().to_path_buf(),
                session.asset_root().to_path_buf(),
            )
        };
        let plan = Plan {
            dir: &dir,
            asset_root: &asset_root,
            session: &self.session,
        };
        match desc.name {
            "game.run" => plan.game_run(args, ctx),
            "game.screenshot" => plan.screenshot(args, ctx),
            "profile.capture" => plan.profile(args, ctx),
            "test.parity" => plan.parity(args, ctx),
            "test.cargo" => plan.cargo_test(args, ctx),
            "test.game" => plan.game_test(args, ctx),
            "build.cook" => plan.cook(args, ctx),
            "build.package" => plan.package(args, ctx),
            "build.bake" => plan.bake(args, ctx),
            other => Err(ToolError::new(format!("`{other}` has no handler"))),
        }
    }

    fn resource_descs(&self) -> &'static [ResourceDesc] {
        RESOURCES
    }

    fn read_resource(&mut self, uri: &str) -> Option<Result<Vec<ResourceContents>, ToolError>> {
        if uri != "ackee://logs" {
            return None;
        }
        Some(Ok(vec![ResourceContents::text(
            uri,
            "text/plain",
            self.lines().join("\n"),
        )]))
    }
}

impl RunTools {
    fn read_logs(&self, args: &Args) -> Result<ToolOutput, ToolError> {
        let lines = self.lines();
        let wanted = args.opt_text("contains")?.map(str::to_ascii_lowercase);
        let matching: Vec<&String> = lines
            .iter()
            .filter(|line| {
                wanted
                    .as_ref()
                    .is_none_or(|wanted| line.to_ascii_lowercase().contains(wanted))
            })
            .collect();
        let limit = args.opt_int("limit")?.unwrap_or(200).clamp(1, 5000) as usize;
        let start = matching.len().saturating_sub(limit);
        Ok(ToolOutput::json(json!({
            "lines": matching[start..],
            "returned": matching.len() - start,
            "buffered": lines.len(),
        })))
    }
}

/// What a run needs to know about the project.
struct Plan<'a> {
    dir: &'a Path,
    asset_root: &'a Path,
    session: &'a Shared,
}

impl Plan<'_> {
    /// A scratch directory inside the project for the files a run produces.
    fn scratch(&self) -> Result<PathBuf, ToolError> {
        let dir = self.dir.join(SCRATCH);
        std::fs::create_dir_all(&dir)
            .map_err(|error| ToolError::new(format!("cannot create `{SCRATCH}`: {error}")))?;
        Ok(dir)
    }

    /// An asset path a client gave, checked against the asset root.
    fn asset(&self, relative: &str) -> Result<PathBuf, ToolError> {
        crate::paths::resolve(self.asset_root, relative)
    }

    fn game_run(&self, args: &Args, ctx: &CallCtx<'_>) -> Result<ToolOutput, ToolError> {
        let frames = args.opt_int("frames")?.unwrap_or(60).clamp(1, 100_000);
        let scratch = self.scratch()?;
        let report_path = scratch.join("report.json");
        let mut command = ackee_command()?;
        command
            .arg("run")
            .arg(self.dir)
            .arg("--frames")
            .arg(frames.to_string())
            .arg("--report")
            .arg(&report_path);
        if let Some(replay) = args.opt_text("replay")? {
            command.arg("--replay").arg(self.asset(replay)?);
        }
        if let Some(record) = args.opt_text("record")? {
            command.arg("--record").arg(self.asset(record)?);
        }
        let (ok, lines) = stream(command, ctx)?;
        let report = read_report(&report_path);
        Ok(ToolOutput::json(compact([
            ("ok", json!(ok)),
            ("frames", json!(frames)),
            ("report", report.clone()),
            (
                // A missing report is normal for a demo-cube project, and saying nothing
                // would leave a client wondering which of the two happened.
                "note",
                if report.is_null() {
                    json!(
                        "no report was written: the player writes one for a scene-based game \
                         (`[game] scene` in ackee.toml), not for the demo cube"
                    )
                } else {
                    Value::Null
                },
            ),
            (
                "output",
                if args.bool("output", false)? {
                    json!(lines)
                } else {
                    Value::Null
                },
            ),
        ])))
    }

    fn screenshot(&self, args: &Args, ctx: &CallCtx<'_>) -> Result<ToolOutput, ToolError> {
        let frames = args.opt_int("frames")?.unwrap_or(60).clamp(1, 100_000);
        // Read before the run, so a run that fails still counts as having read it.
        let keep = args.opt_text("path")?.map(str::to_string);
        let scratch = self.scratch()?;
        let shot = scratch.join("screenshot.png");
        let report_path = scratch.join("report.json");
        let mut command = ackee_command()?;
        command
            .arg("run")
            .arg(self.dir)
            .arg("--frames")
            .arg(frames.to_string())
            .arg("--screenshot")
            .arg(&shot)
            .arg("--report")
            .arg(&report_path);
        if let Some(size) = args.opt_array("size")? {
            if size.len() != 2 {
                return Err(ToolError::new("`size` is [width, height], two numbers"));
            }
            let side = |index: usize| {
                size[index]
                    .as_i64()
                    .map(|value| value.clamp(1, MAX_SIDE))
                    .ok_or_else(|| ToolError::new(format!("`size[{index}]` is not a number")))
            };
            command
                .arg("--headless-size")
                .arg(format!("{}x{}", side(0)?, side(1)?));
        }
        if let Some(replay) = args.opt_text("replay")? {
            command.arg("--replay").arg(self.asset(replay)?);
        }
        let (ok, lines) = stream(command, ctx)?;
        let bytes = std::fs::read(&shot).map_err(|error| {
            ToolError::new(format!(
                "the run produced no picture ({error}); it printed:\n{}",
                tail(&lines)
            ))
        })?;
        // Also keep it where the client asked, so a scene can use it.
        let kept = match keep {
            Some(relative) => {
                let path = self.asset(&relative)?;
                if let Some(parent) = path.parent() {
                    let _ = std::fs::create_dir_all(parent);
                }
                std::fs::write(&path, &bytes).map_err(|error| {
                    ToolError::new(format!("cannot write `{relative}`: {error}"))
                })?;
                Some(crate::paths::relative(self.asset_root, &path))
            }
            None => None,
        };
        Ok(ToolOutput::json(compact([
            ("ok", json!(ok)),
            ("frames", json!(frames)),
            ("bytes", json!(bytes.len())),
            ("path", maybe(kept)),
            ("report", read_report(&report_path)),
        ]))
        .with(Content::image(&bytes, "image/png")))
    }

    fn profile(&self, args: &Args, ctx: &CallCtx<'_>) -> Result<ToolOutput, ToolError> {
        let frames = args.opt_int("frames")?.unwrap_or(120).clamp(1, 100_000);
        let top = args.opt_int("top")?.unwrap_or(20).clamp(1, 200) as usize;
        let scratch = self.scratch()?;
        let trace = scratch.join("trace.json");
        let mut command = ackee_command()?;
        command
            .arg("run")
            .arg(self.dir)
            .arg("--frames")
            .arg(frames.to_string())
            .arg("--profile")
            .arg(&trace);
        if let Some(replay) = args.opt_text("replay")? {
            command.arg("--replay").arg(self.asset(replay)?);
        }
        let (ok, lines) = stream(command, ctx)?;
        let text = std::fs::read_to_string(&trace).map_err(|error| {
            ToolError::new(format!(
                "the run produced no trace ({error}); it printed:\n{}",
                tail(&lines)
            ))
        })?;
        let summary = summarize_trace(&text, top)?;
        Ok(ToolOutput::json(compact([
            ("ok", json!(ok)),
            ("trace", json!(crate::paths::relative(self.dir, &trace))),
            ("frames", summary["frames"].clone()),
            ("frameMs", summary["frameMs"].clone()),
            ("scopes", summary["scopes"].clone()),
        ])))
    }

    fn parity(&self, args: &Args, ctx: &CallCtx<'_>) -> Result<ToolOutput, ToolError> {
        let mut command = ackee_command()?;
        command.arg("parity");
        for name in args.array("names")?.iter().filter_map(Value::as_str) {
            command.arg(name);
        }
        if let Some(samples) = args.opt_text("samples")? {
            command.arg("--samples").arg(self.asset(samples)?);
        }
        let (ok, lines) = stream(command, ctx)?;
        Ok(ToolOutput::json(json!({ "ok": ok, "output": lines })))
    }

    fn cargo_test(&self, args: &Args, ctx: &CallCtx<'_>) -> Result<ToolOutput, ToolError> {
        let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
        let mut command = Command::new(cargo);
        command.arg("test").current_dir(self.dir);
        if let Some(package) = args.opt_text("package")? {
            command.arg("-p").arg(package);
        }
        if let Some(filter) = args.opt_text("filter")? {
            command.arg(filter);
        }
        let (ok, lines) = stream(command, ctx)?;
        let (passed, failed) = test_counts(&lines);
        let names: Vec<&str> = lines
            .iter()
            .filter_map(|line| line.trim().strip_prefix("test "))
            .filter(|line| line.ends_with("FAILED"))
            .filter_map(|line| line.split(" ... ").next())
            .collect();
        Ok(ToolOutput::json(compact([
            ("ok", json!(ok)),
            ("passed", json!(passed)),
            ("failed", json!(failed)),
            ("failures", json!(names)),
            (
                "output",
                if args.bool("output", false)? {
                    json!(lines)
                } else {
                    Value::Null
                },
            ),
        ])))
    }

    fn game_test(&self, args: &Args, ctx: &CallCtx<'_>) -> Result<ToolOutput, ToolError> {
        let mut command = ackee_command()?;
        command.arg("test").arg(self.dir);
        if let Some(filter) = args.opt_text("filter")? {
            command.arg("--filter").arg(filter);
        }
        let (ok, lines) = stream(command, ctx)?;
        let passed = lines.iter().filter(|l| l.starts_with("ok ")).count();
        let failures: Vec<Value> = lines
            .iter()
            .filter_map(|line| line.strip_prefix("FAILED "))
            .map(|failure| {
                // `name at frame N: message`
                let (name, rest) = failure.split_once(" at frame ").unwrap_or((failure, ""));
                let (frame, message) = rest.split_once(": ").unwrap_or(("", rest));
                json!({ "test": name, "frame": frame.parse::<u64>().ok(), "message": message })
            })
            .collect();
        Ok(ToolOutput::json(compact([
            ("ok", json!(ok)),
            ("passed", json!(passed)),
            ("failed", json!(failures.len())),
            ("failures", json!(failures)),
            (
                "output",
                if args.bool("output", false)? {
                    json!(lines)
                } else {
                    Value::Null
                },
            ),
        ])))
    }

    fn cook(&self, args: &Args, ctx: &CallCtx<'_>) -> Result<ToolOutput, ToolError> {
        let mut command = ackee_command()?;
        command.arg("cook").arg(self.dir);
        if let Some(out) = args.opt_text("out")? {
            command
                .arg("--out")
                .arg(crate::paths::resolve(self.dir, out)?);
        }
        let (ok, lines) = stream(command, ctx)?;
        Ok(ToolOutput::json(json!({ "ok": ok, "output": lines })))
    }

    fn package(&self, args: &Args, ctx: &CallCtx<'_>) -> Result<ToolOutput, ToolError> {
        let mut command = ackee_command()?;
        command.arg("package").arg(self.dir);
        if let Some(out) = args.opt_text("out")? {
            command
                .arg("--out")
                .arg(crate::paths::resolve(self.dir, out)?);
        }
        match args.opt_text("mode")? {
            Some("static") => {
                command.arg("--static");
            }
            Some("server") => {
                command.arg("--server");
            }
            _ => {}
        }
        let (ok, lines) = stream(command, ctx)?;
        Ok(ToolOutput::json(json!({ "ok": ok, "output": lines })))
    }

    fn bake(&self, args: &Args, ctx: &CallCtx<'_>) -> Result<ToolOutput, ToolError> {
        let mut command = ackee_command()?;
        command.arg("bake").arg(self.dir);
        if let Some(scene) = args.opt_text("scene")? {
            command.arg("--scene").arg(self.asset(scene)?);
        }
        let (ok, lines) = stream(command, ctx)?;
        // The session's renderer picks up the volumes that were just written.
        self.session.borrow_mut().editor_mut().reload_light_probes();
        Ok(ToolOutput::json(json!({ "ok": ok, "output": lines })))
    }
}

// ----- Running a child -------------------------------------------------------------------------

pub(crate) fn ackee_command() -> Result<Command, ToolError> {
    let ackee = ackee_executable().ok_or_else(|| {
        ToolError::new("the `ackee` tool is not beside this server, so nothing can be run")
    })?;
    Ok(Command::new(ackee))
}

/// Runs a command to the end, streaming its output as progress.
pub(crate) fn stream(
    command: Command,
    ctx: &CallCtx<'_>,
) -> Result<(bool, Vec<String>), ToolError> {
    let mut job = BuildJob::spawn(command)
        .map_err(|error| ToolError::new(format!("cannot start it: {error}")))?;
    let mut lines = Vec::new();
    let started = std::time::Instant::now();
    let ok = loop {
        for event in job.poll() {
            if let BuildEvent::Line(line) = event {
                ctx.step(&line);
                lines.push(line);
            }
        }
        if let Some(ok) = job.result() {
            break ok;
        }
        ctx.check_cancelled()?;
        if started.elapsed() > TIMEOUT {
            return Err(ToolError::new(format!(
                "it was still running after {} minutes",
                TIMEOUT.as_secs() / 60
            )));
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    };
    for event in job.poll() {
        if let BuildEvent::Line(line) = event {
            lines.push(line);
        }
    }
    Ok((ok, lines))
}

/// The last few lines, for an error message.
fn tail(lines: &[String]) -> String {
    let start = lines.len().saturating_sub(10);
    lines[start..].join("\n")
}

fn read_report(path: &Path) -> Value {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or(Value::Null)
}

/// `test result: ok. 12 passed; 0 failed; ...`, summed over the test binaries.
fn test_counts(lines: &[String]) -> (u64, u64) {
    let mut passed = 0;
    let mut failed = 0;
    for line in lines {
        let Some(rest) = line.trim().strip_prefix("test result: ") else {
            continue;
        };
        // The first part carries the status too (`ok. 12 passed`), so every `<number>
        // <word>` pair is looked at rather than just the first two words.
        for part in rest.split(';') {
            let words: Vec<&str> = part.split_whitespace().collect();
            for pair in words.windows(2) {
                let Ok(count) = pair[0].parse::<u64>() else {
                    continue;
                };
                match pair[1] {
                    "passed" => passed += count,
                    "failed" => failed += count,
                    _ => {}
                }
            }
        }
    }
    (passed, failed)
}

/// A Chrome trace into per-scope totals, the heaviest first.
fn summarize_trace(text: &str, top: usize) -> Result<Value, ToolError> {
    #[derive(Default)]
    struct Total {
        micros: u64,
        calls: u64,
    }
    let trace: Value = serde_json::from_str(text)
        .map_err(|error| ToolError::new(format!("the trace is not JSON: {error}")))?;
    let events = trace["traceEvents"]
        .as_array()
        .ok_or_else(|| ToolError::new("the trace has no events"))?;
    let mut scopes: std::collections::BTreeMap<&str, Total> = std::collections::BTreeMap::new();
    let mut frames = 0u64;
    let mut frame_micros = 0u64;
    for event in events {
        let (Some(name), Some(duration)) = (event["name"].as_str(), event["dur"].as_u64()) else {
            continue;
        };
        if name.starts_with("Frame ") {
            frames += 1;
            frame_micros += duration;
            continue;
        }
        let total = scopes.entry(name).or_default();
        total.micros += duration;
        total.calls += 1;
    }
    let mut ranked: Vec<(&str, &Total)> =
        scopes.iter().map(|(name, total)| (*name, total)).collect();
    ranked.sort_by(|a, b| b.1.micros.cmp(&a.1.micros).then(a.0.cmp(b.0)));
    let ms = |micros: u64| micros as f64 / 1000.0;
    let listed: Vec<Value> = ranked
        .iter()
        .take(top)
        .map(|(name, total)| {
            json!({
                "scope": name,
                "totalMs": ms(total.micros),
                "calls": total.calls,
                "perFrameMs": if frames > 0 { ms(total.micros) / frames as f64 } else { 0.0 },
                "share": if frame_micros > 0 {
                    total.micros as f64 / frame_micros as f64
                } else {
                    0.0
                },
            })
        })
        .collect();
    Ok(json!({
        "frames": frames,
        "frameMs": if frames > 0 { ms(frame_micros) / frames as f64 } else { 0.0 },
        "scopes": listed,
    }))
}

// ----- The session's own answers ----------------------------------------------------------------

fn render_stats(session: &Session) -> Result<ToolOutput, ToolError> {
    let Some(renderer) = session
        .editor()
        .world()
        .resource::<ackee_engine::render::Renderer>()
    else {
        return Err(ToolError::new(
            "this session has no renderer, so nothing has been drawn; `ackee edit --mcp` has \
             one, and `game.screenshot` runs the game instead",
        ));
    };
    let stats = renderer.stats();
    // What the textures take on the GPU, and what streaming is doing with them (Phase 28i).
    let streaming = renderer.texture_streaming_stats();
    // What the driver says underneath wgpu (Phase 28d): descriptive, and the same for the life
    // of the device.
    let backend = renderer.adapter().get_info().backend;
    let native = &renderer.caps().native;
    let version = |v: Option<ackee_engine::render::native_caps::Version>| v.map(|v| v.to_string());
    Ok(ToolOutput::json(json!({
        "adapter": renderer.info().adapter_name,
        "backend": renderer.info().backend,
        "tier": renderer.caps().tier.name(),
        "native": {
            "queried": native.queried,
            "summary": native.summary(backend),
            "featureLevel": version(native.feature_level),
            "shaderModel": version(native.shader_model),
            "raytracingTier": version(native.raytracing_tier),
            "rayQuery": native.ray_query,
            "rayTracingPipelines": native.ray_tracing_pipelines,
            "opacityMicromaps": native.opacity_micromaps,
            "invocationReorder": native.invocation_reorder,
            "vrsTier": native.vrs_tier,
            "vrsTileSize": native.vrs_tile_size,
            "vrsPerPrimitive": native.vrs_per_primitive,
            "meshShaderTier": native.mesh_shader_tier,
            "samplerFeedbackTier": version(native.sampler_feedback_tier),
            "enhancedBarriers": native.enhanced_barriers,
            "dx12Ultimate": native.dx12_ultimate,
        },
        "visible": stats.visible,
        "culled": stats.culled,
        "forwardDraws": stats.forward_draws,
        "shadowCasters": stats.shadow_casters,
        "shadowDraws": stats.shadow_draws,
        "shadowCascades": stats.shadow_cascades,
        "localShadows": stats.local_shadows,
        "localLights": stats.local_lights,
        "indirect": stats.indirect,
        "particles": stats.particles,
        "gpuParticles": stats.gpu_particles,
        "debugLines": stats.debug_lines,
        "terrainNodes": stats.terrain_nodes,
        "terrainShadowNodes": stats.terrain_shadow_nodes,
        "foliageCandidates": stats.foliage_candidates,
        "foliageInstances": stats.foliage_instances,
        "foliageShadowInstances": stats.foliage_shadow_instances,
        // What the characters cost: the skinned draws that survived culling, the compute
        // dispatches that posed them, and the bytes of posed vertices those wrote.
        "skinnedDraws": stats.skinned_draws,
        "skinnedCulled": stats.skinned_culled,
        "skinningDispatches": stats.skinning_dispatches,
        "skinnedInstances": stats.skinned_instances,
        "morphRecords": stats.morph_records,
        "posedBytes": stats.posed_bytes,
        "textureBytes": renderer.texture_bytes(),
        // Which pipeline drew the opaque scene (ADR 0069), and what the deferred one drew.
        "pipeline": stats.deferred.pipeline().name(),
        "deferred": {
            "asked": stats.deferred.asked,
            "drawn": stats.deferred.drawn,
            "fallback": stats.deferred.fallback.map(|why| why.reason()),
            "gbufferDraws": stats.deferred.gbuffer_draws,
            "forwardLitDraws": stats.deferred.forward_lit_draws,
            "forwardLitMaterials": stats.deferred.forward_lit_materials,
            "gbufferBytes": match stats.deferred.drawn {
                true => {
                    let (width, height) = renderer.render_size();
                    ackee_engine::render::deferred::gbuffer_bytes(width, height)
                }
                false => 0,
            },
        },
        "textureStreaming": {
            "active": streaming.active,
            "budgetBytes": streaming.budget_bytes,
            "residentBytes": streaming.resident_bytes,
            "streamedTextures": streaming.streamed_textures,
            "pendingReads": streaming.pending_reads,
            "bytesRead": streaming.bytes_read,
            "swaps": streaming.swaps,
            "evictions": streaming.evictions,
            "settled": streaming.settled,
        },
    })))
}

const NO_RENDERER: &str = "this session has no renderer, so nothing has been drawn; `ackee edit \
                           --mcp` has one, and `game.screenshot` runs the game instead";

/// `render.pipeline`: the deferred pipeline's choice and what came of it (ADR 0069).
fn render_pipeline(session: &mut Session, args: &Args) -> Result<ToolOutput, ToolError> {
    use ackee_engine::render::{RenderPipeline, Renderer};
    let asked = args.opt_text("pipeline").map_err(ToolError::from)?;
    let Some(renderer) = session.editor_mut().world_mut().resource_mut::<Renderer>() else {
        return Err(ToolError::new(NO_RENDERER));
    };
    match asked {
        Some("default") => renderer.set_render_pipeline(None),
        Some(name) => renderer.set_render_pipeline(RenderPipeline::named(name)),
        None => {}
    }
    let stats = renderer.stats().deferred;
    let materials: Vec<_> = renderer
        .non_deferrable_materials()
        .into_iter()
        .map(|(handle, why)| json!({ "slot": handle.index(), "reason": why }))
        .collect();
    Ok(ToolOutput::json(json!({
        "setting": renderer.render_pipeline_setting().map(RenderPipeline::name),
        "project": renderer.project_pipeline().map(RenderPipeline::name),
        "active": renderer.render_pipeline_active().name(),
        "fallback": stats.fallback.map(|why| why.reason()),
        "deferredAvailable": renderer.deferred_available(),
        "forwardInDeferred": materials,
    })))
}

/// `render.debug_view`: the renderer's debug views and the G-buffer's, by name.
fn render_debug_view(session: &mut Session, args: &Args) -> Result<ToolOutput, ToolError> {
    use ackee_engine::render::{DebugView, GBufferView, Renderer};
    let asked = args.opt_text("view").map_err(ToolError::from)?;
    let Some(renderer) = session.editor_mut().world_mut().resource_mut::<Renderer>() else {
        return Err(ToolError::new(NO_RENDERER));
    };
    if let Some(name) = asked {
        if name == "none" {
            renderer.set_debug_view(DebugView::None);
            renderer.set_gbuffer_view(GBufferView::None);
        } else if let Some(view) = GBufferView::named(name) {
            renderer.set_debug_view(DebugView::None);
            renderer.set_gbuffer_view(view);
        } else if let Some(view) = DebugView::ALL
            .into_iter()
            .find(|view| view.label().eq_ignore_ascii_case(name))
        {
            renderer.set_gbuffer_view(GBufferView::None);
            renderer.set_debug_view(view);
        } else {
            return Err(ToolError::new(format!(
                "`{name}` is not a debug view; see `debugViews` and `gbufferViews` in a call \
                 without one"
            )));
        }
    }
    Ok(ToolOutput::json(json!({
        "debugView": renderer.debug_view().label(),
        "gbufferView": renderer.gbuffer_view().name(),
        "debugViews": DebugView::ALL.iter().map(|view| view.label()).collect::<Vec<_>>(),
        "gbufferViews": GBufferView::ALL.iter().map(|view| view.name()).collect::<Vec<_>>(),
    })))
}

fn write_recording(session: &Session, args: &Args) -> Result<ToolOutput, ToolError> {
    use ackee_engine::platform::{InputRecording, KeyEvent};
    let relative = args.text("path")?;
    let path = session.asset_path(relative)?;
    let mut events = Vec::new();
    for (index, value) in args.array("events")?.iter().enumerate() {
        let object = value
            .as_object()
            .ok_or_else(|| ToolError::new(format!("`events[{index}]` is not an object")))?;
        let frame = object
            .get("frame")
            .and_then(Value::as_u64)
            .ok_or_else(|| ToolError::new(format!("`events[{index}].frame` is a frame number")))?;
        let name = object
            .get("key")
            .and_then(Value::as_str)
            .ok_or_else(|| ToolError::new(format!("`events[{index}].key` is a key name")))?;
        let key = key_named(name)
            .ok_or_else(|| ToolError::new(format!("`{name}` is not a key the engine knows")))?;
        let down = object
            .get("down")
            .and_then(Value::as_bool)
            .ok_or_else(|| ToolError::new(format!("`events[{index}].down` is true or false")))?;
        events.push(KeyEvent { frame, key, down });
    }
    events.sort_by_key(|event| event.frame);
    let recording = InputRecording {
        events,
        ..Default::default()
    };
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|error| ToolError::new(format!("cannot create `{relative}`: {error}")))?;
    }
    recording.save(&path).map_err(ToolError::new)?;
    Ok(ToolOutput::json(json!({
        "path": session.asset_name(&path),
        "events": recording.events.len(),
    })))
}

/// A key by the name the engine writes in a recording.
fn key_named(name: &str) -> Option<ackee_engine::platform::KeyCode> {
    // The codes round-trip through RON, which is how recordings are written, so the names a
    // client uses are the names the file uses.
    ron::from_str(name).ok()
}

#[cfg(test)]
mod tests {
    use super::{summarize_trace, test_counts};

    fn lines(texts: &[&str]) -> Vec<String> {
        texts.iter().map(|text| (*text).to_string()).collect()
    }

    #[test]
    fn counts_the_tests_over_every_binary() {
        let (passed, failed) = test_counts(&lines(&[
            "running 3 tests",
            "test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out",
            "running 2 tests",
            "test walks ... FAILED",
            "test result: FAILED. 1 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out",
        ]));
        assert_eq!((passed, failed), (4, 1));
    }

    #[test]
    fn summarizes_a_trace_by_scope() {
        let trace = r#"{"traceEvents":[
            {"name":"Frame 0","ph":"X","tid":0,"ts":0,"dur":16000},
            {"name":"physics","ph":"X","tid":0,"ts":100,"dur":4000},
            {"name":"render","ph":"X","tid":0,"ts":5000,"dur":9000},
            {"name":"Frame 1","ph":"X","tid":0,"ts":16000,"dur":16000},
            {"name":"physics","ph":"X","tid":0,"ts":16100,"dur":6000},
            {"name":"render","ph":"X","tid":0,"ts":23000,"dur":8000}
        ]}"#;
        let summary = summarize_trace(trace, 10).expect("a summary");
        assert_eq!(summary["frames"], 2);
        assert_eq!(summary["frameMs"], 16.0);
        let scopes = summary["scopes"].as_array().expect("scopes");
        // The heaviest first.
        assert_eq!(scopes[0]["scope"], "render");
        assert_eq!(scopes[0]["totalMs"], 17.0);
        assert_eq!(scopes[0]["calls"], 2);
        assert_eq!(scopes[0]["perFrameMs"], 8.5);
        assert_eq!(scopes[1]["scope"], "physics");
        assert!(summarize_trace("not json", 5).is_err());
    }
}
