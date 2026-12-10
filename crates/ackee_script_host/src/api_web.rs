//! ABI 1.56 engine functions (ADR 0155): a game's own web server. A store's web ticket and
//! HTTPS requests, asked for now and polled by id, kept in the world's [`Services`]
//! (`ackee_platform_services::web`); and a connected client's Steam id, from the running
//! session through the [`crate::ConnectionApi`] the engine installs.

use ackee_abi_core::TextOut;
use ackee_ecs::World;
use ackee_platform_services::Services;
use ackee_platform_services::web::{
    HttpRequest, WebOutcome, WebState, header_lines, parse_header_lines,
};
use ackee_script_api::*;

use crate::ScriptHost;
use crate::api::HostState;

/// Why there are no services where the engine installed none.
const NO_SERVICES: &str = "no services were installed";

/// The services, made (null) where the engine installed none.
fn services(world: &mut World) -> &mut Services {
    if world.resource::<Services>().is_none() {
        world.insert_resource(Services::null(NO_SERVICES));
    }
    world.resource_mut::<Services>().expect("inserted above")
}

pub(crate) fn steam_web_ticket_request(
    _: &mut HostState,
    world: &mut World,
    identity: &str,
) -> u64 {
    services(world).request_web_ticket(identity)
}

/// The request gameplay asked for, as the module wrote it; what is wrong with it is the
/// request's failure, so the module reads it from `web_text` as it would a server's.
pub(crate) fn http_request(
    _: &mut HostState,
    world: &mut World,
    method: &str,
    url: &str,
    headers: Option<&str>,
    body: Option<&[u8]>,
) -> u64 {
    let request = build_request(method, url, headers, body);
    services(world).request_http(request)
}

/// A request from the ABI's pieces. A header text that does not parse becomes a method the
/// sender refuses, with the reason, so it fails as every other refused request does.
fn build_request(
    method: &str,
    url: &str,
    headers: Option<&str>,
    body: Option<&[u8]>,
) -> HttpRequest {
    let (method, headers) = match parse_header_lines(headers.unwrap_or_default()) {
        Ok(headers) => (method.to_owned(), headers),
        Err(why) => (format!("{method} ({why})"), Vec::new()),
    };
    HttpRequest {
        method,
        url: url.to_owned(),
        headers,
        body: body.unwrap_or_default().to_vec(),
    }
}

pub(crate) fn web_poll(_: &mut HostState, world: &mut World, id: u64) -> u32 {
    match services(world).poll_web(id) {
        WebState::Pending => ACKEE_WEB_PENDING,
        WebState::Done => ACKEE_WEB_DONE,
        WebState::Failed => ACKEE_WEB_FAILED,
        WebState::Unknown => ACKEE_WEB_UNKNOWN,
    }
}

fn outcome(world: &mut World, id: u64) -> Option<&WebOutcome> {
    services(world).web.outcome(id)
}

pub(crate) fn web_status(_: &mut HostState, world: &mut World, id: u64) -> u32 {
    match outcome(world, id) {
        Some(WebOutcome::Response(response)) => u32::from(response.status),
        _ => 0,
    }
}

pub(crate) fn web_text(_: &mut HostState, world: &mut World, id: u64, out: TextOut) -> usize {
    match outcome(world, id) {
        Some(WebOutcome::Ticket(hex)) => out.put(hex),
        Some(WebOutcome::Response(response)) => out.put_bytes(&response.body),
        Some(WebOutcome::Failed(why)) => out.put(why),
        None => 0,
    }
}

pub(crate) fn web_headers(_: &mut HostState, world: &mut World, id: u64, out: TextOut) -> usize {
    match outcome(world, id) {
        Some(WebOutcome::Response(response)) => out.put(&header_lines(&response.headers)),
        _ => 0,
    }
}

pub(crate) fn web_release(_: &mut HostState, world: &mut World, id: u64) -> bool {
    services(world).release_web(id)
}

pub(crate) fn net_client_steam_id(state: &mut HostState, world: &mut World, client: u32) -> u64 {
    state
        .script_host()
        .and_then(ScriptHost::connection_api)
        .and_then(|api| api.client_steam_id(world, client))
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ackee_platform_services::RecordingServices;

    /// Calls `f` with a host state of a host without a connection bridge.
    fn with_state<R>(f: impl FnOnce(&mut HostState) -> R) -> R {
        let host = crate::ScriptHost::new();
        let mut state = HostState::new(&host);
        f(&mut state)
    }

    fn world_with(backend: RecordingServices) -> World {
        let mut world = World::new();
        world.insert_resource(Services::new(Box::new(backend)));
        world
    }

    fn text(world: &mut World, id: u64) -> String {
        with_state(|state| {
            let length = web_text(state, world, id, TextOut::none());
            let mut buffer = vec![0u8; length];
            assert_eq!(web_text(state, world, id, TextOut::to(&mut buffer)), length);
            String::from_utf8(buffer).unwrap()
        })
    }

    #[test]
    fn a_ticket_from_the_stand_in_store_is_done_at_once_as_hex() {
        let mut world = world_with(RecordingServices {
            tickets: true,
            user_id: 7,
            ..RecordingServices::new(&[])
        });
        let id = with_state(|state| steam_web_ticket_request(state, &mut world, "tzs-stash"));
        assert_ne!(id, 0);
        assert_eq!(with_state(|s| web_poll(s, &mut world, id)), ACKEE_WEB_DONE);
        assert_eq!(
            text(&mut world, id),
            ackee_platform_services::web::hex(b"recording web ticket tzs-stash 7")
        );
        with_state(|state| {
            assert_eq!(web_status(state, &mut world, id), 0);
            assert_eq!(web_headers(state, &mut world, id, TextOut::none()), 0);
            assert!(web_release(state, &mut world, id));
            assert_eq!(web_poll(state, &mut world, id), ACKEE_WEB_UNKNOWN);
            assert_eq!(web_text(state, &mut world, id, TextOut::none()), 0);
        });
    }

    #[test]
    fn without_services_a_ticket_fails_with_the_reason() {
        let mut world = World::new();
        let id = with_state(|state| {
            let id = steam_web_ticket_request(state, &mut world, "tzs-stash");
            assert_eq!(web_poll(state, &mut world, id), ACKEE_WEB_FAILED);
            id
        });
        assert!(text(&mut world, id).contains(NO_SERVICES));
    }

    #[test]
    fn refused_requests_fail_at_once_and_say_why() {
        let mut world = World::new();
        for (method, url, headers, why) in [
            ("GET", "http://example.com/", None, "plain http"),
            ("FETCH", "https://example.com/", None, "not an HTTP method"),
            (
                "GET",
                "https://example.com/",
                Some("no colon"),
                "has no `:`",
            ),
        ] {
            let id = with_state(|state| {
                let id = http_request(state, &mut world, method, url, headers, None);
                assert_eq!(web_poll(state, &mut world, id), ACKEE_WEB_FAILED);
                id
            });
            let reason = text(&mut world, id);
            assert!(reason.contains(why), "{reason}");
        }
    }

    #[test]
    fn a_client_has_no_steam_id_without_a_connection_api() {
        let mut world = World::new();
        assert_eq!(
            with_state(|state| net_client_steam_id(state, &mut world, 1)),
            0
        );
    }
}
