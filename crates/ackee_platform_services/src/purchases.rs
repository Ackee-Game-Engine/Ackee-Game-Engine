//! In-app purchases (Phase 100A25): one trait whichever store sells them, so no store's SDK
//! is in the engine's core.
//!
//! # Backends
//!
//! - [`NullPurchases`]: no store (desktop, a test, a build without a store's shim). No product
//!   is for sale, a purchase answers [`PurchaseOutcome::Unavailable`], a restore finds nothing.
//! - [`TestStore`]: a store in memory with a catalogue of its own, whose next purchase can be
//!   made to succeed, be cancelled or fail. Desktop runs and the tests of a game's purchase
//!   flow use it; it records every call, in order.
//! - StoreKit 2 on iOS and macOS and Google Play Billing on Android are shims loaded at run
//!   time beside the player (as `ackee_steam` is), written with the stores' own SDKs outside
//!   this repository; Play Billing is Phase 100B13.
//!
//! A purchase is asynchronous on every real store: the game asks, the store's sheet comes
//! up, and the answer comes back frames later. So [`Purchases::purchase`] only asks, and the
//! outcome arrives through [`Purchases::poll`], as the null and test backends do too, the
//! next time it is polled.

use std::collections::{BTreeSet, VecDeque};
use std::fmt::Debug;

/// What a product is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProductKind {
    /// Bought once and kept: restored on a new device.
    NonConsumable,
    /// Used up (coins): bought again and again, never restored.
    Consumable,
    /// Renews until cancelled.
    Subscription,
}

/// A product the store sells, in the player's currency.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Product {
    pub id: String,
    pub kind: ProductKind,
    pub title: String,
    /// The price as the store formats it for the player ("$4.99", "4,99 €").
    pub price: String,
}

/// How a purchase ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PurchaseOutcome {
    /// Bought: the game grants it, and must call [`Purchases::finish`] once it has.
    Purchased {
        product: String,
        transaction: String,
    },
    /// The player closed the store's sheet.
    Cancelled { product: String },
    /// Waiting on a parent's approval ("Ask to Buy") or a payment: it may come later.
    Pending { product: String },
    /// The store refused it, with its reason.
    Failed { product: String, reason: String },
    /// There is no store, or it does not sell this.
    Unavailable { product: String },
}

/// What [`Purchases::poll`] hands the game.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PurchaseEvent {
    Products(Vec<Product>),
    Outcome(PurchaseOutcome),
    /// What the player owns, after [`Purchases::restore`]: non-consumables and live
    /// subscriptions.
    Restored(Vec<String>),
}

/// A store that sells in-app purchases.
pub trait Purchases: Send + Sync + Debug {
    /// The backend's name, for logs and the run's record.
    fn name(&self) -> &'static str;
    /// Asks for these products' details; a [`PurchaseEvent::Products`] answers.
    fn request_products(&mut self, ids: &[&str]);
    /// Starts a purchase; a [`PurchaseEvent::Outcome`] answers.
    fn purchase(&mut self, product: &str);
    /// Asks what the player owns; a [`PurchaseEvent::Restored`] answers.
    fn restore(&mut self);
    /// Tells the store a purchase was granted. Until then a store hands it back on every start,
    /// so a crash between paying and granting loses nothing.
    fn finish(&mut self, transaction: &str);
    /// The next answer, if one has come.
    fn poll(&mut self) -> Option<PurchaseEvent>;
}

/// No store.
#[derive(Debug, Default)]
pub struct NullPurchases {
    events: VecDeque<PurchaseEvent>,
}

impl Purchases for NullPurchases {
    fn name(&self) -> &'static str {
        "null"
    }

    fn request_products(&mut self, _ids: &[&str]) {
        self.events.push_back(PurchaseEvent::Products(Vec::new()));
    }

    fn purchase(&mut self, product: &str) {
        self.events
            .push_back(PurchaseEvent::Outcome(PurchaseOutcome::Unavailable {
                product: product.to_owned(),
            }));
    }

    fn restore(&mut self) {
        self.events.push_back(PurchaseEvent::Restored(Vec::new()));
    }

    fn finish(&mut self, _transaction: &str) {}

    fn poll(&mut self) -> Option<PurchaseEvent> {
        self.events.pop_front()
    }
}

/// What the [`TestStore`]'s next purchase does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NextPurchase {
    Succeed,
    Cancel,
    Pend,
    Fail(String),
}

/// A store in memory.
#[derive(Debug)]
pub struct TestStore {
    catalogue: Vec<Product>,
    owned: BTreeSet<String>,
    /// Purchased and not yet finished.
    unfinished: BTreeSet<String>,
    next: NextPurchase,
    transactions: u64,
    events: VecDeque<PurchaseEvent>,
    /// Every call, in order.
    pub calls: Vec<String>,
}

impl TestStore {
    pub fn new(catalogue: Vec<Product>) -> Self {
        Self {
            catalogue,
            owned: BTreeSet::new(),
            unfinished: BTreeSet::new(),
            next: NextPurchase::Succeed,
            transactions: 0,
            events: VecDeque::new(),
            calls: Vec::new(),
        }
    }

    /// What the next purchase does; every one after it succeeds again.
    pub fn set_next(&mut self, next: NextPurchase) {
        self.next = next;
    }

    /// Transactions bought and not yet finished.
    pub fn unfinished(&self) -> impl Iterator<Item = &str> {
        self.unfinished.iter().map(String::as_str)
    }
}

