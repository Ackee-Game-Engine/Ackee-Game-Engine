//! Browser transports: WebTransport, with WebSocket as the fallback.
//!
//! A page cannot open a UDP socket, so the web player reaches a server one of two ways:
//!
//! - **WebTransport** (HTTP/3 over QUIC) carries datagrams, which is what the rest of this
//!   crate is written for: unreliable, unordered packets that the channel layer makes reliable
//!   where it needs to. This is the one to use.
//! - **WebSocket** carries an ordered, reliable stream. Everything still works -- renet2's
//!   channels sit on top either way -- but a lost packet now holds up the ones behind it, so
//!   an unreliable channel is no longer unreliable and a stall shows up as latency on
//!   everything. It exists because Safari has no WebTransport, and because a WebSocket gets
//!   through middleboxes that drop QUIC.
//!
//! Both are netcode connections like [`udp`](super::udp): the same connect tokens, the same
//! protocol id, the same encryption. What changes is the socket underneath, so a server can
//! accept native, WebTransport and WebSocket clients into one session (see `ackee_server`).
//!
//! These types exist only in a web build; the server side of the same transports is native and
//! lives behind the `web-server` feature.

use std::net::SocketAddr;
use std::time::Duration;

use renet2_netcode::{
    ClientAuthentication, ConnectToken, NetcodeClientTransport, NetcodeDisconnectReason,
    NetcodeTransportError, ServerCertHash, WebSocketClient, WebSocketClientConfig,
    WebTransportClient, WebTransportClientConfig,
};

use super::endpoint::ClientCore;
use super::{
    Channel, ConnectionState, DisconnectReason, PeerId, PeerStats, SendError, Transport,
    TransportError, TransportEvent,
};

/// How a browser client reaches the server.
#[derive(Debug, Clone)]
pub enum WebServer {
    /// A WebTransport endpoint, `https://host:port`.
    WebTransport {
        url: String,
        /// Hashes of the server's certificate, for a server whose certificate is not signed by
        /// a public authority (a development server with a self-signed certificate). Empty
        /// means the browser checks the certificate the usual way.
        certificate_hashes: Vec<[u8; 32]>,
    },
    /// A WebSocket endpoint, `ws://host:port` or `wss://host:port`.
    WebSocket { url: String },
}

impl WebServer {
    /// The endpoint a page should use by default: WebTransport where the browser has it, and
    /// WebSocket where it does not (Safari today).
    ///
    /// `host` is the server's authority, such as `play.example.com:7777`. A page served over
    /// HTTPS must use `wss`, which is why this follows the page's own scheme.
    pub fn preferred(host: &str) -> Self {
        if has_webtransport() {
            Self::WebTransport {
                url: format!("https://{host}"),
                certificate_hashes: Vec::new(),
            }
        } else {
            let scheme = if page_is_secure() { "wss" } else { "ws" };
            Self::WebSocket {
                url: format!("{scheme}://{host}"),
            }
        }
    }
}

/// Whether this browser has WebTransport.
pub fn has_webtransport() -> bool {
    #[cfg(target_arch = "wasm32")]
    {
        web_sys::window().is_some_and(|window| {
            js_sys::Reflect::has(&window, &wasm_bindgen::JsValue::from_str("WebTransport"))
                .unwrap_or(false)
        })
    }
    #[cfg(not(target_arch = "wasm32"))]
    false
}

/// Whether the page was served over HTTPS, which decides `ws` against `wss`.
fn page_is_secure() -> bool {
    #[cfg(target_arch = "wasm32")]
    {
        web_sys::window()
            .and_then(|window| window.location().protocol().ok())
            .is_some_and(|protocol| protocol == "https:")
    }
    #[cfg(not(target_arch = "wasm32"))]
    false
}

/// A client in a browser. Mirrors [`UdpClient`](super::udp::UdpClient): the transport differs,
/// the session on top of it does not.
#[derive(Debug)]
pub struct WebClient {
    core: ClientCore,
    netcode: NetcodeClientTransport,
}

impl WebClient {
    /// Connects to the server named in `token` over `server`.
    ///
    /// The token still names the server by address, as netcode requires; `server` is where the
    /// browser actually dials, which for a page is a URL.
    pub fn connect(
        server: &WebServer,
        token: ConnectToken,
        now: Duration,
    ) -> Result<Self, TransportError> {
        if token.client_id == 0 {
            return Err(TransportError::InvalidClientId);
        }
        Self::with_auth(
            server,
            ClientAuthentication::Secure {
                connect_token: token,
            },
            now,
        )
    }

