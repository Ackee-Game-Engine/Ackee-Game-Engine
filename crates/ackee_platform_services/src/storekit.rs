//! The App Store on iOS (Phase 100A25), through a shim in the app around the game.
//!
//! StoreKit 2 is Swift's, and no store's SDK is the engine's. `ackee package --target ios`
//! writes `AckeeStore.swift` into the Xcode project of a game that sells (`[ios] purchases`),
//! and the app registers it here before the game starts ([`platform::ackee_ios_register_store`]).
//! The game calls it through [`StoreKit`]; what the App Store says comes back on a queue of the
//! system's through [`platform::ackee_ios_store_event`] and waits for the game to ask.

use crate::purchases::{
    Product, ProductKind, PurchaseEvent, PurchaseOutcome, StoreEvent, StoreEventKind,
};

/// The kinds of event the shim sends, in the order it numbers them.
const KINDS: [StoreEventKind; 9] = [
    StoreEventKind::Product,
    StoreEventKind::ProductsEnd,
    StoreEventKind::Purchased,
    StoreEventKind::Cancelled,
    StoreEventKind::Pending,
    StoreEventKind::Failed,
    StoreEventKind::Unavailable,
    StoreEventKind::Restored,
    StoreEventKind::RestoreEnd,
];

/// A kind as the shim and the ABI number it.
pub fn kind_number(kind: StoreEventKind) -> u32 {
    KINDS.iter().position(|k| *k == kind).unwrap_or(0) as u32
}

/// A product's kind as the shim and the ABI number it.
pub fn product_kind_number(kind: ProductKind) -> u32 {
    match kind {
        ProductKind::NonConsumable => 0,
        ProductKind::Consumable => 1,
        ProductKind::Subscription => 2,
    }
}

/// Lists that arrive an entry at a time, gathered until they end.
#[derive(Debug, Default)]
pub struct Gathered {
    products: Vec<Product>,
    restored: Vec<String>,
}

impl Gathered {
    /// What an event from the shim comes to, if it completes anything.
    pub fn add(&mut self, event: StoreEvent) -> Option<PurchaseEvent> {
        let StoreEvent {
            kind,
            product_kind,
            product,
            title,
            price,
            transaction,
        } = event;
        Some(PurchaseEvent::Outcome(match kind {
            StoreEventKind::Product => {
                self.products.push(Product {
                    id: product,
                    kind: product_kind,
                    title,
                    price,
                });
                return None;
            }
            StoreEventKind::Restored => {
                self.restored.push(product);
                return None;
            }
            StoreEventKind::ProductsEnd => {
                return Some(PurchaseEvent::Products(std::mem::take(&mut self.products)));
            }
            StoreEventKind::RestoreEnd => {
                return Some(PurchaseEvent::Restored(std::mem::take(&mut self.restored)));
            }
            StoreEventKind::Purchased => PurchaseOutcome::Purchased {
                product,
                transaction,
            },
            StoreEventKind::Cancelled => PurchaseOutcome::Cancelled { product },
            StoreEventKind::Pending => PurchaseOutcome::Pending { product },
            StoreEventKind::Failed => PurchaseOutcome::Failed {
                product,
                reason: title,
            },
            StoreEventKind::Unavailable => PurchaseOutcome::Unavailable { product },
        }))
    }
}

#[cfg(target_os = "ios")]
pub use platform::StoreKit;

#[cfg(target_os = "ios")]
#[expect(
    unsafe_code,
    reason = "the app's store shim is reached through C functions it registers, and hands texts \
              over as C strings (scripts/unsafe-allow.toml)"
)]
mod platform {
    use std::collections::VecDeque;
    use std::ffi::{CStr, CString, c_char};
    use std::sync::{Mutex, OnceLock};

    use super::{Gathered, KINDS};
    use crate::purchases::{ProductKind, PurchaseEvent, Purchases, StoreEvent};

    type TextFn = extern "C" fn(*const c_char);

    #[derive(Debug, Clone, Copy)]
    struct Calls {
        /// Product ids, one a line.
        products: TextFn,
        buy: TextFn,
        restore: extern "C" fn(),
        finish: TextFn,
    }

