//! Light baking in the background. The editor bakes the scene document as it is, unsaved
//! edits included, and writes each light probe volume's file.

use std::path::PathBuf;
use std::sync::mpsc;

use ackee_engine::scene::format::SceneFile;

/// A bake running on another thread.
#[derive(Debug)]
pub struct BakeJob {
    receiver: mpsc::Receiver<Result<Vec<String>, String>>,
    result: Option<Result<Vec<String>, String>>,
}

impl BakeJob {
    /// Bakes `scene` (asset paths relative to `asset_root`) and writes the volumes.
    pub fn spawn(scene: SceneFile, asset_root: PathBuf) -> Self {
        let (sender, receiver) = mpsc::channel();
        std::thread::spawn(move || {
            let result = ackee_bake::bake_scene(&scene, &asset_root).and_then(|baked| {
                if baked.is_empty() {
                    return Err("the scene has no light probe volumes".into());
                }
                baked
                    .iter()
                    .map(|volume| {
                        volume.write()?;
                        let [x, y, z] = volume.data.counts;
                        Ok(format!(
                            "baked {}: {x}x{y}x{z} probes -> {}",
                            volume.name.as_deref().unwrap_or("light probes"),
                            volume.path.display()
                        ))
                    })
                    .collect()
            });
            let _ = sender.send(result);
        });
        Self {
            receiver,
            result: None,
        }
    }

    /// The outcome once the bake has finished: a line per written volume, or the error.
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
