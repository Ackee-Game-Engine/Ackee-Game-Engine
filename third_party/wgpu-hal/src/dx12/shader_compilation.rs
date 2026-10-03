use alloc::{string::String, vec::Vec};
use core::ffi::CStr;
use std::path::PathBuf;

use crate::auxil::dxgi::result::HResult;
// Ackee: the DXC output cache (third_party/PATCHES.md).
use super::dxc_cache::{DxcCache, DxcCacheStats, DxcIdentity};
use thiserror::Error;
use windows::{
    core::{Interface, PCSTR, PCWSTR},
    Win32::Graphics::Direct3D::{Dxc, Fxc, ID3DBlob, D3D_SHADER_MACRO},
};

pub(super) enum CompilerContainer {
    Fxc(CompilerFxc),
    DynamicDxc(CompilerDynamicDxc),
    #[cfg_attr(not(static_dxc), allow(unused))]
    StaticDxc(CompilerStaticDxc),
}

pub(super) struct CompilerFxc {
    fxc: FxcLib,
}

pub(super) struct CompilerDynamicDxc {
    max_shader_model: wgt::DxcShaderModel,
    // Ackee: one compiler per compile running at once, not one shared (PATCHES.md).
    compilers: CompilerPool,
    // Has to be held onto for the lifetime of the device otherwise shaders will fail to compile.
    // Only needed when using dynamic linking.
    _dxc: DxcLib,
    // Ackee: DXC's output kept across runs, when a directory is set (dxc_cache.rs).
    cache: Option<DxcCache>,
}

pub(super) struct CompilerStaticDxc {
    max_shader_model: wgt::DxcShaderModel,
    // Ackee: as for the dynamic DXC.
    compilers: CompilerPool,
    // Ackee: as for the dynamic DXC.
    cache: Option<DxcCache>,
}

/// Ackee: (third_party/PATCHES.md, change 5) DXC's compiler objects are not thread-safe -- `DxcCreateInstance` is, the
/// objects it makes are not, and two compiles on one object at once can crash -- while wgpu
/// creates pipelines on whatever thread asks. A compile takes an idle compiler, or makes one
/// when every one is busy, and gives it back after; one thread compiling serially only ever uses
/// the first, as before.
pub(super) struct CompilerPool {
    idle: std::sync::Mutex<Vec<Dxc::IDxcCompiler3>>,
}

impl CompilerPool {
    fn new(first: Dxc::IDxcCompiler3) -> Self {
        Self {
            idle: std::sync::Mutex::new(alloc::vec![first]),
        }
    }

    fn with<R>(
        &self,
        make: impl FnOnce() -> Result<Dxc::IDxcCompiler3, crate::DeviceError>,
        body: impl FnOnce(&Dxc::IDxcCompiler3) -> Result<R, crate::PipelineError>,
    ) -> Result<R, crate::PipelineError> {
        let idle = self
            .idle
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .pop();
        let compiler = match idle {
            Some(compiler) => compiler,
            None => make()?,
        };
        let result = body(&compiler);
        self.idle
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(compiler);
        result
    }
}

