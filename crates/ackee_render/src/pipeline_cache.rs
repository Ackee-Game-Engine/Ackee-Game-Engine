//! Compiled pipelines kept on disk between runs (wgpu `PipelineCache`, Vulkan only).
//!
//! Applications choose a directory with [`set_pipeline_cache_directory`] before creating
//! renderers; without one nothing is cached. A renderer loads the file for its adapter and
//! driver when it starts (see `wgpu::util::pipeline_cache_key`), builds its pipelines through
//! the cache, and writes it back with [`crate::Renderer::save_pipeline_cache`] and when it is
//! dropped.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

static DIRECTORY: Mutex<Option<PathBuf>> = Mutex::new(None);

/// Where renderers created from now on keep their pipeline caches; `None` turns caching off.
pub fn set_pipeline_cache_directory(directory: Option<PathBuf>) {
    *DIRECTORY.lock().unwrap_or_else(|e| e.into_inner()) = directory;
}

/// The directory [`set_pipeline_cache_directory`] chose.
pub(crate) fn directory() -> Option<PathBuf> {
    DIRECTORY.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

pub(crate) struct PipelineCacheFile {
    pub cache: wgpu::PipelineCache,
    path: PathBuf,
    /// Whether the cache started from data saved earlier.
    pub loaded: bool,
}

impl PipelineCacheFile {
    /// The cache for this adapter, when the device supports pipeline caches and a directory is
    /// set.
    pub fn open(device: &wgpu::Device, adapter: &wgpu::AdapterInfo) -> Option<Self> {
        if !device.features().contains(wgpu::Features::PIPELINE_CACHE) {
            return None;
        }
        let directory = directory()?;
        let key = wgpu::util::pipeline_cache_key(adapter)?;
        let path = directory.join(key);
        let data = std::fs::read(&path).ok();
        // SAFETY: the data is either absent or what `PipelineCache::get_data` wrote for this
        // adapter's key; `fallback` makes wgpu start empty if the driver rejects it.
        let cache = unsafe {
            device.create_pipeline_cache(&wgpu::PipelineCacheDescriptor {
                label: Some("ackee pipeline cache"),
                data: data.as_deref(),
                fallback: true,
            })
        };
        Some(Self {
            cache,
            path,
            loaded: data.is_some(),
        })
    }

    /// Writes the cache's current contents (through a temporary file, so a crash can't leave
    /// half a cache).
    pub fn save(&self) -> std::io::Result<()> {
        let Some(data) = self.cache.get_data() else {
            return Ok(());
        };
        if let Some(parent) = self.path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let temporary = temporary_path(&self.path);
        std::fs::write(&temporary, data)?;
        std::fs::rename(&temporary, &self.path)
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

fn temporary_path(path: &Path) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_owned();
    name.push(".tmp");
    path.with_file_name(name)
}
