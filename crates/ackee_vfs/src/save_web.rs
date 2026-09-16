//! Saves in the browser: an [`IndexedDbSaveStore`] backed by IndexedDB.
//!
//! IndexedDB is asynchronous and the save API is not: gameplay code calls "save" in the middle
//! of a frame and expects it to have happened. So the store keeps every slot in memory and
//! treats the database as the copy that outlives the tab:
//!
//! - [`IndexedDbSaveStore::open`] reads the whole store once, before the game starts. Saves are
//!   scene files -- kilobytes -- so holding them costs nothing.
//! - A write updates memory (visible to the next read immediately) and starts a database write
//!   that finishes on a later turn of the event loop.
//! - A failed write is logged and counted, since nothing is waiting to be told. [`pending`]
//!   and [`failures`] let a game show "saving..." or warn that saves are not sticking, which
//!   happens in private windows and when the user has blocked site data.
//!
//! localStorage would have been simpler, but its quota is a few megabytes for the whole origin
//! and it is synchronous on the main thread; IndexedDB is what browsers offer for game saves.

use std::collections::BTreeMap;
use std::io;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

use crate::save::SaveStore;

/// The object store inside the database. One database per game, one store inside it.
const STORE: &str = "saves";

/// Saves kept in IndexedDB, mirrored in memory so reads and writes don't have to wait.
#[derive(Debug)]
pub struct IndexedDbSaveStore {
    /// The database name, `ackee-saves-<game>`.
    database: String,
    slots: Mutex<BTreeMap<String, Vec<u8>>>,
    pending: Arc<AtomicU32>,
    failures: Arc<AtomicU32>,
}

impl IndexedDbSaveStore {
    /// Writes that have not reached the database yet.
    pub fn pending(&self) -> u32 {
        self.pending.load(Ordering::Relaxed)
    }

    /// Writes that failed. Anything above zero means saves are not surviving this tab.
    pub fn failures(&self) -> u32 {
        self.failures.load(Ordering::Relaxed)
    }

    pub fn database(&self) -> &str {
        &self.database
    }

    fn slots(&self) -> std::sync::MutexGuard<'_, BTreeMap<String, Vec<u8>>> {
        self.slots.lock().unwrap_or_else(|e| e.into_inner())
    }
}

impl SaveStore for IndexedDbSaveStore {
    fn read(&self, slot: &str) -> io::Result<Vec<u8>> {
        self.slots()
            .get(slot)
            .cloned()
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, slot.to_owned()))
    }

    fn write(&self, slot: &str, bytes: &[u8]) -> io::Result<()> {
        self.slots().insert(slot.to_owned(), bytes.to_vec());
        self.store(slot, Some(bytes.to_vec()));
        Ok(())
    }

    fn remove(&self, slot: &str) -> io::Result<()> {
        self.slots().remove(slot);
        self.store(slot, None);
        Ok(())
    }

    fn slots(&self) -> io::Result<Vec<String>> {
        Ok(self.slots().keys().cloned().collect())
    }
}

#[cfg(target_arch = "wasm32")]
mod imp {
    use super::*;
    use wasm_bindgen::JsCast;
    use wasm_bindgen::prelude::Closure;

    impl IndexedDbSaveStore {
        /// Opens (or creates) the database for `game` and reads every slot it holds.
        ///
        /// A browser that refuses IndexedDB -- a private window, blocked site data -- gives an
        /// error here; the caller can fall back to a `MemorySaveStore` so the game still runs
        /// and saves last as long as the tab does.
        pub async fn open(game: &str) -> Result<Self, String> {
            let database = format!("ackee-saves-{game}");
            let db = open_database(&database).await?;
            let slots = read_all(&db).await?;
            Ok(Self {
                database,
                slots: Mutex::new(slots),
                pending: Arc::new(AtomicU32::new(0)),
                failures: Arc::new(AtomicU32::new(0)),
            })
        }

        /// Starts a database write for one slot (`None` removes it) and returns without waiting.
        pub(super) fn store(&self, slot: &str, bytes: Option<Vec<u8>>) {
            self.pending.fetch_add(1, Ordering::Relaxed);
            let database = self.database.clone();
            let slot = slot.to_owned();
            let pending = Arc::clone(&self.pending);
            let failures = Arc::clone(&self.failures);
            wasm_bindgen_futures::spawn_local(async move {
                let result = write_one(&database, &slot, bytes).await;
                pending.fetch_sub(1, Ordering::Relaxed);
                if let Err(error) = result {
                    failures.fetch_add(1, Ordering::Relaxed);
                    ackee_core::log::error!(%error, slot = %slot, "storing the save failed");
                }
            });
        }
    }