#[derive(Debug, Error)]
pub(super) enum GetContainerError {
    #[error(transparent)]
    Device(#[from] crate::DeviceError),
    #[error("Failed to load {0}: {1}")]
    FailedToLoad(&'static str, libloading::Error),
}

impl CompilerContainer {
    pub(super) fn new_fxc() -> Result<Self, GetContainerError> {
        FxcLib::new_dynamic().map(|fxc| Self::Fxc(CompilerFxc { fxc }))
    }

    pub(super) fn new_dynamic_dxc(dxc_path: PathBuf) -> Result<Self, GetContainerError> {
        let dxc = DxcLib::new_dynamic(dxc_path.clone())
            .map_err(|e| GetContainerError::FailedToLoad("dxcompiler.dll", e))?;

        let compiler = dxc.create_instance::<Dxc::IDxcCompiler3>()?;

        let (mut major, mut minor) = (1, 0);
        // DXC 1.0 didn't support this. If the cast fails assume it is DXC 1.0.
        if let Ok(version_info) = compiler.cast::<Dxc::IDxcVersionInfo>() {
            unsafe {
                version_info.GetVersion(&mut major, &mut minor).unwrap();
            }
        }

        // Ackee: the DXC output cache, keyed on everything about this DXC that its output can
        // depend on (dxc_cache.rs).
        let cache = super::dxc_cache::dxc_cache_directory().and_then(|_| {
            let commit = dxc_commit(&compiler);
            let validator = dxc
                .create_instance::<Dxc::IDxcValidator>()
                .ok()
                .and_then(|validator| dxc_version(&validator));
            DxcCache::new(DxcIdentity::dynamic(
                &dxc_path,
                (major, minor),
                commit,
                validator,
            ))
        });

        Ok(Self::DynamicDxc(CompilerDynamicDxc {
            max_shader_model: wgt::DxcShaderModel::from_dxc_version(major, minor),
            compilers: CompilerPool::new(compiler),
            _dxc: dxc,
            cache,
        }))
    }

    /// Creates a [`CompilerContainer`] that delegates to the statically-linked version of DXC.
    pub(super) fn new_static_dxc() -> Result<CompilerContainer, crate::DeviceError> {
        #[cfg(static_dxc)]
        {
            unsafe {
                let compiler = dxc_create_instance::<Dxc::IDxcCompiler3>(|clsid, iid, ppv| {
                    windows_core::HRESULT(mach_dxcompiler_rs::DxcCreateInstance(
                        clsid.cast(),
                        iid.cast(),
                        ppv,
                    ))
                })?;

                Ok(CompilerContainer::StaticDxc(CompilerStaticDxc {
                    max_shader_model: wgt::DxcShaderModel::V6_7,
                    compilers: CompilerPool::new(compiler),
                    cache: DxcCache::new(DxcIdentity::static_dxc()),
                }))
            }
        }
        #[cfg(not(static_dxc))]
        {
            panic!("Attempted to create a static DXC shader compiler, but the static-dxc feature was not enabled")
        }
    }

    pub(super) fn max_shader_model(&self) -> Option<wgt::DxcShaderModel> {
        match self {
            CompilerContainer::Fxc(..) => None,
            CompilerContainer::DynamicDxc(CompilerDynamicDxc {
                max_shader_model, ..
            })
            | CompilerContainer::StaticDxc(CompilerStaticDxc {
                max_shader_model, ..
            }) => Some(max_shader_model.clone()),
        }
    }

    pub(super) fn compile(
        &self,
        device: &super::Device,
        source: &str,
        source_name: Option<&CStr>,
        raw_ep: &str,
        stage_bit: wgt::ShaderStages,
        full_stage: &str,
    ) -> Result<super::CompiledShader, crate::PipelineError> {
        match self {
            CompilerContainer::Fxc(CompilerFxc { fxc }) => compile_fxc(
                device,
                source,
                source_name,
                raw_ep,
                stage_bit,
                full_stage,
                fxc,
            ),
            CompilerContainer::DynamicDxc(CompilerDynamicDxc {
                compilers, cache, ..
            })
            | CompilerContainer::StaticDxc(CompilerStaticDxc {
                compilers, cache, ..
            }) => {
                let arguments = dxc_arguments(device, source_name, raw_ep, full_stage);
                // Ackee: the DXC output cache. Only DXIL DXC produced without error is kept.
                let key = cache.as_ref().and_then(|cache| {
                    let arguments: Vec<&str> = arguments.iter().map(String::as_str).collect();
                    cache.key(&arguments, source.as_bytes())
                });
                if let (Some(cache), Some(key)) = (cache.as_ref(), key.as_ref()) {
                    if let Some(dxil) = cache.load(key) {
                        return Ok(super::CompiledShader::Precompiled(dxil));
                    }
                }
                // Ackee: a compiler no other thread is using (PATCHES.md).
                let compiled = compilers.with(
                    || self.new_dxc_compiler(),
                    |compiler| compile_dxc(source, &arguments, stage_bit, compiler),
                )?;
                if let (Some(cache), Some(key), super::CompiledShader::Dxc(blob)) =
                    (cache.as_ref(), key.as_ref(), &compiled)
                {
                    // SAFETY: the blob is DXC's output, alive for this borrow.
                    let dxil = unsafe {
                        core::slice::from_raw_parts(
                            blob.GetBufferPointer().cast::<u8>(),
                            blob.GetBufferSize(),
                        )
                    };
                    cache.store(key, dxil);
                }
                Ok(compiled)
            }
        }
    }

    /// Ackee: another DXC compiler object, for a compile while every other one is busy
    /// (PATCHES.md): `DxcCreateInstance` is thread-safe, the objects it makes are not.
    fn new_dxc_compiler(&self) -> Result<Dxc::IDxcCompiler3, crate::DeviceError> {
        match self {
            CompilerContainer::DynamicDxc(CompilerDynamicDxc { _dxc, .. }) => {
                _dxc.create_instance::<Dxc::IDxcCompiler3>()
            }
            #[cfg(static_dxc)]
            CompilerContainer::StaticDxc(..) => unsafe {
                dxc_create_instance::<Dxc::IDxcCompiler3>(|clsid, iid, ppv| {
                    windows_core::HRESULT(mach_dxcompiler_rs::DxcCreateInstance(
                        clsid.cast(),
                        iid.cast(),
                        ppv,
                    ))
                })
            },
            _ => Err(crate::DeviceError::Unexpected),
        }
    }

    /// Ackee: what the DXC output cache has done, when this compiler has one.
    pub(super) fn dxc_cache_stats(&self) -> Option<DxcCacheStats> {
        match self {
            CompilerContainer::Fxc(..) => None,
            CompilerContainer::DynamicDxc(CompilerDynamicDxc { cache, .. })
            | CompilerContainer::StaticDxc(CompilerStaticDxc { cache, .. }) => {
                cache.as_ref().map(DxcCache::stats)
            }
        }
    }
}

/// Ackee: a DXC object's version, from `IDxcVersionInfo`.
fn dxc_version<T: Interface>(object: &T) -> Option<(u32, u32)> {
    let info = object.cast::<Dxc::IDxcVersionInfo>().ok()?;
    let (mut major, mut minor) = (0, 0);
    unsafe { info.GetVersion(&mut major, &mut minor) }.ok()?;
    Some((major, minor))
}

/// Ackee: DXC's commit count and hash, from `IDxcVersionInfo2`.
fn dxc_commit(compiler: &Dxc::IDxcCompiler3) -> Option<(u32, String)> {
    let info = compiler.cast::<Dxc::IDxcVersionInfo2>().ok()?;
    let mut count = 0;
    let mut hash: *mut i8 = core::ptr::null_mut();
    unsafe { info.GetCommitInfo(&mut count, &mut hash) }.ok()?;
    if hash.is_null() {
        return Some((count, String::new()));
    }
    // SAFETY: DXC hands back a NUL-terminated string it allocated with CoTaskMemAlloc, which is
    // copied and then freed with CoTaskMemFree.
    let text = unsafe { CStr::from_ptr(hash.cast()) }
        .to_string_lossy()
        .into_owned();
    unsafe { windows::Win32::System::Com::CoTaskMemFree(Some(hash.cast_const().cast())) };
    Some((count, text))
}

type D3DCompileFn = unsafe extern "system" fn(
    psrcdata: *const core::ffi::c_void,
    srcdatasize: usize,
    psourcename: PCSTR,
    pdefines: *const D3D_SHADER_MACRO,
    pinclude: *mut core::ffi::c_void,
    pentrypoint: PCSTR,
    ptarget: PCSTR,
    flags1: u32,
    flags2: u32,
    ppcode: *mut *mut core::ffi::c_void,
    pperrormsgs: *mut *mut core::ffi::c_void,
) -> windows_core::HRESULT;

#[derive(Debug)]
struct FxcLib {
    // `d3dcompile_fn` points into `_lib`, so `_lib` must be held for as long
    // as we want to keep compiling shaders with FXC.
    _lib: crate::dx12::DynLib,
    d3dcompile_fn: D3DCompileFn,
}

impl FxcLib {
    const PATH: &str = "d3dcompiler_47.dll";

    fn new_dynamic() -> Result<Self, GetContainerError> {
        unsafe {
            let lib = crate::dx12::DynLib::new(Self::PATH)
                .map_err(|e| GetContainerError::FailedToLoad(FxcLib::PATH, e))?;
            let d3dcompile_fn: D3DCompileFn = *lib.get::<D3DCompileFn>(c"D3DCompile".to_bytes())?;

            Ok(Self {
                _lib: lib,
                d3dcompile_fn,
            })
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn compile(
        &self,
        source: &str,
        source_name: Option<&CStr>,
        raw_ep: &str,
        full_stage: &str,
        compile_flags: u32,
        shader_data: &mut Option<ID3DBlob>,
        error: &mut Option<ID3DBlob>,
    ) -> Result<windows_core::Result<()>, crate::DeviceError> {
        unsafe {
            let raw_ep = alloc::ffi::CString::new(raw_ep).unwrap();
            let full_stage = alloc::ffi::CString::new(full_stage).unwrap();

            // If no name has been set, D3DCompile wants the null pointer.
            let source_name = source_name
                .map(|cstr| cstr.as_ptr().cast())
                .unwrap_or(core::ptr::null());

            let shader_data: *mut Option<ID3DBlob> = shader_data;
            let error: *mut Option<ID3DBlob> = error;

            {
                profiling::scope!("Fxc::D3DCompile");
                Ok((self.d3dcompile_fn)(
                    source.as_ptr().cast(),
                    source.len(),
                    PCSTR(source_name),
                    core::ptr::null(),
                    core::ptr::null_mut(),
                    PCSTR(raw_ep.as_ptr().cast()),
                    PCSTR(full_stage.as_ptr().cast()),
                    compile_flags,
                    0,
                    shader_data.cast(),
                    error.cast(),
                )
                .ok())
            }
        }
    }
}

fn compile_fxc(
    device: &super::Device,
    source: &str,
    source_name: Option<&CStr>,
    raw_ep: &str,
    stage_bit: wgt::ShaderStages,
    full_stage: &str,
    fxc: &FxcLib,
) -> Result<super::CompiledShader, crate::PipelineError> {
    profiling::scope!("compile_fxc");
    let mut compile_flags = Fxc::D3DCOMPILE_ENABLE_STRICTNESS;
    if device
        .shared
        .private_caps
        .instance_flags
        .contains(wgt::InstanceFlags::DEBUG)
    {
        compile_flags |= Fxc::D3DCOMPILE_DEBUG | Fxc::D3DCOMPILE_SKIP_OPTIMIZATION;
    }

    let mut shader_data = None;
    let mut error = None;
    let hr = fxc.compile(
        source,
        source_name,
        raw_ep,
        full_stage,
        compile_flags,
        &mut shader_data,
        &mut error,
    )?;

    match hr {
        Ok(()) => {
            let shader_data = shader_data.unwrap();
            Ok(super::CompiledShader::Fxc(shader_data))
        }
        Err(e) => {
            let mut full_msg = format!("FXC D3DCompile error ({e})");
            if let Some(error) = error {
                use core::fmt::Write as _;
                let message = unsafe {
                    core::slice::from_raw_parts(
                        error.GetBufferPointer().cast(),
                        error.GetBufferSize(),
                    )
                };
                let _ = write!(full_msg, ": {}", String::from_utf8_lossy(message));
            }
            Err(crate::PipelineError::Linkage(stage_bit, full_msg))
        }
    }
}

trait DxcObj: Interface {
    const CLSID: windows::core::GUID;
}
impl DxcObj for Dxc::IDxcCompiler3 {
    const CLSID: windows::core::GUID = Dxc::CLSID_DxcCompiler;
}
impl DxcObj for Dxc::IDxcUtils {
    const CLSID: windows::core::GUID = Dxc::CLSID_DxcUtils;
}
impl DxcObj for Dxc::IDxcValidator {
    const CLSID: windows::core::GUID = Dxc::CLSID_DxcValidator;
}

#[derive(Debug)]
struct DxcLib {
    lib: crate::dx12::DynLib,
}

impl DxcLib {
    fn new_dynamic(lib_path: PathBuf) -> Result<Self, libloading::Error> {
        unsafe { crate::dx12::DynLib::new(lib_path).map(|lib| Self { lib }) }
    }

    pub fn create_instance<T: DxcObj>(&self) -> Result<T, crate::DeviceError> {
        unsafe {
            type DxcCreateInstanceFn = unsafe extern "system" fn(
                rclsid: *const windows_core::GUID,
                riid: *const windows_core::GUID,
                ppv: *mut *mut core::ffi::c_void,
            )
                -> windows_core::HRESULT;

            let func: libloading::Symbol<DxcCreateInstanceFn> =
                self.lib.get(c"DxcCreateInstance".to_bytes())?;
            dxc_create_instance::<T>(|clsid, iid, ppv| func(clsid, iid, ppv))
        }
    }
}

/// Invokes the provided library function to create a DXC object.
unsafe fn dxc_create_instance<T: DxcObj>(
    f: impl Fn(
        *const windows_core::GUID,
        *const windows_core::GUID,
        *mut *mut core::ffi::c_void,
    ) -> windows_core::HRESULT,
) -> Result<T, crate::DeviceError> {
    let mut result__ = None;
    f(&T::CLSID, &T::IID, <*mut _>::cast(&mut result__))
        .ok()
        .into_device_result("DxcCreateInstance")?;
    result__.ok_or(crate::DeviceError::Unexpected)
}

/// Owned PCWSTR
#[allow(clippy::upper_case_acronyms)]
struct OPCWSTR {
    inner: Vec<u16>,
}

impl OPCWSTR {
    fn new(s: &str) -> Self {
        let mut inner: Vec<_> = s.encode_utf16().collect();
        inner.push(0);
        Self { inner }
    }

    fn ptr(&self) -> PCWSTR {
        PCWSTR(self.inner.as_ptr())
    }
}

fn get_output<T: Interface>(
    res: &Dxc::IDxcResult,
    kind: Dxc::DXC_OUT_KIND,
) -> Result<T, crate::DeviceError> {
    let mut result__: Option<T> = None;
    unsafe { res.GetOutput::<T>(kind, &mut None, <*mut _>::cast(&mut result__)) }
        .into_device_result("GetOutput")?;
    result__.ok_or(crate::DeviceError::Unexpected)
}

fn as_err_str(blob: &Dxc::IDxcBlobUtf8) -> Result<&str, crate::DeviceError> {
    let ptr = unsafe { blob.GetStringPointer() };
    let len = unsafe { blob.GetStringLength() };
    core::str::from_utf8(unsafe { core::slice::from_raw_parts(ptr.0, len) })
        .map_err(|_| crate::DeviceError::Unexpected)
}

/// The arguments DXC is given for one compile, in order. The DXC output cache keys on exactly
/// these (Ackee: split out of `compile_dxc` so the cache and the compile share them).
fn dxc_arguments(
    device: &crate::dx12::Device,
    source_name: Option<&CStr>,
    raw_ep: &str,
    full_stage: &str,
) -> Vec<String> {
    let mut arguments = Vec::with_capacity(13);

    if let Some(source_name) = source_name.and_then(|cstr| cstr.to_str().ok()) {
        arguments.push(String::from(source_name));
    }

    arguments.extend(
        [
            "-E",
            raw_ep,
            "-T",
            full_stage,
            "-HV",
            "2018", // Use HLSL 2018, Naga doesn't supported 2021 yet.
            "-no-warnings",
            "-Ges", // DXC_ARG_ENABLE_STRICTNESS
        ]
        .map(String::from),
    );

    if device
        .shared
        .private_caps
        .instance_flags
        .contains(wgt::InstanceFlags::DEBUG)
        && !device
            .shared
            .private_caps
            .workarounds
            .avoid_shader_debug_info
    {
        arguments.push(String::from("-Zi")); // DXC_ARG_DEBUG
        arguments.push(String::from("-Od")); // DXC_ARG_SKIP_OPTIMIZATIONS
    }

    if device
        .features
        .intersects(wgt::Features::SHADER_F16 | wgt::Features::SHADER_I16)
    {
        arguments.push(String::from("-enable-16bit-types"));
    }
    arguments
}

fn compile_dxc(
    source: &str,
    arguments: &[String],
    stage_bit: wgt::ShaderStages,
    compiler: &Dxc::IDxcCompiler3,
) -> Result<crate::dx12::CompiledShader, crate::PipelineError> {
    profiling::scope!("compile_dxc");

    let owned: Vec<OPCWSTR> = arguments
        .iter()
        .map(|argument| OPCWSTR::new(argument))
        .collect();
    let compile_args: Vec<PCWSTR> = owned.iter().map(OPCWSTR::ptr).collect();

    let buffer = Dxc::DxcBuffer {
        Ptr: source.as_ptr().cast(),
        Size: source.len(),
        Encoding: Dxc::DXC_CP_UTF8.0,
    };

    let compile_res: Dxc::IDxcResult =
        unsafe { compiler.Compile(&buffer, Some(&compile_args), None) }
            .into_device_result("Compile")?;

    drop(compile_args);
    drop(owned);

    let err_blob = get_output::<Dxc::IDxcBlobUtf8>(&compile_res, Dxc::DXC_OUT_ERRORS)?;

    let len = unsafe { err_blob.GetStringLength() };
    if len != 0 {
        let err = as_err_str(&err_blob)?;
        return Err(crate::PipelineError::Linkage(
            stage_bit,
            format!("DXC compile error: {err}"),
        ));
    }

    let blob = get_output::<Dxc::IDxcBlob>(&compile_res, Dxc::DXC_OUT_OBJECT)?;

    Ok(crate::dx12::CompiledShader::Dxc(blob))
}
