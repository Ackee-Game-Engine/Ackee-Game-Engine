//! Light baking in the background. The editor bakes the scene document as it is, unsaved
//! edits included, and writes each light probe volume's file.
//!
//! It bakes on the CPU unless asked for the GPU ([`BakeDevice::Gpu`], the bake panel's "on
//! the GPU" box). A GPU that cannot be had is no reason not to bake: the job says why in its
//! first line and bakes on the CPU instead.

use std::path::PathBuf;
use std::sync::mpsc;

pub use ackee_bake::BakeDevice;
use ackee_engine::scene::format::SceneFile;

/// A bake running on another thread.
#[derive(Debug)]
pub struct BakeJob {
    receiver: mpsc::Receiver<Result<Vec<String>, String>>,
    result: Option<Result<Vec<String>, String>>,
}

impl BakeJob {
    /// Bakes `scene` (asset paths relative to `asset_root`) on the CPU and writes the volumes.
    pub fn spawn(scene: SceneFile, asset_root: PathBuf) -> Self {
        Self::spawn_on(scene, asset_root, BakeDevice::Cpu)
    }

    /// [`Self::spawn`] on `device`, falling back to the CPU (and saying so) where the GPU
    /// cannot be opened. The lines are one per written volume, then the time it all took.
    pub fn spawn_on(scene: SceneFile, asset_root: PathBuf, device: BakeDevice) -> Self {
        let (sender, receiver) = mpsc::channel();
        std::thread::spawn(move || {
            let started = std::time::Instant::now();
            let (mut baker, fallback) = ackee_bake::Baker::new_or_cpu(device);
            let mut lines = Vec::new();
            if let Some(reason) = fallback {
                lines.push(format!("no GPU to bake on, so baking on the CPU: {reason}"));
            }
            let result = baker.bake_scene(&scene, &asset_root).and_then(|baked| {
                if baked.is_empty() {
                    return Err("the scene has no light probe volumes".into());
                }
                for volume in &baked {
                    volume.write()?;
                    let [x, y, z] = volume.data.counts;
                    let at = volume
                        .hour
                        .map(|hour| format!(" at {}", ackee_bake::format_hour(hour)))
                        .unwrap_or_default();
                    lines.push(format!(
                        "baked {}{at}: {x}x{y}x{z} probes -> {}",
                        volume.name.as_deref().unwrap_or("light probes"),
                        volume.path.display()
                    ));
                }
                let probes: usize = baked.iter().map(|volume| volume.data.probes.len()).sum();
                let traced = baker.traced().as_secs_f64();
                lines.push(format!(
                    "baked {probes} probes on the {} in {:.0} ms: {:.0} ms tracing ({} \
                     probes/s)",
                    baker.description(),
                    started.elapsed().as_secs_f64() * 1000.0,
                    traced * 1000.0,
                    ackee_bake::format_rate(probes as f64 / traced.max(1e-9))
                ));
                Ok(std::mem::take(&mut lines))
            });
            let _ = sender.send(result);
        });
        Self {
            receiver,
            result: None,
        }
    }

    /// The outcome once the bake has finished: a line per written volume and one for the
    /// time it took (after a line saying why, if the GPU was asked for and not there), or the
    /// error.
    pub fn poll(&mut self) -> Option<&Result<Vec<String>, String>> {
        if self.result.is_none() {
            match self.receiver.try_recv() {
                Ok(result) => self.result = Some(result),
                Err(mpsc::TryRecvError::Empty) => {}
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.result = Some(Err("the bake stopped unexpectedly".into()));
                }
            }
        }
        self.result.as_ref()
    }

    /// Waits for the bake to finish.
    pub fn wait(mut self) -> Result<Vec<String>, String> {
        if self.result.is_none() {
            self.result = Some(
                self.receiver
                    .recv()
                    .unwrap_or_else(|_| Err("the bake stopped unexpectedly".into())),
            );
        }
        self.result.expect("set above")
    }
}
