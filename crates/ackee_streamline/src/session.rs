//! The running Streamline: the library, its functions, and the calls the engine makes.

use std::ffi::{CStr, CString, c_char, c_void};
use std::os::windows::ffi::OsStrExt as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock};

use crate::sys::{self, ResultCode, Structure as _};
use crate::{Api, CORE_FILES, CallFailed, Feature, INTERPOSER, Options, Unavailable, signature};

/// The interposer's own functions.
struct Core {
    shutdown: sys::SlShutdown,
    is_feature_supported: sys::SlIsFeatureSupported,
    set_feature_loaded: sys::SlSetFeatureLoaded,
    evaluate: sys::SlEvaluateFeature,
    free_resources: sys::SlFreeResources,
    set_tags: sys::SlSetTagForFrame,
    feature_version: sys::SlGetFeatureVersion,
    upgrade_interface: sys::SlUpgradeInterface,
    set_constants: sys::SlSetConstants,
    feature_function: sys::SlGetFeatureFunction,
    new_frame_token: sys::SlGetNewFrameToken,
    set_d3d_device: sys::SlSetD3dDevice,
}

struct SuperResolution {
    optimal: sys::DlssOptimal,
    state: sys::DlssGetState,
    set_options: sys::DlssSetOptions,
}

struct RayReconstruction {
    optimal: sys::RrOptimal,
    set_options: sys::RrSetOptions,
}

struct FrameGeneration {
    state: sys::FgGetState,
    set_options: sys::FgSetOptions,
}

struct Reflex {
    state: sys::ReflexGetState,
    sleep: sys::ReflexSleep,
    set_options: sys::ReflexSetOptions,
}

struct Latency {
    state: sys::PclGetState,
    set_marker: sys::PclSetMarker,
}

/// A frame's token. Streamline owns what it points at and keeps the last few frames' alive.
#[derive(Clone, Copy, Debug)]
pub struct Token(*const sys::FrameToken);

// SAFETY: a token is only handed back to Streamline, whose calls that take one are documented as
// thread safe, or are made under this module's lock.
unsafe impl Send for Token {}
// SAFETY: as above.
unsafe impl Sync for Token {}

/// A texture handed to Streamline for a frame.
#[derive(Clone, Copy, Debug)]
pub struct Tag {
    pub buffer: sys::BufferType,
    pub resource: sys::Resource,
    pub extent: sys::Extent,
    pub lifecycle: u32,
}

/// The process's Streamline. See the crate's documentation.
pub struct Streamline {
    api: Api,
    directory: PathBuf,
    library: libloading::Library,
    core: Core,
    started: Vec<Feature>,
    running: AtomicBool,
    /// Held for the calls Streamline does not allow to overlap.
    serial: Mutex<()>,
    super_resolution: OnceLock<SuperResolution>,
    ray_reconstruction: OnceLock<RayReconstruction>,
    frame_generation: OnceLock<FrameGeneration>,
    reflex: OnceLock<Reflex>,
    latency: OnceLock<Latency>,
}

impl std::fmt::Debug for Streamline {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Streamline")
            .field("api", &self.api)
            .field("directory", &self.directory)
            .field("features", &self.started)
            .field("running", &self.is_running())
            .finish_non_exhaustive()
    }
}

/// The Streamline started last. Each start is leaked: what holds one (an upscaler, a latency
/// backend) may outlive its shutting down, and a process starts very few.
static SESSION: Mutex<Option<&'static Streamline>> = Mutex::new(None);

/// Why Streamline may not start again in this process, once something has gone wrong in it.
static GIVEN_UP: Mutex<Option<String>> = Mutex::new(None);

/// Streamline's messages, into the engine's log.
unsafe extern "C" fn log(kind: u32, message: *const c_char) {
    if message.is_null() {
        return;
    }
    // SAFETY: Streamline hands over a NUL-terminated string that lives for the call.
    let message = unsafe { CStr::from_ptr(message) }.to_string_lossy();
    let message = message.trim_end();
    match kind {
        0 => tracing::trace!(target: "streamline", "{message}"),
        // Dozens at each start, nearly all about plugins and hooks that were not asked for.
        1 => tracing::debug!(target: "streamline", "{message}"),
        _ => tracing::warn!(target: "streamline", "{message}"),
    }
}