    /// Awaits an `IDBRequest`, giving back its result.
    async fn request(request: web_sys::IdbRequest) -> Result<wasm_bindgen::JsValue, String> {
        let (sender, receiver) = futures_channel::oneshot::channel();
        let sender = std::cell::RefCell::new(Some(sender));
        let finish = {
            let request = request.clone();
            move |ok: bool| {
                if let Some(sender) = sender.borrow_mut().take() {
                    let _ = sender.send(if ok {
                        Ok(request.result().unwrap_or(wasm_bindgen::JsValue::UNDEFINED))
                    } else {
                        Err(request
                            .error()
                            .ok()
                            .flatten()
                            .map_or_else(|| "the request failed".to_string(), |e| e.message()))
                    });
                }
            }
        };
        let finish = Arc::new(finish);
        let on_success = {
            let finish = Arc::clone(&finish);
            Closure::<dyn FnMut()>::new(move || finish(true))
        };
        let on_error = Closure::<dyn FnMut()>::new(move || finish(false));
        request.set_onsuccess(Some(on_success.as_ref().unchecked_ref()));
        request.set_onerror(Some(on_error.as_ref().unchecked_ref()));
        let result = receiver
            .await
            .map_err(|_| "the request was dropped".to_string())?;
        // The closures must outlive the request.
        drop(on_success);
        drop(on_error);
        result
    }

    /// Opens the database, creating the object store on first use or an upgrade.
    async fn open_database(name: &str) -> Result<web_sys::IdbDatabase, String> {
        let factory = web_sys::window()
            .ok_or("no window")?
            .indexed_db()
            .map_err(|_| "IndexedDB is not available".to_string())?
            .ok_or("IndexedDB is not available (blocked site data?)")?;
        let open = factory
            .open_with_u32(name, 1)
            .map_err(|_| format!("cannot open the database `{name}`"))?;
        let on_upgrade = Closure::<dyn FnMut(web_sys::IdbVersionChangeEvent)>::new(
            move |event: web_sys::IdbVersionChangeEvent| {
                let Some(target) = event.target() else { return };
                let Ok(request) = target.dyn_into::<web_sys::IdbOpenDbRequest>() else {
                    return;
                };
                let Ok(db) = request
                    .result()
                    .and_then(|db| db.dyn_into::<web_sys::IdbDatabase>())
                else {
                    return;
                };
                if !db.object_store_names().contains(STORE) {
                    let _ = db.create_object_store(STORE);
                }
            },
        );
        open.set_onupgradeneeded(Some(on_upgrade.as_ref().unchecked_ref()));
        let result = request(open.clone().unchecked_into()).await;
        drop(on_upgrade);
        result?
            .dyn_into::<web_sys::IdbDatabase>()
            .map_err(|_| format!("`{name}` did not open as a database"))
    }

    /// Reads every slot in the store.
    async fn read_all(db: &web_sys::IdbDatabase) -> Result<BTreeMap<String, Vec<u8>>, String> {
        let transaction = db
            .transaction_with_str(STORE)
            .map_err(|_| "cannot read the saves".to_string())?;
        let store = transaction
            .object_store(STORE)
            .map_err(|_| "cannot read the saves".to_string())?;
        let keys = request(
            store
                .get_all_keys()
                .map_err(|_| "cannot list the saves".to_string())?,
        )
        .await?;
        let values = request(
            store
                .get_all()
                .map_err(|_| "cannot read the saves".to_string())?,
        )
        .await?;
        let keys = js_sys::Array::from(&keys);
        let values = js_sys::Array::from(&values);
        let mut slots = BTreeMap::new();
        for index in 0..keys.length().min(values.length()) {
            let Some(key) = keys.get(index).as_string() else {
                continue;
            };
            let value = js_sys::Uint8Array::new(&values.get(index)).to_vec();
            slots.insert(key, value);
        }
        Ok(slots)
    }

    /// Writes or removes one slot, in its own transaction.
    ///
    /// The database is opened again for each write rather than kept: a `SaveStore` is shared as
    /// `Arc<dyn SaveStore>` and so must be `Send + Sync`, which an `IdbDatabase` is not. Opening
    /// an already-open database is cheap, and saves happen at human speed.
    async fn write_one(database: &str, slot: &str, bytes: Option<Vec<u8>>) -> Result<(), String> {
        let db = open_database(database).await?;
        let transaction = db
            .transaction_with_str_and_mode(STORE, web_sys::IdbTransactionMode::Readwrite)
            .map_err(|_| "cannot write the saves".to_string())?;
        let store = transaction
            .object_store(STORE)
            .map_err(|_| "cannot write the saves".to_string())?;
        let result = match bytes {
            Some(bytes) => {
                let array = js_sys::Uint8Array::from(bytes.as_slice());
                store.put_with_key(&array, &slot.into())
            }
            None => store.delete(&slot.into()),
        };
        request(result.map_err(|_| "cannot write the save".to_string())?).await?;
        Ok(())
    }
}
