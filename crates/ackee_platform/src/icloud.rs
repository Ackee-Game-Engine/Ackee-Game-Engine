//! One text in iCloud's key-value storage, which the player's devices share.
//!
//! The app needs the `ubiquity-kvstore` entitlement, which `ackee package --target ios` gives a
//! game with `[platform.icloud]`. Without it, or without an iCloud account, the storage is the
//! device's alone.

use std::ptr::NonNull;
use std::sync::Once;
use std::sync::atomic::{AtomicBool, Ordering};

use objc2_foundation::{
    NSNotification, NSNotificationCenter, NSString, NSUbiquitousKeyValueStore,
    NSUbiquitousKeyValueStoreDidChangeExternallyNotification,
};

const KEY: &str = "ackee.settings";

/// iCloud said another device's text came, and nobody has asked since.
static CHANGED: AtomicBool = AtomicBool::new(false);

/// Has iCloud say when another device's text comes ([`take_changed`]). An app that never asks is
/// not told, and goes on reading what it had.
fn watch() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let block = block2::RcBlock::new(|_: NonNull<NSNotification>| {
            CHANGED.store(true, Ordering::Relaxed);
        });
        // SAFETY: a constant of Foundation's, there since iOS 5.
        let name = unsafe { NSUbiquitousKeyValueStoreDidChangeExternallyNotification };
        // SAFETY: the block takes the notification the center gives it, may run on any thread
        // (it only sets an atomic), and no object or queue is named.
        let observer = unsafe {
            NSNotificationCenter::defaultCenter().addObserverForName_object_queue_usingBlock(
                Some(name),
                None,
                None,
                &block,
            )
        };
        // Watched for as long as the app runs.
        std::mem::forget(observer);
    });
}

/// Takes in what iCloud has for the app, and has it say when there is more. Whether the app may.
pub fn synchronize() -> bool {
    watch();
    NSUbiquitousKeyValueStore::defaultStore().synchronize()
}

/// Whether another device's text came since this was last asked.
pub fn take_changed() -> bool {
    CHANGED.swap(false, Ordering::Relaxed)
}

/// The text as iCloud last had it: [`synchronize`] first, or it is as old as the last one.
pub fn read() -> Option<String> {
    let text = NSUbiquitousKeyValueStore::defaultStore().stringForKey(&NSString::from_str(KEY));
    text.map(|text| text.to_string())
}

pub fn write(text: &str) {
    let (key, text) = (NSString::from_str(KEY), NSString::from_str(text));
    NSUbiquitousKeyValueStore::defaultStore().setString_forKey(Some(&text), &key);
    synchronize();
}