    /// Connects to an insecure server as `client_id`, the way `--listen` servers are reached
    /// while developing.
    ///
    /// `socket_id` is which of the server's sockets this endpoint is: a server that accepts
    /// native and browser clients numbers them, and the browser one is
    /// [`WEBSOCKET_SOCKET_ID`](super::udp::WEBSOCKET_SOCKET_ID). A secure connection reads it
    /// from the connect token instead, so [`connect`](Self::connect) does not ask.
    pub fn connect_insecure(
        server: &WebServer,
        server_addr: SocketAddr,
        protocol_id: u64,
        client_id: u64,
        socket_id: u8,
        now: Duration,
    ) -> Result<Self, TransportError> {
        if client_id == 0 {
            return Err(TransportError::InvalidClientId);
        }
        Self::with_auth(
            server,
            ClientAuthentication::Unsecure {
                protocol_id,
                client_id,
                socket_id,
                server_addr,
                user_data: None,
            },
            now,
        )
    }

    fn with_auth(
        server: &WebServer,
        auth: ClientAuthentication,
        now: Duration,
    ) -> Result<Self, TransportError> {
        let netcode = match server {
            WebServer::WebSocket { url } => {
                let url = url
                    .parse()
                    .map_err(|e| TransportError::Token(format!("`{url}` is not a URL: {e}")))?;
                let socket = WebSocketClient::new(WebSocketClientConfig { server_url: url })
                    .map_err(|e| TransportError::Token(e.to_string()))?;
                NetcodeClientTransport::new(now, auth, socket)
            }
            WebServer::WebTransport {
                url,
                certificate_hashes,
            } => {
                // A WebTransport URL has to name its port; the browser refuses it otherwise.
                let url: url::Url = url
                    .parse()
                    .map_err(|e| TransportError::Token(format!("`{url}` is not a URL: {e}")))?;
                if url.port().is_none() {
                    return Err(TransportError::Token(format!(
                        "`{url}` needs an explicit port: a browser will not open a WebTransport \
                         session without one"
                    )));
                }
                let hashes = certificate_hashes
                    .iter()
                    .map(|hash| ServerCertHash { hash: *hash })
                    .collect();
                let socket =
                    WebTransportClient::new(WebTransportClientConfig::new_with_certs(url, hashes));
                NetcodeClientTransport::new(now, auth, socket)
            }
        }
        .map_err(|e| TransportError::Token(e.to_string()))?;
        Ok(Self {
            core: ClientCore::new(),
            netcode,
        })
    }

    /// The id the server knows this client by.
    pub fn client_id(&self) -> u64 {
        self.netcode.client_id()
    }
}

fn map_netcode_reason(reason: NetcodeDisconnectReason) -> DisconnectReason {
    use NetcodeDisconnectReason as R;
    match reason {
        R::ConnectTokenExpired | R::ConnectionDenied => DisconnectReason::Denied,
        R::ConnectionTimedOut | R::ConnectionResponseTimedOut | R::ConnectionRequestTimedOut => {
            DisconnectReason::TimedOut
        }
        R::DisconnectedByClient => DisconnectReason::Local,
        R::DisconnectedByServer => DisconnectReason::Remote,
    }
}

impl Transport for WebClient {
    fn update(&mut self, delta: Duration) {
        let error = self.netcode.update(delta, &mut self.core.client).err();
        let reason = match error {
            Some(NetcodeTransportError::Netcode(_)) | Some(NetcodeTransportError::IO(_)) => {
                self.netcode.disconnect_reason().map(map_netcode_reason)
            }
            Some(NetcodeTransportError::Renet(_)) | None => None,
        };
        self.core.sync(reason);
    }

    fn flush(&mut self) {
        if let Err(error) = self.netcode.send_packets(&mut self.core.client) {
            tracing::debug!("web client: {error}");
        }
    }

    fn poll_event(&mut self) -> Option<TransportEvent> {
        self.core.poll_event()
    }

    fn state(&self) -> ConnectionState {
        self.core.state()
    }

    fn peers(&self) -> Vec<PeerId> {
        self.core.peers()
    }

    fn is_connected(&self, peer: PeerId) -> bool {
        self.core.is_connected(peer)
    }

    fn send(&mut self, peer: PeerId, channel: Channel, message: &[u8]) -> Result<(), SendError> {
        self.core.send(peer, channel, message)
    }

    fn receive(&mut self, peer: PeerId, channel: Channel) -> Option<Vec<u8>> {
        self.core.receive(peer, channel)
    }

    fn disconnect(&mut self, peer: PeerId) {
        if peer != PeerId::SERVER {
            return;
        }
        self.netcode.disconnect();
        self.core.disconnect();
    }

    fn stats(&self, peer: PeerId) -> Option<PeerStats> {
        self.core.stats(peer)
    }
}