    static CALLS: OnceLock<Calls> = OnceLock::new();
    static EVENTS: Mutex<VecDeque<StoreEvent>> = Mutex::new(VecDeque::new());

    /// Called by the app before the game starts, with its store shim's functions.
    #[unsafe(no_mangle)]
    pub extern "C" fn ackee_ios_register_store(
        products: TextFn,
        buy: TextFn,
        restore: extern "C" fn(),
        finish: TextFn,
    ) {
        let _ = CALLS.set(Calls {
            products,
            buy,
            restore,
            finish,
        });
    }

    /// Called by the shim, on any thread, with what the App Store said.
    #[unsafe(no_mangle)]
    pub extern "C" fn ackee_ios_store_event(
        kind: u32,
        product_kind: u32,
        product: *const c_char,
        title: *const c_char,
        price: *const c_char,
        transaction: *const c_char,
    ) {
        let Some(&kind) = KINDS.get(kind as usize) else {
            return;
        };
        let event = StoreEvent {
            product_kind: match product_kind {
                1 => ProductKind::Consumable,
                2 => ProductKind::Subscription,
                _ => ProductKind::NonConsumable,
            },
            title: text(title),
            price: text(price),
            transaction: text(transaction),
            ..StoreEvent::new(kind, text(product))
        };
        EVENTS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push_back(event);
    }

    fn text(utf8: *const c_char) -> String {
        if utf8.is_null() {
            return String::new();
        }
        // SAFETY: the shim passes a Swift string's C string, NUL-terminated and alive until the
        // call returns, which this copy does not outlast.
        unsafe { CStr::from_ptr(utf8) }
            .to_string_lossy()
            .into_owned()
    }

    /// The App Store.
    #[derive(Debug)]
    pub struct StoreKit {
        calls: Calls,
        gathered: Gathered,
    }

    impl StoreKit {
        /// The store, in an app whose shim registered one.
        pub fn registered() -> Option<Self> {
            CALLS.get().map(|&calls| Self {
                calls,
                gathered: Gathered::default(),
            })
        }
    }

    fn with_text(call: TextFn, text: &str) {
        // A NUL is in no product's id and no transaction's.
        if let Ok(text) = CString::new(text) {
            call(text.as_ptr());
        }
    }

    impl Purchases for StoreKit {
        fn name(&self) -> &'static str {
            "storekit"
        }

        fn request_products(&mut self, ids: &[&str]) {
            with_text(self.calls.products, &ids.join("\n"));
        }

        fn purchase(&mut self, product: &str) {
            with_text(self.calls.buy, product);
        }

        fn restore(&mut self) {
            (self.calls.restore)();
        }

        fn finish(&mut self, transaction: &str) {
            with_text(self.calls.finish, transaction);
        }

        fn poll(&mut self) -> Option<PurchaseEvent> {
            loop {
                let event = EVENTS
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .pop_front()?;
                if let Some(event) = self.gathered.add(event) {
                    return Some(event);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_shims_events_come_to_what_a_store_says() {
        let mut gathered = Gathered::default();
        let product = StoreEvent {
            title: "Remove ads".into(),
            price: "$2.99".into(),
            ..StoreEvent::new(StoreEventKind::Product, "remove_ads")
        };
        assert_eq!(gathered.add(product), None, "a list until it ends");
        let Some(PurchaseEvent::Products(products)) =
            gathered.add(StoreEvent::new(StoreEventKind::ProductsEnd, ""))
        else {
            panic!()
        };
        assert_eq!(products[0].price, "$2.99");
        let failed = StoreEvent {
            title: "declined".into(),
            ..StoreEvent::new(StoreEventKind::Failed, "coins")
        };
        assert_eq!(
            gathered.add(failed),
            Some(PurchaseEvent::Outcome(PurchaseOutcome::Failed {
                product: "coins".into(),
                reason: "declined".into()
            }))
        );
        // The numbers are the ABI's and the shim's, so they never move.
        assert_eq!(kind_number(StoreEventKind::Product), 0);
        assert_eq!(kind_number(StoreEventKind::RestoreEnd), 8);
        assert_eq!(product_kind_number(ProductKind::Subscription), 2);
    }
}
