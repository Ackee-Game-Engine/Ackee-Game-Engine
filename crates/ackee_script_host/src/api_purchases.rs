//! ABI 1.54's in-app purchases (Phase 100A25): the world's
//! [`Store`](ackee_platform_services::purchases::Store), made with no store where the engine put
//! none.

use ackee_abi_core::{OptOut, TextOut};
use ackee_ecs::World;
use ackee_platform_services::purchases::{Purchases, Store};
use ackee_platform_services::storekit::{kind_number, product_kind_number};
use ackee_script_api::*;

use crate::api::HostState;

fn store(world: &mut World) -> &mut Store {
    if world.resource::<Store>().is_none() {
        world.insert_resource(Store::default());
    }
    world.resource_mut::<Store>().expect("inserted above")
}

fn backend(world: &mut World) -> &mut dyn Purchases {
    store(world).backend()
}

pub(crate) fn purchase_products(_: &mut HostState, world: &mut World, ids: &str) -> bool {
    let ids: Vec<&str> = ids
        .lines()
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .collect();
    if ids.is_empty() {
        return false;
    }
    backend(world).request_products(&ids);
    true
}

pub(crate) fn purchase_buy(_: &mut HostState, world: &mut World, product: &str) -> bool {
    if product.is_empty() {
        return false;
    }
    backend(world).purchase(product);
    true
}

pub(crate) fn purchase_restore(_: &mut HostState, world: &mut World) -> bool {
    backend(world).restore();
    true
}

pub(crate) fn purchase_finish(_: &mut HostState, world: &mut World, transaction: &str) -> bool {
    if transaction.is_empty() {
        return false;
    }
    backend(world).finish(transaction);
    true
}

/// What the store said next.
pub(crate) fn next(world: &mut World) -> Option<AckeePurchase> {
    store(world).take().map(|event| AckeePurchase {
        kind: kind_number(event.kind),
        product_kind: product_kind_number(event.product_kind),
    })
}

/// A text of what it last said.
pub(crate) fn text(world: &World, field: u32) -> &str {
    let event = world.resource::<Store>().and_then(Store::current);
    event.map_or("", |event| match field {
        ACKEE_PURCHASE_TEXT_PRODUCT => &event.product,
        ACKEE_PURCHASE_TEXT_TITLE => &event.title,
        ACKEE_PURCHASE_TEXT_PRICE => &event.price,
        ACKEE_PURCHASE_TEXT_TRANSACTION => &event.transaction,
        _ => "",
    })
}

pub(crate) fn purchase_next(
    _: &mut HostState,
    world: &mut World,
    out: OptOut<'_, AckeePurchase>,
) -> bool {
    let next = next(world);
    if let Some(event) = next {
        out.set(event);
    }
    next.is_some()
}

pub(crate) fn purchase_text(
    _: &mut HostState,
    world: &mut World,
    field: u32,
    out: TextOut<'_>,
) -> usize {
    out.put(text(world, field))
}