fn wide(path: &Path) -> Vec<u16> {
    path.as_os_str().encode_wide().chain([0]).collect()
}

fn check(call: &'static str, code: ResultCode) -> Result<(), CallFailed> {
    if code == 0 {
        Ok(())
    } else {
        Err(CallFailed { call, code })
    }
}

/// The function a feature's plugin exports as `name`, as the type the caller names.
macro_rules! feature_function {
    ($session:expr, $feature:expr, $name:literal, $kind:ty) => {{
        let pointer = $session.feature_function($feature, $name)?;
        // SAFETY: Streamline returned the plugin's function of this name, whose signature
        // `sys` states.
        unsafe { std::mem::transmute::<*mut c_void, $kind>(pointer.as_ptr()) }
    }};
}

impl Streamline {
    /// Loads Streamline and starts it, before the graphics device it is to serve is made. While
    /// one runs, it is what is returned; once it was shut down a new one starts.
    ///
    /// A process has it for one graphics API, the first it was started for: NVIDIA's libraries
    /// throw while they set themselves up for Direct3D 12 after having run on Vulkan, and crash
    /// on Vulkan again after that. Asked for the other one this is an error, and so is every
    /// start after it, as after [`Streamline::give_up`].
    pub fn start(options: &Options) -> Result<&'static Self, Unavailable> {
        let mut current = SESSION
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(why) = Self::given_up() {
            return Err(Unavailable(why));
        }
        if let Some(session) = *current {
            if session.api != options.api {
                let why = format!(
                    "Streamline has run on {:?} in this process and does not start again for {:?}",
                    session.api, options.api
                );
                if !session.is_running() {
                    session.give_up(why.clone());
                }
                return Err(Unavailable(why));
            }
            if session.is_running() {
                return Ok(session);
            }
        }
        let session: &'static Self = Box::leak(Box::new(Self::load(options)?));
        *current = Some(session);
        Ok(session)
    }

    /// Stops using Streamline for the rest of the process, without another call into it: for
    /// after an error that says an exception was thrown inside, when any later call may throw
    /// one that nothing here can catch.
    pub fn give_up(&self, why: impl Into<String>) {
        self.running.store(false, Ordering::Release);
        *GIVEN_UP
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(why.into());
    }

    /// Why Streamline was given up on, where it was ([`Streamline::give_up`]).
    pub fn given_up() -> Option<String> {
        GIVEN_UP
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    /// The running Streamline, if one was started.
    pub fn current() -> Option<&'static Self> {
        SESSION
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .filter(|session| session.is_running())
    }

    fn load(options: &Options) -> Result<Self, Unavailable> {
        for file in CORE_FILES {
            if !options.directory.join(file).is_file() {
                return Err(Unavailable(format!(
                    "no {file} in {}",
                    options.directory.display()
                )));
            }
        }
        // A feature whose files are not here is left out rather than failing the rest.
        let features: Vec<Feature> = options
            .features
            .iter()
            .copied()
            .filter(|feature| {
                let missing = feature
                    .files()
                    .iter()
                    .find(|file| !options.directory.join(file).is_file());
                if let Some(missing) = missing {
                    tracing::info!(feature = feature.name(), missing, "left out of Streamline");
                }
                missing.is_none()
            })
            .collect();
        let project_id = CString::new(options.project_id.as_str())
            .map_err(|_| Unavailable("the project id holds a NUL".into()))?;
        let engine_version = CString::new(options.engine_version.as_str())
            .map_err(|_| Unavailable("the engine version holds a NUL".into()))?;

        let path = options.directory.join(INTERPOSER);
        let verified = signature::verify(&path).map_err(Unavailable)?;
        // SAFETY: the library is NVIDIA's own, verified just above and held against change
        // until it is loaded; its initialisation has no precondition on this program.
        let library = unsafe { libloading::Library::new(&path) }
            .map_err(|error| Unavailable(format!("{} does not load: {error}", path.display())))?;
        drop(verified);

        macro_rules! export {
            ($name:literal, $kind:ty) => {
                // SAFETY: the type is the exported function's, as `sys` states it.
                *unsafe { library.get::<$kind>($name) }
                    .map_err(|error| Unavailable(format!("{}: {error}", path.display())))?
            };
        }
        let init = export!(b"slInit\0", sys::SlInit);
        let core = Core {
            shutdown: export!(b"slShutdown\0", sys::SlShutdown),
            is_feature_supported: export!(b"slIsFeatureSupported\0", sys::SlIsFeatureSupported),
            set_feature_loaded: export!(b"slSetFeatureLoaded\0", sys::SlSetFeatureLoaded),
            evaluate: export!(b"slEvaluateFeature\0", sys::SlEvaluateFeature),
            free_resources: export!(b"slFreeResources\0", sys::SlFreeResources),
            set_tags: export!(b"slSetTagForFrame\0", sys::SlSetTagForFrame),
            feature_version: export!(b"slGetFeatureVersion\0", sys::SlGetFeatureVersion),
            upgrade_interface: export!(b"slUpgradeInterface\0", sys::SlUpgradeInterface),
            set_constants: export!(b"slSetConstants\0", sys::SlSetConstants),
            feature_function: export!(b"slGetFeatureFunction\0", sys::SlGetFeatureFunction),
            new_frame_token: export!(b"slGetNewFrameToken\0", sys::SlGetNewFrameToken),
            set_d3d_device: export!(b"slSetD3DDevice\0", sys::SlSetD3dDevice),
        };

        let directory = wide(&options.directory);
        let directories = [directory.as_ptr()];
        let ids: Vec<sys::Feature> = features.iter().map(|feature| feature.id()).collect();
        let mut flags = sys::PREFERENCE_NO_STATE_TRACKING
            | sys::PREFERENCE_MANUAL_HOOKING
            | sys::PREFERENCE_FRAME_TAGS;
        if options.allow_updates {
            flags |= sys::PREFERENCE_ALLOW_OTA | sys::PREFERENCE_LOAD_DOWNLOADED;
        }
        let preferences = sys::Preferences {
            header: sys::Preferences::header(),
            show_console: false,
            log_level: sys::LOG_DEFAULT,
            plugin_paths: directories.as_ptr(),
            plugin_path_count: 1,
            logs_path: std::ptr::null(),
            allocate: std::ptr::null(),
            release: std::ptr::null(),
            log: Some(log),
            flags,
            features: ids.as_ptr(),
            feature_count: ids.len() as u32,
            application_id: 0,
            engine: 0,
            engine_version: engine_version.as_ptr(),
            project_id: project_id.as_ptr(),
            api: match options.api {
                Api::D3d12 => sys::API_D3D12,
                Api::Vulkan => sys::API_VULKAN,
            },
        };
        // SAFETY: everything the preferences point at outlives the call, and Streamline copies
        // what it keeps.
        check("slInit", unsafe {
            init(&raw const preferences, sys::SDK_VERSION)
        })?;
        tracing::info!(
            api = ?options.api,
            directory = %options.directory.display(),
            features = ?features,
            "NVIDIA Streamline started"
        );
        Ok(Self {
            api: options.api,
            directory: options.directory.clone(),
            library,
            core,
            started: features,
            running: AtomicBool::new(true),
            serial: Mutex::new(()),
            super_resolution: OnceLock::new(),
            ray_reconstruction: OnceLock::new(),
            frame_generation: OnceLock::new(),
            reflex: OnceLock::new(),
            latency: OnceLock::new(),
        })
    }

    fn serial(&self) -> MutexGuard<'_, ()> {
        self.serial
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub fn is_running(&self) -> bool {
        self.running.load(Ordering::Acquire)
    }

    pub fn api(&self) -> Api {
        self.api
    }

    pub fn directory(&self) -> &Path {
        &self.directory
    }

    /// The interposer's full path, which stands in for the Vulkan loader.
    pub fn interposer(&self) -> PathBuf {
        self.directory.join(INTERPOSER)
    }

    /// Whether `feature` was started: its files were beside the interposer.
    pub fn has(&self, feature: Feature) -> bool {
        self.is_running() && self.started.contains(&feature)
    }

    /// Shuts Streamline down, before the device it serves is destroyed and with nothing of
    /// Streamline's still running on the GPU. Later calls do nothing.
    pub fn shut_down(&self) {
        let _serial = self.serial();
        if self.running.swap(false, Ordering::AcqRel) {
            // SAFETY: called once, with no other serial call under way; the caller answers for
            // the GPU being idle.
            if let Err(error) = check("slShutdown", unsafe { (self.core.shutdown)() }) {
                tracing::warn!(%error, "Streamline did not shut down cleanly");
            }
        }
    }

    /// Whether `feature` runs on the Vulkan physical device given, and if not, why.
    ///
    /// # Safety
    ///
    /// `physical_device` is a live `VkPhysicalDevice` of an instance made through the interposer.
    pub unsafe fn supported_on_vulkan(
        &self,
        feature: Feature,
        physical_device: *mut c_void,
    ) -> Result<(), Unavailable> {
        self.supported(feature, &[], physical_device)
    }

    /// Whether `feature` runs on the adapter with this LUID, and if not, why.
    pub fn supported_on_adapter(&self, feature: Feature, luid: [u8; 8]) -> Result<(), Unavailable> {
        self.supported(feature, &luid, std::ptr::null_mut())
    }

    fn supported(
        &self,
        feature: Feature,
        luid: &[u8],
        physical_device: *mut c_void,
    ) -> Result<(), Unavailable> {
        if !self.has(feature) {
            return Err(Unavailable(format!(
                "{} was not started: {} missing from {}",
                feature.name(),
                feature.files().join(" or "),
                self.directory.display()
            )));
        }
        let info = sys::AdapterInfo {
            header: sys::AdapterInfo::header(),
            luid: if luid.is_empty() {
                std::ptr::null()
            } else {
                luid.as_ptr()
            },
            luid_size: luid.len() as u32,
            vulkan_physical_device: physical_device,
        };
        let _serial = self.serial();
        // SAFETY: the structure and what it points at live for the call.
        let code = unsafe { (self.core.is_feature_supported)(feature.id(), &raw const info) };
        if code == 0 {
            Ok(())
        } else {
            Err(Unavailable(format!(
                "{} cannot run here: {}",
                feature.name(),
                sys::result_name(code)
            )))
        }
    }

    /// The versions of `feature`'s plugin and of the NGX library behind it.
    pub fn version(&self, feature: Feature) -> Result<(sys::Version, sys::Version), CallFailed> {
        let mut version = sys::FeatureVersion {
            header: sys::FeatureVersion::header(),
            streamline: sys::Version::default(),
            ngx: sys::Version::default(),
        };
        // SAFETY: the structure lives for the call.
        check("slGetFeatureVersion", unsafe {
            (self.core.feature_version)(feature.id(), &raw mut version)
        })?;
        Ok((version.streamline, version.ngx))
    }

    /// Loads or unloads a feature's hooks. The window's swapchain is made again after it, since
    /// the hooks are taken up when one is made.
    pub fn set_loaded(&self, feature: Feature, loaded: bool) -> Result<(), CallFailed> {
        let _serial = self.serial();
        // SAFETY: a call with plain values.
        check("slSetFeatureLoaded", unsafe {
            (self.core.set_feature_loaded)(feature.id(), loaded)
        })
    }

    /// Replaces a D3D12 or DXGI interface with Streamline's proxy of it.
    ///
    /// # Safety
    ///
    /// `interface` points at a live COM interface pointer the caller owns a reference to; on
    /// success it holds the proxy, which owns that reference.
    pub unsafe fn upgrade(&self, interface: *mut *mut c_void) -> Result<(), CallFailed> {
        let _serial = self.serial();
        // SAFETY: the caller's promise.
        check("slUpgradeInterface", unsafe {
            (self.core.upgrade_interface)(interface)
        })
    }

    /// Names the D3D12 device Streamline serves, straight after it is made.
    ///
    /// # Safety
    ///
    /// `device` is a live `ID3D12Device`, not a proxy.
    pub unsafe fn set_d3d12_device(&self, device: *mut c_void) -> Result<(), CallFailed> {
        let _serial = self.serial();
        // SAFETY: the caller's promise.
        check("slSetD3DDevice", unsafe {
            (self.core.set_d3d_device)(device)
        })
    }

    /// The token of the frame numbered `frame`, the same one for the same number.
    pub fn token(&self, frame: u32) -> Result<Token, CallFailed> {
        let mut token = std::ptr::null_mut();
        // SAFETY: both pointers live for the call.
        check("slGetNewFrameToken", unsafe {
            (self.core.new_frame_token)(&raw mut token, &raw const frame)
        })?;
        Ok(Token(token))
    }

    /// Hands over the frame's camera and conventions, once a frame.
    pub fn set_constants(
        &self,
        constants: &sys::Constants,
        token: Token,
        viewport: u32,
    ) -> Result<(), CallFailed> {
        let viewport = sys::ViewportHandle::new(viewport);
        // SAFETY: the structures live for the call and the token is Streamline's.
        check("slSetConstants", unsafe {
            (self.core.set_constants)(constants, token.0, &raw const viewport)
        })
    }

    /// Tells Streamline which textures hold the frame's buffers.
    ///
    /// # Safety
    ///
    /// Each resource is live, in the state it names when Streamline uses it, for as long as its
    /// lifecycle says; `commands` is a recording command list or buffer, or null where every
    /// lifecycle reaches the present.
    pub unsafe fn tag(
        &self,
        token: Token,
        viewport: u32,
        tags: &[Tag],
        commands: *mut c_void,
    ) -> Result<(), CallFailed> {
        let viewport = sys::ViewportHandle::new(viewport);
        let tags: Vec<sys::ResourceTag> = tags
            .iter()
            .map(|tag| sys::ResourceTag {
                header: sys::ResourceTag::header(),
                resource: &raw const tag.resource,
                buffer: tag.buffer,
                lifecycle: tag.lifecycle,
                extent: tag.extent,
            })
            .collect();
        // SAFETY: the tags and what they point at live for the call; the rest is the caller's
        // promise.
        check("slSetTagForFrame", unsafe {
            (self.core.set_tags)(
                token.0,
                &raw const viewport,
                tags.as_ptr(),
                tags.len() as u32,
                commands,
            )
        })
    }

    /// Forgets the frame's tags of these buffers, for a frame whose content is not to be used.
    pub fn untag(
        &self,
        token: Token,
        viewport: u32,
        buffers: &[sys::BufferType],
    ) -> Result<(), CallFailed> {
        let viewport = sys::ViewportHandle::new(viewport);
        let tags: Vec<sys::ResourceTag> = buffers
            .iter()
            .map(|buffer| sys::ResourceTag {
                header: sys::ResourceTag::header(),
                resource: std::ptr::null(),
                buffer: *buffer,
                lifecycle: sys::LIFECYCLE_UNTIL_PRESENT,
                extent: sys::Extent::default(),
            })
            .collect();
        // SAFETY: the tags live for the call and name no resource.
        check("slSetTagForFrame", unsafe {
            (self.core.set_tags)(
                token.0,
                &raw const viewport,
                tags.as_ptr(),
                tags.len() as u32,
                std::ptr::null_mut(),
            )
        })
    }

    /// Records `feature`'s work for the frame.
    ///
    /// # Safety
    ///
    /// `commands` is a recording command list or buffer of the device Streamline serves, whose
    /// bound state the caller does not rely on afterwards, and the frame's tags hold until it
    /// has run.
    pub unsafe fn evaluate(
        &self,
        feature: Feature,
        token: Token,
        viewport: u32,
        commands: *mut c_void,
    ) -> Result<(), CallFailed> {
        let viewport = sys::ViewportHandle::new(viewport);
        let inputs = [&raw const viewport.header];
        // SAFETY: the viewport lives for the call; the rest is the caller's promise.
        check("slEvaluateFeature", unsafe {
            (self.core.evaluate)(feature.id(), token.0, inputs.as_ptr(), 1, commands)
        })
    }

    /// Lets go of what `feature` holds for `viewport`, with none of its work still running on
    /// the GPU.
    pub fn free(&self, feature: Feature, viewport: u32) -> Result<(), CallFailed> {
        let viewport = sys::ViewportHandle::new(viewport);
        let _serial = self.serial();
        // SAFETY: the viewport lives for the call; the caller answers for the GPU.
        check("slFreeResources", unsafe {
            (self.core.free_resources)(feature.id(), &raw const viewport)
        })
    }

    fn feature_function(
        &self,
        feature: Feature,
        name: &'static CStr,
    ) -> Result<std::ptr::NonNull<c_void>, CallFailed> {
        let mut pointer = std::ptr::null_mut();
        // SAFETY: the name is NUL-terminated and the output is a live local.
        check("slGetFeatureFunction", unsafe {
            (self.core.feature_function)(feature.id(), name.as_ptr(), &raw mut pointer)
        })?;
        std::ptr::NonNull::new(pointer).ok_or(CallFailed {
            call: "slGetFeatureFunction",
            code: 31,
        })
    }

    fn super_resolution(&self) -> Result<&SuperResolution, CallFailed> {
        if let Some(functions) = self.super_resolution.get() {
            return Ok(functions);
        }
        let feature = Feature::SuperResolution;
        let functions = SuperResolution {
            optimal: feature_function!(
                self,
                feature,
                c"slDLSSGetOptimalSettings",
                sys::DlssOptimal
            ),
            state: feature_function!(self, feature, c"slDLSSGetState", sys::DlssGetState),
            set_options: feature_function!(self, feature, c"slDLSSSetOptions", sys::DlssSetOptions),
        };
        Ok(self.super_resolution.get_or_init(|| functions))
    }

    fn ray_reconstruction(&self) -> Result<&RayReconstruction, CallFailed> {
        if let Some(functions) = self.ray_reconstruction.get() {
            return Ok(functions);
        }
        let feature = Feature::RayReconstruction;
        let functions = RayReconstruction {
            optimal: feature_function!(self, feature, c"slDLSSDGetOptimalSettings", sys::RrOptimal),
            set_options: feature_function!(self, feature, c"slDLSSDSetOptions", sys::RrSetOptions),
        };
        Ok(self.ray_reconstruction.get_or_init(|| functions))
    }

    fn frame_generation(&self) -> Result<&FrameGeneration, CallFailed> {
        if let Some(functions) = self.frame_generation.get() {
            return Ok(functions);
        }
        let feature = Feature::FrameGeneration;
        let functions = FrameGeneration {
            state: feature_function!(self, feature, c"slDLSSGGetState", sys::FgGetState),
            set_options: feature_function!(self, feature, c"slDLSSGSetOptions", sys::FgSetOptions),
        };
        Ok(self.frame_generation.get_or_init(|| functions))
    }

    fn reflex(&self) -> Result<&Reflex, CallFailed> {
        if let Some(functions) = self.reflex.get() {
            return Ok(functions);
        }
        let feature = Feature::Reflex;
        let functions = Reflex {
            state: feature_function!(self, feature, c"slReflexGetState", sys::ReflexGetState),
            sleep: feature_function!(self, feature, c"slReflexSleep", sys::ReflexSleep),
            set_options: feature_function!(
                self,
                feature,
                c"slReflexSetOptions",
                sys::ReflexSetOptions
            ),
        };
        Ok(self.reflex.get_or_init(|| functions))
    }

    fn latency(&self) -> Result<&Latency, CallFailed> {
        if let Some(functions) = self.latency.get() {
            return Ok(functions);
        }
        let feature = Feature::LatencyMarkers;
        let functions = Latency {
            state: feature_function!(self, feature, c"slPCLGetState", sys::PclGetState),
            set_marker: feature_function!(self, feature, c"slPCLSetMarker", sys::PclSetMarker),
        };
        Ok(self.latency.get_or_init(|| functions))
    }

    /// The render sizes DLSS Super Resolution takes in the options' mode at their output size.
    pub fn dlss_optimal(
        &self,
        options: &sys::DlssOptions,
    ) -> Result<sys::OptimalSettings, CallFailed> {
        let functions = self.super_resolution()?;
        let mut settings = empty_settings(sys::OptimalSettings::KIND);
        let _serial = self.serial();
        // SAFETY: both structures live for the call.
        check("slDLSSGetOptimalSettings", unsafe {
            (functions.optimal)(options, &raw mut settings)
        })?;
        Ok(settings)
    }

    pub fn dlss_set_options(
        &self,
        viewport: u32,
        options: &sys::DlssOptions,
    ) -> Result<(), CallFailed> {
        let functions = self.super_resolution()?;
        let viewport = sys::ViewportHandle::new(viewport);
        let _serial = self.serial();
        // SAFETY: both structures live for the call.
        check("slDLSSSetOptions", unsafe {
            (functions.set_options)(&raw const viewport, options)
        })
    }

    /// The video memory DLSS Super Resolution expects to use.
    pub fn dlss_vram(&self, viewport: u32) -> Result<u64, CallFailed> {
        let functions = self.super_resolution()?;
        let viewport = sys::ViewportHandle::new(viewport);
        let mut state = sys::DlssState {
            header: sys::DlssState::header(),
            vram_bytes: 0,
        };
        let _serial = self.serial();
        // SAFETY: both structures live for the call.
        check("slDLSSGetState", unsafe {
            (functions.state)(&raw const viewport, &raw mut state)
        })?;
        Ok(state.vram_bytes)
    }

    /// The render sizes Ray Reconstruction takes in the options' mode at their output size.
    pub fn ray_reconstruction_optimal(
        &self,
        options: &sys::RayReconstructionOptions,
    ) -> Result<sys::OptimalSettings, CallFailed> {
        let functions = self.ray_reconstruction()?;
        let mut settings = empty_settings(sys::OptimalSettings::RAY_RECONSTRUCTION);
        let _serial = self.serial();
        // SAFETY: both structures live for the call.
        check("slDLSSDGetOptimalSettings", unsafe {
            (functions.optimal)(options, &raw mut settings)
        })?;
        Ok(settings)
    }

    pub fn ray_reconstruction_set_options(
        &self,
        viewport: u32,
        options: &sys::RayReconstructionOptions,
    ) -> Result<(), CallFailed> {
        let functions = self.ray_reconstruction()?;
        let viewport = sys::ViewportHandle::new(viewport);
        let _serial = self.serial();
        // SAFETY: both structures live for the call.
        check("slDLSSDSetOptions", unsafe {
            (functions.set_options)(&raw const viewport, options)
        })
    }

    pub fn frame_generation_set_options(
        &self,
        viewport: u32,
        options: &sys::FrameGenerationOptions,
    ) -> Result<(), CallFailed> {
        let functions = self.frame_generation()?;
        let viewport = sys::ViewportHandle::new(viewport);
        let _serial = self.serial();
        // SAFETY: both structures live for the call.
        check("slDLSSGSetOptions", unsafe {
            (functions.set_options)(&raw const viewport, options)
        })
    }

    /// What frame generation is doing and can do. Asking resets its count of images presented.
    pub fn frame_generation_state(
        &self,
        viewport: u32,
    ) -> Result<sys::FrameGenerationState, CallFailed> {
        let functions = self.frame_generation()?;
        let viewport = sys::ViewportHandle::new(viewport);
        let mut state = sys::FrameGenerationState {
            header: sys::FrameGenerationState::header(),
            vram_bytes: 0,
            status: 0,
            minimum_size: 0,
            presented: 0,
            frames_to_generate_max: 0,
            reserved_4: sys::INVALID,
            vsync_available: sys::INVALID,
            inputs_fence: std::ptr::null_mut(),
            inputs_fence_value: 0,
            dynamic_supported: sys::INVALID,
        };
        let _serial = self.serial();
        // SAFETY: both structures live for the call, and no options are passed.
        check("slDLSSGGetState", unsafe {
            (functions.state)(&raw const viewport, &raw mut state, std::ptr::null())
        })?;
        Ok(state)
    }

    pub fn reflex_set_options(&self, options: &sys::ReflexOptions) -> Result<(), CallFailed> {
        let functions = self.reflex()?;
        let _serial = self.serial();
        // SAFETY: the structure lives for the call.
        check("slReflexSetOptions", unsafe {
            (functions.set_options)(options)
        })
    }

    /// Waits until the driver says the frame should start. Holds no lock while it waits.
    pub fn reflex_sleep(&self, token: Token) -> Result<(), CallFailed> {
        let functions = self.reflex()?;
        // SAFETY: the token is Streamline's, and the call is documented as thread safe.
        check("slReflexSleep", unsafe { (functions.sleep)(token.0) })
    }

    pub fn reflex_state(&self) -> Result<Box<sys::ReflexState>, CallFailed> {
        let functions = self.reflex()?;
        let report = sys::ReflexReport {
            header: sys::ReflexReport::header(),
            frame: 0,
            input_sample: 0,
            simulation_start: 0,
            simulation_end: 0,
            render_submit_start: 0,
            render_submit_end: 0,
            present_start: 0,
            present_end: 0,
            driver_start: 0,
            driver_end: 0,
            os_render_queue_start: 0,
            os_render_queue_end: 0,
            gpu_render_start: 0,
            gpu_render_end: 0,
            gpu_active_us: 0,
            gpu_frame_us: 0,
        };
        let report_2 = sys::ReflexReport2 {
            header: sys::ReflexReport2::header(),
            camera_constructed: 0,
            cross_adapter_copy_us: 0,
        };
        let mut state = Box::new(sys::ReflexState {
            header: sys::ReflexState::header(),
            low_latency_available: false,
            report_available: false,
            stats_message: 0,
            reports: [report; sys::REFLEX_REPORTS],
            flash_driver_controlled: false,
            reports_2: [report_2; sys::REFLEX_REPORTS],
        });
        let _serial = self.serial();
        // SAFETY: the structure lives for the call.
        check("slReflexGetState", unsafe {
            (functions.state)(&raw mut *state)
        })?;
        Ok(state)
    }

    /// Tells the driver where the frame is.
    pub fn marker(&self, marker: sys::Marker, token: Token) -> Result<(), CallFailed> {
        let functions = self.latency()?;
        // SAFETY: the token is Streamline's, and the call is documented as thread safe.
        check("slPCLSetMarker", unsafe {
            (functions.set_marker)(marker, token.0)
        })
    }

    /// The window message a latency tool pings the application with; 0 where there is none.
    pub fn ping_message(&self) -> Result<u32, CallFailed> {
        let functions = self.latency()?;
        let mut state = sys::PclState {
            header: sys::PclState::header(),
            stats_message: 0,
        };
        let _serial = self.serial();
        // SAFETY: the structure lives for the call.
        check("slPCLGetState", unsafe {
            (functions.state)(&raw mut state)
        })?;
        Ok(state.stats_message)
    }

    /// The loaded library, for the graphics API entry points it exports.
    pub fn library(&self) -> &libloading::Library {
        &self.library
    }
}

fn empty_settings(kind: sys::Guid) -> sys::OptimalSettings {
    let mut header = sys::OptimalSettings::header();
    header.kind = kind;
    sys::OptimalSettings {
        header,
        render_width: 0,
        render_height: 0,
        sharpness: 0.0,
        min_width: 0,
        min_height: 0,
        max_width: 0,
        max_height: 0,
    }
}
