//! One text in iCloud's key-value storage, which the player's devices share.
//!
//! The app needs the `ubiquity-kvstore` entitlement, which `ackee package --target ios` gives a
//! game with `[platform.icloud]`. Without it, or without an iCloud account, the storage is the
//! device's alone.

use objc2::msg_send;
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject, Bool};
use objc2_foundation::NSString;

const KEY: &str = "ackee.settings";

fn store() -> Option<Retained<AnyObject>> {
    let class = AnyClass::get(c"NSUbiquitousKeyValueStore")?;
    // SAFETY: a class method taking nothing and returning the shared store, or nil.
    unsafe { msg_send![class, defaultStore] }
}

/// Asks iCloud for what it has. Whether the app may.
pub fn synchronize() -> bool {
    store().is_some_and(|store| {
        // SAFETY: takes nothing and returns a BOOL.
        let asked: Bool = unsafe { msg_send![&*store, synchronize] };
        asked.as_bool()
    })
}

pub fn read() -> Option<String> {
    let store = store()?;
    let key = NSString::from_str(KEY);
    // SAFETY: takes a string and returns a string, or nil where there is none of that name.
    let text: Option<Retained<NSString>> = unsafe { msg_send![&*store, stringForKey: &*key] };
    text.map(|text| text.to_string())
}

pub fn write(text: &str) {
    let Some(store) = store() else {
        return;
    };
    let (key, text) = (NSString::from_str(KEY), NSString::from_str(text));
    // SAFETY: takes two strings, which the store copies, and returns nothing.
    let () = unsafe { msg_send![&*store, setString: &*text, forKey: &*key] };
    synchronize();
}
