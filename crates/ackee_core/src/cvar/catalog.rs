//! The engine's console variables (Phase 85b), and the `ACKEE_*` environment variables each
//! one stands for.
//!
//! Every old switch keeps working under its old name: the environment is an alias, read when
//! the value is asked for (ADR 0106). The variables a test harness, a build script or the
//! `ackee` tool reads (`ACKEE_REQUIRE_GPU`, `ACKEE_TEST_OUTPUT`, `ACKEE_PLAYER`, the tool
//! directories) stay environment variables and are listed in [`NOT_CVARS`].

use super::{Def, EnvAlias, Kind, Scope};

const DEV: Scope = Scope::Development;
const SHIP: Scope = Scope::Shipping;

/// Rendering.
pub const RENDERING: &[Def] = &[
    Def::switch(
        "r.ray_tracing",
        "Ray tracing where the GPU has it; off draws the fallbacks (probes, screen-space \
         reflections) a GPU without it draws",
        SHIP,
    )
    .with_env(&[EnvAlias::value("ACKEE_RAY_TRACING")]),
    Def::switch(
        "r.mesh_shaders",
        "Mesh shaders where the GPU has them; off culls with the compute path, which draws \
         the same frame",
        SHIP,
    )
    .with_env(&[EnvAlias::value("ACKEE_MESH_SHADERS")]),
    Def::switch(
        "r.gpu_driven",
        "GPU-driven drawing (meshlets) where the GPU can; off draws with the vertex path a \
         Downlevel GPU uses",
        SHIP,
    )
    .with_env(&[EnvAlias::value("ACKEE_GPU_DRIVEN")]),
    Def::switch(
        "r.dlss",
        "DLSS where the machine can run it; off keeps FSR and makes the device as a machine \
         without DLSS would, on forces the DLSS device in a headless run",
        SHIP,
    )
    .with_env(&[EnvAlias::value("ACKEE_DLSS")]),
    Def::switch(
        "r.ray_reconstruction",
        "DLSS Ray Reconstruction where it can run; off keeps Super Resolution and the \
         engine's own reflection denoiser",
        SHIP,
    )
    .with_env(&[EnvAlias::value("ACKEE_RAY_RECONSTRUCTION")]),
    Def::new(
        "r.render_tier",
        Kind::Text,
        "",
        "The renderer's tier: `full`, `downlevel`, or empty for what the GPU supports",
        SHIP,
    )
    .with_env(&[EnvAlias::value("ACKEE_RENDER_TIER")]),
    Def::switch(
        "r.low_latency",
        "The GPU driver's low latency mode (NVIDIA Reflex) for a window: auto asks for it where \
         the game allows, off makes the device and swapchain as a machine without it would",
        SHIP,
    )
    .with_env(&[EnvAlias::value("ACKEE_LOW_LATENCY")]),
    Def::switch(
        "r.mega_geometry",
        "RTX Mega Geometry's cluster extensions: auto asks for them where the game allows, on \
         also in a headless run",
        SHIP,
    )
    .with_env(&[EnvAlias::value("ACKEE_MEGA_GEOMETRY")]),
    Def::switch(
        "r.opacity_micromaps",
        "Opacity micromaps for masked foliage where the device builds them: auto where the \
         game allows, on also in a headless run",
        SHIP,
    )
    .with_env(&[EnvAlias::value("ACKEE_OPACITY_MICROMAPS")]),
    Def::switch(
        "r.ray_opaque_geometry",
        "Marks opaque materials' geometry opaque in the ray scene; off shows the frames are \
         the same either way",
        DEV,
    )
    .with_env(&[EnvAlias::value("ACKEE_RAY_OPAQUE_GEOMETRY")]),
    Def::switch(
        "r.gpu_skinning",
        "Skinning in compute where the tier has it; off skins in the vertex shader, as \
         Downlevel does",
        DEV,
    )
    .with_env(&[EnvAlias::value("ACKEE_GPU_SKINNING")]),
    Def::switch(
        "r.coarse_fog",
        "Lights the fog on an eighth of the grid, as a phone or a tablet does",
        DEV,
    )
    .with_env(&[EnvAlias::value("ACKEE_COARSE_FOG")]),
    Def::switch(
        "r.late_acquire",
        "Takes the window's image once the frame is with the GPU, rather than before it is drawn, \
         as an iPhone or an iPad does",
        DEV,
    )
    .with_env(&[EnvAlias::value("ACKEE_LATE_ACQUIRE")]),
    Def::switch(
        "r.lean_forward",
        "Draws plain materials with a smaller forward shader on Apple's GPUs; off draws them \
         with the whole one",
        DEV,
    )
    .with_env(&[EnvAlias::value("ACKEE_LEAN_FORWARD")]),
    Def::switch(
        "r.parallel_pipelines",
        "Builds render pipelines on the worker pool; off builds them one at a time",
        DEV,
    )
    .with_env(&[EnvAlias::value("ACKEE_PARALLEL_PIPELINES")]),
    Def::switch(
        "r.voxel_rows",
        "Voxelizes the GI clipmap a row of triangles a thread; off is a thread a triangle, \
         for measuring what rows save",
        DEV,
    )
    .with_env(&[EnvAlias::value("ACKEE_VOXEL_ROWS")]),
    Def::switch(
        "r.voxel_settle",
        "Keeps the settled layer of the GI clipmap; off voxelizes every surface every frame",
        DEV,
    )
    .with_env(&[EnvAlias::value("ACKEE_VOXEL_SETTLE")]),
    Def::new(
        "r.hide",
        Kind::Text,
        "",
        "Parts of the scene to leave out, comma-separated, to measure what each costs: `grass` \
         (foliage that casts no shadow), `trees` (the meshes of foliage that does), \
         `impostors`, `terrain`, `meshes` (everything else opaque) and `sky`",
        DEV,
    ),
    Def::switch(
        "r.dxc",
        "DXC for D3D12 shaders where it is found; off compiles with FXC",
        SHIP,
    )
    .with_env(&[EnvAlias::value("ACKEE_DXC")]),
    Def::switch(
        "r.dxc_cache",
        "Keeps DXC's output between runs; off compiles every shader every run",
        SHIP,
    )
    .with_env(&[EnvAlias::value("ACKEE_DXC_CACHE")]),
    Def::new(
        "r.dxc_cache_dir",
        Kind::Text,
        "",
        "Where DXC's output is kept; empty for the pipeline cache's `dxc` folder",
        SHIP,
    )
    .with_env(&[EnvAlias::value("ACKEE_DXC_CACHE_DIR")]),
    Def::new(
        "r.shader_dir",
        Kind::Text,
        "",
        "The shader directory hot reloaded from; empty for the source checkout's",
        DEV,
    )
    .with_env(&[EnvAlias::value("ACKEE_SHADER_DIR")]),
    Def::new(
        "r.backend_fail",
        Kind::Text,
        "",
        "Backends (`vulkan`, `dx12`, `gl`, comma-separated) to treat as failing, to test the \
         fallback",
        DEV,
    )
    .with_env(&[EnvAlias::value("ACKEE_BACKEND_FAIL")]),
    Def::switch(
        "r.dlss_splice",
        "Splices DLSS's output into the frame graph; off copies it",
        DEV,
    )
    .with_env(&[EnvAlias::value("ACKEE_DLSS_SPLICE")]),
    Def::new(
        "r.dlss_dir",
        Kind::Text,
        "",
        "Where NVIDIA's DLSS libraries are looked for after the executable's directory",
        DEV,
    )
    .with_env(&[EnvAlias::value("ACKEE_DLSS_DIR")]),
    Def::new(
        "r.graphics",
        Kind::Text,
        "",
        "Graphics settings by name for the run, as a parity row's `graphics` gives them \
         (`anti_aliasing=3,upscaler_quality=1`)",
        // Shipping: these are the settings an options menu sets, and `ackee parity` hands a
        // row's `graphics` to the packaged run as well as the loose one. A packaged game that
        // refused them would draw the scene's own settings and be compared as if it had not.
        SHIP,
    )
    .with_env(&[EnvAlias::value("ACKEE_GRAPHICS")]),
    Def::new(
        "r.gpu_breadcrumbs",
        Kind::Bool,
        "false",
        "D3D12 DRED breadcrumbs and page-fault reports, put in the crash report when the \
         device is lost; read when the device is made",
        SHIP,
    ),
];

