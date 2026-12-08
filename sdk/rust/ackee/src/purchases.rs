//! In-app purchases (ABI 1.54, Phase 100A25): the App Store on iOS (`[ios] purchases = true`), a
//! test store with `ACKEE_TEST_STORE=<id>,<id>:consumable`, and no store anywhere else.
//!
//! A store answers later: ask, then take what it says with [`Context::next_purchase_event`],
//! every frame, in one component of the game's.
//!
//! ```ignore
//! while let Some(event) = ctx.next_purchase_event() {
//!     if let PurchaseEvent::Purchased { product, transaction } = event {
//!         self.grant(&product);
//!         ctx.finish_purchase(&transaction); // only once it is granted and saved
//!     }
//! }
//! ```
//!
//! On an engine older than 1.54 nothing is asked and nothing is said.

use ackee_script_api::*;

use crate::Context;
use crate::text::read_text;

/// What a product is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProductKind {
    /// Bought once and kept.
    NonConsumable,
    /// Used up, and bought again and again.
    Consumable,
    /// Renews until cancelled.
    Subscription,
}

/// Something the store said.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PurchaseEvent {
    /// A product the store sells, after [`Context::request_products`].
    Product {
        product: String,
        kind: ProductKind,
        title: String,
        /// As the store writes it for the player: "$2.99".
        price: String,
    },
    /// The last of the products.
    ProductsEnd,
    /// Bought: grant it, then [`Context::finish_purchase`].
    Purchased {
        product: String,
        transaction: String,
    },
    /// The player closed the store's sheet.
    Cancelled { product: String },
    /// Waiting on a parent's approval or a payment; it may be bought later.
    Pending { product: String },
    /// The store refused.
    Failed { product: String, reason: String },
    /// There is no store, or it does not sell this.
    Unavailable { product: String },
    /// A product the player owns, after [`Context::restore_purchases`].
    Restored { product: String },
    /// The last of what the player owns.
    RestoreEnd,
}

impl Context<'_> {
    /// Asks the store about products: a [`PurchaseEvent::Product`] for each it sells, then
    /// [`PurchaseEvent::ProductsEnd`]. False for no ids.
    pub fn request_products(&mut self, ids: &[&str]) -> bool {
        let ids = ids.join("\n");
        self.has_mobile() && host_call!(self, purchase_products, ids.as_ptr().cast(), ids.len())
    }

    /// Puts up the store's sheet to buy a product. False for an empty id.
    pub fn buy_product(&mut self, product: &str) -> bool {
        self.has_mobile() && host_call!(self, purchase_buy, product.as_ptr().cast(), product.len())
    }

    /// Asks what the player owns: a [`PurchaseEvent::Restored`] for each, then
    /// [`PurchaseEvent::RestoreEnd`]. The store may ask the player to sign in, so from a button.
    pub fn restore_purchases(&mut self) -> bool {
        self.has_mobile() && host_call!(self, purchase_restore)
    }

    /// Tells the store a purchase was granted. Until then it hands it over again each time the
    /// game starts, so a crash between paying and granting loses nothing.
    pub fn finish_purchase(&mut self, transaction: &str) -> bool {
        self.has_mobile()
            && host_call!(
                self,
                purchase_finish,
                transaction.as_ptr().cast(),
                transaction.len()
            )
    }

    /// Takes the next thing the store said, if anything.
    pub fn next_purchase_event(&mut self) -> Option<PurchaseEvent> {
        let mut raw = AckeePurchase::default();
        if !self.has_mobile() || !host_call!(self, purchase_next, &mut raw) {
            return None;
        }
        let text = |field: u32| {
            read_text(|buffer| {
                host_call!(
                    self,
                    purchase_text,
                    field,
                    buffer.as_mut_ptr().cast(),
                    buffer.len()
                )
            })
        };
        let product = text(ACKEE_PURCHASE_TEXT_PRODUCT);
        Some(match raw.kind {
            ACKEE_PURCHASE_PRODUCT => PurchaseEvent::Product {
                product,
                kind: match raw.product_kind {
                    ACKEE_PRODUCT_CONSUMABLE => ProductKind::Consumable,
                    ACKEE_PRODUCT_SUBSCRIPTION => ProductKind::Subscription,
                    _ => ProductKind::NonConsumable,
                },
                title: text(ACKEE_PURCHASE_TEXT_TITLE),
                price: text(ACKEE_PURCHASE_TEXT_PRICE),
            },
            ACKEE_PURCHASE_PRODUCTS_END => PurchaseEvent::ProductsEnd,
            ACKEE_PURCHASE_PURCHASED => PurchaseEvent::Purchased {
                product,
                transaction: text(ACKEE_PURCHASE_TEXT_TRANSACTION),
            },
            ACKEE_PURCHASE_CANCELLED => PurchaseEvent::Cancelled { product },
            ACKEE_PURCHASE_PENDING => PurchaseEvent::Pending { product },
            ACKEE_PURCHASE_FAILED => PurchaseEvent::Failed {
                product,
                reason: text(ACKEE_PURCHASE_TEXT_TITLE),
            },
            ACKEE_PURCHASE_RESTORED => PurchaseEvent::Restored { product },
            ACKEE_PURCHASE_RESTORE_END => PurchaseEvent::RestoreEnd,
            _ => PurchaseEvent::Unavailable { product },
        })
    }
}
