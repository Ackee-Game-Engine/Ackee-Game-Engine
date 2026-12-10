# ADR 0155: A game's own web server

- **Status:** Accepted
- **Date:** 2026-12-10
- **Builds on:** [ADR 0082](0082-platform-services.md) (platform services and the Steam shim),
  [ADR 0123](0123-generated-abi-shims.md) (the ABI's host table),
  [ADR 0154](0154-a-scope-view.md) (ABI 1.55)

## Context

A co-op game that keeps its players' inventories on a server of its own, so a modified client
cannot give itself what it has not earned, needs three things the engine did not give gameplay:

1. **To sign in with Steam.** The server learns who the player is from a ticket Steam makes for
   it (`ISteamUser::GetAuthTicketForWebApi(identity)`), which the server checks with the Steam
   Web API's `ISteamUserAuth/AuthenticateUserTicket` under the same identity. The session ticket
   the engine already had (`auth_ticket`, Phase 69c) is for another player's `BeginAuthSession`,
   not for the Web API.
2. **To talk to the server**, over HTTPS, without a frame ever waiting on the network.
3. **To trust its co-op clients.** The server signs what a player carried into a raid; the
   host checks that pass against the client's Steam id before it lets the client open a locked
   door. The Steam id must be the one Steam authenticated the connection as, not one the client
   sends.

## Decision

### The Steam ticket, through the callback pump (shim interface 5)

`ackee_steam_web_ticket_request(identity)` calls `GetAuthTicketForWebApi` and returns the ticket's
handle at once; Steam answers in `GetTicketForWebApiResponse_t`, which the shim keeps by handle
when the engine runs the callbacks once a frame (`PlatformServices::update`).
`ackee_steam_web_ticket_poll` is -1 until then, 0 with the bytes once they are there, and Steam's
`EResult` otherwise; `ackee_steam_web_ticket_forget` drops what the shim kept. The handle joins
the session tickets cancelled at shutdown. New functions are a new shim interface, 5: an engine
refuses a shim of another interface, with the reason, as it did for 3 and 4.

`PlatformServices` gains `request_web_ticket`, `poll_web_ticket` and `forget_web_ticket`. A
ticket needs the game's own Steam app id and the Steam client running; without them the game is
on the null backend, whose request fails at once with `steam unavailable: <why>`, never waiting
or panicking. The default for other stores fails at once too; the recording
backend gives a stand-in ticket when its `tickets` are on; a capturing backend passes them
through and leaves them out of its transcript, since a ticket is a live credential and nothing a
replay could answer.

### HTTPS off the main thread

`ackee_platform_services::web` sends each request on a thread of its own with ureq over rustls
(Mozilla's roots from `webpki-roots`, no OpenSSL), already in the workspace for the asset library
and crash reports. What gameplay may reach is narrow on purpose:

- `https://` anywhere; `http://` only to `localhost`, `127.0.0.1` and `[::1]` (a user name before
  the host is refused, so `http://localhost@example.com` is not local), for a server a developer
  runs on their own machine;
- no redirects, so an `https` request is never led to `http`: a 3xx comes back as an answer;
- at most 1 MiB of body each way, and the whole answer within 15 seconds of asking (ureq's
  global timeout, with a second's grace after which the poll gives up on the thread itself);
- at most 16 requests at a time.

### One run of ids, polled (ABI 1.56)

Tickets and HTTP requests share `WebRequests`, kept in `Services`: ids from 1, never reused. A
request is pending until it finishes; a finished one keeps its answer until it is released (past
256 unreleased the oldest are dropped), so a module whose buffer was too short reads it again.
Eight calls, `ACKEE_WEB_MINOR`:

| Call | |
| --- | --- |
| `steam_web_ticket_request(identity) -> u64` | the ticket's request id |
| `http_request(method, url, headers, body) -> u64` | headers as `Name: value` lines |
| `web_poll(id) -> u32` | `ACKEE_WEB_PENDING`, `_DONE`, `_FAILED`, `_UNKNOWN` |
| `web_status(id) -> u32` | an answer's status |
| `web_text(id, out) -> usize` | a ticket's hex, an answer's body, or why it failed |
| `web_headers(id, out) -> usize` | an answer's headers as `Name: value` lines |
| `web_release(id) -> bool` | forgets it |
| `net_client_steam_id(client) -> u64` | 0 for none |

A request that may not be sent still gets an id, and fails with the reason, so a module reads
every failure the same way; 0 is only a request refused outright (a parallel tick, text that is
not UTF-8). The SDKs wrap them as `steam_web_ticket_request` / `steam_web_ticket_poll`
(`Pending`, `Ready(hex)`, `Failed(reason)`), `http_request` / `http_poll` (`Pending`,
`Done(response)`, `Failed(reason)`), `web_release` and `net_client_steam_id`; a poll that
finishes releases the request.

### A client's Steam id is the relay's

Over Steam's relay (SteamNetworkingMessages) a peer's id is the Steam id Steam authenticated its
connection as, and `ackee_net`'s relay server keeps it per client (`Transport::peer_address`,
Phase 61b). `net_client_steam_id` reads it there, on a server hosting over the Steam backend's
relay, for a client that has joined. Everywhere else it is 0: on a client, over the loopback or
UDP, and over a stand-in store's relay, whose ids are not Steam's.

## Consequences

- A game signs in to its own server and keeps talking to it without a frame waiting, and a host
  can tie a client to its Steam account. What the server signs and how the host checks it is the
  game's.
- An old shim (interface 4) leaves the game on the null backend with the reason; `ackee package`
  copies the new one.
- No graph nodes: requests live across frames, bodies are bytes, and what is sent carries the
  player's credentials. The coverage table says so.
- The real Steam calls run only with the Steamworks SDK and Steam running, so CI checks the
  stub, the null and recording backends, and HTTP against a server on the runner itself.