/// Audio.
pub const AUDIO: &[Def] = &[
    Def::new(
        "a.microphone",
        Kind::Bool,
        "true",
        "Opens the microphone for voice chat",
        SHIP,
    )
    .with_env(&[EnvAlias::when_set("ACKEE_NO_MICROPHONE", "false")]),
    Def::new(
        "a.master_volume",
        Kind::Float { min: 0.0, max: 1.0 },
        "1",
        "The master bus's volume; given, it replaces the game's own",
        SHIP,
    ),
    Def::new(
        "a.max_voices",
        Kind::Int { min: 0, max: 4096 },
        "0",
        "Voices heard at once before the quietest go virtual; 0 keeps the game's setting",
        SHIP,
    ),
];

/// Networking.
pub const NETWORKING: &[Def] = &[
    Def::new(
        "net.lag_ms",
        Kind::Float {
            min: 0.0,
            max: 5000.0,
        },
        "0",
        "Simulated one-way latency on packets received, for sessions started from now on",
        DEV,
    ),
    Def::new(
        "net.jitter_ms",
        Kind::Float {
            min: 0.0,
            max: 1000.0,
        },
        "0",
        "Simulated jitter around the latency, for sessions started from now on",
        DEV,
    ),
    Def::new(
        "net.loss",
        Kind::Float { min: 0.0, max: 1.0 },
        "0",
        "The share of received packets dropped, 0 to 1, for sessions started from now on",
        DEV,
    ),
    Def::new(
        "net.allow_cheats",
        Kind::Bool,
        "false",
        "Whether this host lets its clients run cheats in a session it serves",
        SHIP,
    ),
    Def::new(
        "net.compression",
        Kind::Bool,
        "true",
        "Whether a server packs spawns and snapshots (LZ4) where that makes them smaller",
        SHIP,
    ),
    Def::new(
        "net.adaptive_budget",
        Kind::Bool,
        "false",
        "Whether each connection's snapshot budget grows while entities wait for room and \
         shrinks when it falls behind; off, every snapshot has 1,100 bytes",
        SHIP,
    ),
    Def::new(
        "net.parallel_snapshots_from",
        Kind::Int { min: 0, max: 1024 },
        "8",
        "From this many clients a server builds their snapshots on the worker pool; 0 never \
         does. The bytes are the same either way",
        SHIP,
    ),
];

