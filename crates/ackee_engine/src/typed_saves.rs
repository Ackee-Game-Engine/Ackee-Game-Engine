//! Typed saves in the engine (Phase 87e): records written on a worker and carried to the
//! store's cloud storage.
//!
//! The format is `ackee_scene::save_records`: a typed structure (a [`SaveRecord`]) or a record
//! of a data [`RecordSchema`], with its kind and version, migrated as it is read. Here:
//!
//! - **Written on a worker.** [`save_record`] turns the record into its text on the calling
//!   thread — a copy of the game's state as it is that tick — and hands the text to a worker
//!   thread, which writes it as a Phase 39a slot is written (beside itself, flushed, renamed,
//!   the old one kept as `.bak`, read back). The frame does not wait for the disk. The bytes
//!   are the ones [`save_record_now`] writes inline.
//! - **Carried to the cloud.** Once a frame ([`update_typed_saves`]) the writes the worker has
//!   finished are collected, and each one is written to the store's cloud storage as
//!   `saves/<file>` through Phase 44's services, as scene saves are; a record another machine
//!   saved is fetched into the save directory when the services are installed, with the scene
//!   saves.
//! - [`load_record`] reads a record from the save directory, migrated to the version the code
//!   knows, falling back to its `.bak`.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::mpsc::{Receiver, Sender, channel};

use ackee_ecs::World;
pub use ackee_scene::save_records::{
    RecordError, RecordSchema, SaveRecord, decode, encode, record_path,
};

/// A write the worker finished.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SaveDone {
    pub ticket: u64,
    pub path: PathBuf,
    pub result: Result<(), String>,
}

struct Job {
    ticket: u64,
    path: PathBuf,
    text: String,
}

/// The worker that writes records, and what it has finished.
pub struct SaveWorker {
    jobs: Option<Sender<Job>>,
    /// Behind a lock so the worker can be a resource, which is shared between threads.
    done: Mutex<Receiver<SaveDone>>,
    thread: Option<std::thread::JoinHandle<()>>,
    next_ticket: u64,
    /// Tickets handed out and not yet collected.
    pending: Vec<u64>,
    /// Writes collected, oldest first, for gameplay and tests to read.
    pub finished: Vec<SaveDone>,
}

impl std::fmt::Debug for SaveWorker {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SaveWorker")
            .field("pending", &self.pending)
            .field("finished", &self.finished)
            .finish()
    }
}

impl Default for SaveWorker {
    fn default() -> Self {
        Self::new()
    }
}

impl SaveWorker {
    pub fn new() -> Self {
        let (jobs, inbox) = channel::<Job>();
        let (outbox, done) = channel();
        let thread = std::thread::Builder::new()
            .name("ackee save worker".into())
            .spawn(move || {
                for job in inbox {
                    let result = ackee_scene::save_records::write_text(&job.path, &job.text)
                        .map_err(|e| e.to_string());
                    if outbox
                        .send(SaveDone {
                            ticket: job.ticket,
                            path: job.path,
                            result,
                        })
                        .is_err()
                    {
                        break;
                    }
                }
            })
            .ok();
        Self {
            jobs: Some(jobs),
            done: Mutex::new(done),
            thread,
            next_ticket: 1,
            pending: Vec::new(),
            finished: Vec::new(),
        }
    }

    /// Hands a record's text to the worker; its ticket. Without a worker thread (one could not
    /// be started) it is written now.
    pub fn write(&mut self, path: PathBuf, text: String) -> u64 {
        let ticket = self.next_ticket;
        self.next_ticket += 1;
        self.pending.push(ticket);
        let job = Job { ticket, path, text };
        let sent = match &self.jobs {
            Some(jobs) if self.thread.is_some() => jobs.send(job).map_err(|e| e.0),
            _ => Err(job),
        };
        if let Err(job) = sent {
            let result = ackee_scene::save_records::write_text(&job.path, &job.text)
                .map_err(|e| e.to_string());
            self.pending.retain(|t| *t != ticket);
            self.finished.push(SaveDone {
                ticket,
                path: job.path,
                result,
            });
        }
        ticket
    }

    /// The writes finished since the last call, in the order they were asked for.
    pub fn collect(&mut self) -> Vec<SaveDone> {
        let mut done: Vec<SaveDone> = self
            .done
            .get_mut()
            .unwrap_or_else(|e| e.into_inner())
            .try_iter()
            .collect();
        done.sort_by_key(|d| d.ticket);
        self.settle(&done);
        done
    }