impl Purchases for TestStore {
    fn name(&self) -> &'static str {
        "test"
    }

    fn request_products(&mut self, ids: &[&str]) {
        self.calls.push(format!("products {}", ids.join(",")));
        let found = ids
            .iter()
            .filter_map(|id| self.catalogue.iter().find(|p| p.id == *id).cloned())
            .collect();
        self.events.push_back(PurchaseEvent::Products(found));
    }

    fn purchase(&mut self, product: &str) {
        self.calls.push(format!("purchase {product}"));
        let product_name = product.to_owned();
        let Some(item) = self.catalogue.iter().find(|p| p.id == product) else {
            self.events
                .push_back(PurchaseEvent::Outcome(PurchaseOutcome::Unavailable {
                    product: product_name,
                }));
            return;
        };
        let outcome = match std::mem::replace(&mut self.next, NextPurchase::Succeed) {
            NextPurchase::Cancel => PurchaseOutcome::Cancelled {
                product: product_name,
            },
            NextPurchase::Pend => PurchaseOutcome::Pending {
                product: product_name,
            },
            NextPurchase::Fail(reason) => PurchaseOutcome::Failed {
                product: product_name,
                reason,
            },
            NextPurchase::Succeed
                if item.kind != ProductKind::Consumable && self.owned.contains(product) =>
            {
                PurchaseOutcome::Failed {
                    product: product_name,
                    reason: "already owned".into(),
                }
            }
            NextPurchase::Succeed => {
                self.transactions += 1;
                let transaction = format!("test-{}", self.transactions);
                if item.kind != ProductKind::Consumable {
                    self.owned.insert(product_name.clone());
                }
                self.unfinished.insert(transaction.clone());
                PurchaseOutcome::Purchased {
                    product: product_name,
                    transaction,
                }
            }
        };
        self.events.push_back(PurchaseEvent::Outcome(outcome));
    }

    fn restore(&mut self) {
        self.calls.push("restore".into());
        self.events.push_back(PurchaseEvent::Restored(
            self.owned.iter().cloned().collect(),
        ));
    }

    fn finish(&mut self, transaction: &str) {
        self.calls.push(format!("finish {transaction}"));
        self.unfinished.remove(transaction);
    }

    fn poll(&mut self) -> Option<PurchaseEvent> {
        self.events.pop_front()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn catalogue() -> Vec<Product> {
        vec![
            Product {
                id: "remove_ads".into(),
                kind: ProductKind::NonConsumable,
                title: "Remove ads".into(),
                price: "$2.99".into(),
            },
            Product {
                id: "coins_100".into(),
                kind: ProductKind::Consumable,
                title: "100 coins".into(),
                price: "$0.99".into(),
            },
        ]
    }

    #[test]
    fn the_null_backend_sells_nothing_and_restores_nothing() {
        let mut store = NullPurchases::default();
        store.request_products(&["remove_ads"]);
        store.purchase("remove_ads");
        store.restore();
        assert_eq!(store.poll(), Some(PurchaseEvent::Products(vec![])));
        assert_eq!(
            store.poll(),
            Some(PurchaseEvent::Outcome(PurchaseOutcome::Unavailable {
                product: "remove_ads".into()
            }))
        );
        assert_eq!(store.poll(), Some(PurchaseEvent::Restored(vec![])));
        assert_eq!(store.poll(), None);
    }

    #[test]
    fn a_purchase_is_granted_finished_and_restored() {
        let mut store = TestStore::new(catalogue());
        store.request_products(&["remove_ads", "nothing"]);
        let Some(PurchaseEvent::Products(found)) = store.poll() else {
            panic!()
        };
        assert_eq!(found.len(), 1, "an unknown id is left out");

        store.purchase("remove_ads");
        let Some(PurchaseEvent::Outcome(PurchaseOutcome::Purchased { transaction, .. })) =
            store.poll()
        else {
            panic!()
        };
        assert_eq!(
            store.unfinished().collect::<Vec<_>>(),
            [transaction.as_str()]
        );
        store.finish(&transaction);
        assert_eq!(store.unfinished().count(), 0);

        // Owned already: a second purchase is refused; a restore finds it.
        store.purchase("remove_ads");
        assert!(matches!(
            store.poll(),
            Some(PurchaseEvent::Outcome(PurchaseOutcome::Failed { .. }))
        ));
        store.restore();
        assert_eq!(
            store.poll(),
            Some(PurchaseEvent::Restored(vec!["remove_ads".into()]))
        );
    }

    #[test]
    fn consumables_are_bought_again_and_never_restored() {
        let mut store = TestStore::new(catalogue());
        for _ in 0..2 {
            store.purchase("coins_100");
            assert!(matches!(
                store.poll(),
                Some(PurchaseEvent::Outcome(PurchaseOutcome::Purchased { .. }))
            ));
        }
        store.restore();
        assert_eq!(store.poll(), Some(PurchaseEvent::Restored(vec![])));
    }

    #[test]
    fn cancelled_pending_and_failed_purchases_grant_nothing() {
        let mut store = TestStore::new(catalogue());
        for (next, expect) in [
            (NextPurchase::Cancel, "Cancelled"),
            (NextPurchase::Pend, "Pending"),
            (NextPurchase::Fail("card declined".into()), "Failed"),
        ] {
            store.set_next(next);
            store.purchase("remove_ads");
            let Some(PurchaseEvent::Outcome(outcome)) = store.poll() else {
                panic!()
            };
            assert!(format!("{outcome:?}").starts_with(expect), "{outcome:?}");
        }
        store.restore();
        assert_eq!(store.poll(), Some(PurchaseEvent::Restored(vec![])));
        assert_eq!(
            store.calls,
            [
                "purchase remove_ads",
                "purchase remove_ads",
                "purchase remove_ads",
                "restore"
            ]
        );
    }
}