/// Traces (Phase 85a).
pub const TRACES: &[Def] = &[
    Def::new(
        "trace.record",
        Kind::Bool,
        "false",
        "Keeps the last `trace.window_secs` of frames, loads and packets in memory",
        DEV,
    ),
    Def::new(
        "trace.window_secs",
        Kind::Float {
            min: 0.5,
            max: 600.0,
        },
        "10",
        "How many seconds a trace keeps",
        DEV,
    ),
    Def::new(
        "trace.hitch_ms",
        Kind::Float {
            min: 0.0,
            max: 10000.0,
        },
        "0",
        "Saves the trace when a frame takes longer than this; 0 for never",
        DEV,
    ),
    Def::new(
        "trace.dir",
        Kind::Text,
        "",
        "Where hitch captures are written; empty for the working directory's `traces`",
        DEV,
    ),
];

/// The console (Phase 85c).
pub const CONSOLE: &[Def] = &[Def::new(
    "console.key",
    Kind::Text,
    "Backquote",
    "The key that opens the drop-down console (a key code's name, or `none`)",
    DEV,
)];

/// The engine itself.
pub const ENGINE: &[Def] = &[
    Def::new(
        "core.threads",
        Kind::Int { min: 0, max: 1024 },
        "0",
        "Worker threads; 0 for the project's setting, else one fewer than the CPU has",
        SHIP,
    )
    .with_env(&[EnvAlias::value("ACKEE_THREADS")]),
    Def::new(
        "core.log",
        Kind::Text,
        "",
        "The log filter in `tracing`'s syntax (`warn,ackee_render=debug`), read at start; \
         empty for `RUST_LOG`, else `info`",
        SHIP,
    )
    .with_env(&[EnvAlias::value("ACKEE_LOG")]),
    Def::new(
        "core.locale",
        Kind::Text,
        "",
        "The string tables' locale (`de`, `pt-BR`), over the command line's and the store's",
        SHIP,
    )
    .with_env(&[EnvAlias::value("ACKEE_LOCALE")]),
    Def::new(
        "core.assets",
        Kind::Text,
        "",
        "The asset directory the demo cube is read from; empty for the checkout's",
        DEV,
    )
    .with_env(&[EnvAlias::value("ACKEE_ASSETS")]),
];

/// The platform services.
pub const PLATFORM: &[Def] = &[
    Def::switch(
        "platform.touch_device",
        "Whether the machine is one a game is played on by touch, whose on-screen controls show \
         before anything is touched: a phone or a tablet, unless this says",
        DEV,
    )
    .with_env(&[EnvAlias::value("ACKEE_TOUCH_DEVICE")]),
    Def::new(
        "platform.fake_dlc",
        Kind::Text,
        "",
        "DLC app ids (comma-separated) owned whatever the store says, with store pages that open \
     without a store; for tests, never in a shipped game",
        DEV,
    )
    .with_env(&[EnvAlias::value("ACKEE_FAKE_DLC")]),
    Def::new(
        "platform.test_store",
        Kind::Text,
        "",
        "Products (comma-separated ids, each with `:consumable` or `:subscription` if it is one) a \
     test store sells for nothing, in place of the platform's; for tests, never in a shipped game",
        DEV,
    )
    .with_env(&[EnvAlias::value("ACKEE_TEST_STORE")]),
];