    /// Waits for every write asked for so far: what quitting, and a test, does.
    pub fn flush(&mut self) -> Vec<SaveDone> {
        let mut done = Vec::new();
        let inbox = self.done.get_mut().unwrap_or_else(|e| e.into_inner());
        while !self.pending.is_empty() {
            match inbox.recv() {
                Ok(d) => {
                    self.pending.retain(|t| *t != d.ticket);
                    done.push(d);
                }
                Err(_) => break,
            }
        }
        done.extend(inbox.try_iter());
        done.sort_by_key(|d| d.ticket);
        self.settle(&done);
        done
    }

    fn settle(&mut self, done: &[SaveDone]) {
        for d in done {
            self.pending.retain(|t| *t != d.ticket);
            if let Err(error) = &d.result {
                ackee_core::log::error!(save = %d.path.display(), %error, "a save record was not written");
            }
        }
        self.finished.extend(done.iter().cloned());
    }

    /// Whether writes are still on the worker.
    pub fn busy(&self) -> bool {
        !self.pending.is_empty()
    }
}

impl Drop for SaveWorker {
    fn drop(&mut self) {
        // Closing the channel ends the worker once it has written what it was given.
        self.jobs = None;
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn save_dir(world: &World) -> PathBuf {
    world
        .resource::<crate::game::GameAssets>()
        .map(|a| a.save_dir.clone())
        .unwrap_or_else(|| PathBuf::from("saves"))
}

fn worker(world: &mut World) -> &mut SaveWorker {
    if world.resource::<SaveWorker>().is_none() {
        world.insert_resource(SaveWorker::new());
    }
    world.resource_mut::<SaveWorker>().expect("inserted above")
}

/// Saves a record to the slot `slot` in the save directory, on the worker: its ticket. The
/// record is copied as it is now.
pub fn save_record<T: SaveRecord>(
    world: &mut World,
    slot: &str,
    record: &T,
) -> Result<u64, RecordError> {
    let text = encode(record)?;
    let path = record_path(&save_dir(world), slot);
    Ok(worker(world).write(path, text))
}

/// Saves a record of a schema (a value checked against it) on the worker: its ticket.
pub fn save_schema_record(
    world: &mut World,
    schema: &RecordSchema,
    slot: &str,
    value: &ron::Value,
) -> Result<u64, RecordError> {
    let text = schema.encode(value)?;
    let path = record_path(&save_dir(world), slot);
    Ok(worker(world).write(path, text))
}

/// Saves a record inline, on the calling thread, and to the cloud: what [`save_record`] does,
/// waited for.
pub fn save_record_now<T: SaveRecord>(
    world: &mut World,
    slot: &str,
    record: &T,
) -> Result<PathBuf, RecordError> {
    let text = encode(record)?;
    let path = record_path(&save_dir(world), slot);
    ackee_scene::save_records::write_text(&path, &text)?;
    crate::platform_services::upload_save(world, &path);
    Ok(path)
}

/// Reads the record in `slot`, migrated: the record and the version it was written at.
pub fn load_record<T: SaveRecord>(world: &World, slot: &str) -> Result<(T, u32), RecordError> {
    ackee_scene::save_records::load(&record_path(&save_dir(world), slot))
}

/// Reads a schema's record in `slot`, migrated and checked.
pub fn load_schema_record(
    world: &World,
    schema: &RecordSchema,
    slot: &str,
) -> Result<(ron::Value, u32), RecordError> {
    let path = record_path(&save_dir(world), slot);
    let text = std::fs::read_to_string(&path)
        .or_else(|_| std::fs::read_to_string(ackee_scene::save_slot::backup_path(&path)))
        .map_err(|e| RecordError::Io(format!("{}: {e}", path.display())))?;
    schema.decode(&text)
}

/// Collects the writes the worker finished and carries each written record to the cloud. A
/// system, once a frame.
pub fn update_typed_saves(world: &mut World) {
    let Some(worker) = world.resource_mut::<SaveWorker>() else {
        return;
    };
    let done = worker.collect();
    upload(world, &done);
}

/// Waits for every record on the worker and carries them to the cloud.
pub fn flush_typed_saves(world: &mut World) -> Vec<SaveDone> {
    let Some(worker) = world.resource_mut::<SaveWorker>() else {
        return Vec::new();
    };
    let done = worker.flush();
    upload(world, &done);
    done
}

fn upload(world: &mut World, done: &[SaveDone]) {
    for d in done {
        if d.result.is_ok() {
            crate::platform_services::upload_save(world, &d.path);
        }
    }
}

/// Whether a path is a record file, by its name.
pub fn is_record_file(path: &Path) -> bool {
    path.file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.ends_with(ackee_scene::save_records::RECORD_SUFFIX))
}