/// The tools.
pub const TOOLS: &[Def] = &[Def::new(
    "tools.gpu_software",
    Kind::Bool,
    "false",
    "Lets software adapters (WARP, llvmpipe) run tool jobs and bakes, slowly",
    DEV,
)
.with_env(&[
    EnvAlias::value("ACKEE_GPU_SOFTWARE"),
    EnvAlias::value("ACKEE_BAKE_SOFTWARE"),
])];

/// Every engine variable, in categories.
pub fn all() -> impl Iterator<Item = &'static Def> {
    [
        RENDERING, AUDIO, NETWORKING, TRACES, CONSOLE, ENGINE, PLATFORM, TOOLS,
    ]
    .into_iter()
    .flatten()
}

/// The `ACKEE_*` environment variables that are not console variables, and why.
pub const NOT_CVARS: &[(&str, &str)] = &[
    (
        "ACKEE_REQUIRE_GPU",
        "the test harness: fail rather than skip without a GPU",
    ),
    (
        "ACKEE_REQUIRE_CPP",
        "the test harness: fail rather than skip without CMake",
    ),
    (
        "ACKEE_REQUIRE_DLSS",
        "the test harness: fail rather than skip without DLSS",
    ),
    (
        "ACKEE_REQUIRE_REFLEX",
        "the test harness: fail rather than skip without NVIDIA Reflex",
    ),
    ("ACKEE_REQUIRE_MICROMAPS", "the test harness"),
    ("ACKEE_REQUIRE_MEGA_GEOMETRY", "the test harness"),
    (
        "ACKEE_TEST_OUTPUT",
        "the test harness: where tests write what they render",
    ),
    (
        "ACKEE_WINDOW",
        "the test harness: `hidden` keeps a windowed run's window off the screen, `background` \
         shows it without taking the keyboard",
    ),
    ("ACKEE_BLESS", "the test harness: write new expected files"),
    ("ACKEE_PARITY_ONLY", "the test harness: run one parity row"),
    ("ACKEE_DETERMINISM_OUT", "the test harness"),
    ("ACKEE_BENCH_*", "benchmarks' sizes"),
    ("ACKEE_FUZZ_*", "the fuzzer's settings"),
    ("ACKEE_*_CHILD", "a test starting itself in a child process"),
    (
        "ACKEE_BUILD_COMMIT",
        "build time: the commit stamped into crash reports",
    ),
    ("ACKEE_RUSTC_VERSION", "build time"),
    (
        "ACKEE_PROBE_VARIANT",
        "build time: the ABI probe module's variant",
    ),
    (
        "ACKEE_ENGINE_ROOT",
        "the ackee tool: where the engine checkout is",
    ),
    ("ACKEE_PLAYER", "the ackee tool: the player executable"),
    ("ACKEE_SERVER", "the ackee tool: the server executable"),
    (
        "ACKEE_DXC_DIR",
        "the ackee tool and the renderer: where DXC is, one meaning for both",
    ),
    (
        "ACKEE_AGILITY_DIR",
        "the ackee tool and the renderer: where the Agility SDK is",
    ),
    (
        "ACKEE_STEAM_DIR",
        "the ackee tool: where the Steamworks SDK is",
    ),
    ("ACKEE_STEAMCMD", "the ackee tool: SteamCMD"),
    ("ACKEE_STEAM_BUILDER", "the ackee tool: SteamPipe's builder"),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_unique_and_aliases_are_not_listed_as_environment_only() {
        let mut names: Vec<&str> = all().map(|def| def.name).collect();
        names.sort_unstable();
        let before = names.len();
        names.dedup();
        assert_eq!(names.len(), before, "a name is used twice");
        for def in all() {
            assert!(def.name.starts_with(def.category()));
            for alias in def.env {
                assert!(
                    NOT_CVARS.iter().all(|(name, _)| *name != alias.name),
                    "{} is both",
                    alias.name
                );
            }
        }
    }

    /// `ackee parity` gives a row's `graphics` to its packaged runs through `ACKEE_GRAPHICS`,
    /// and a packaged game is a shipping build: as a development variable it was refused
    /// there, and the packaged `villa_fsr` drew the plain villa.
    #[test]
    fn a_shipping_build_takes_the_runs_graphics_settings() {
        let graphics = all().find(|def| def.name == "r.graphics").unwrap();
        assert_eq!(graphics.scope, Scope::Shipping);
        assert!(graphics.env.iter().any(|a| a.name == "ACKEE_GRAPHICS"));
    }
}
