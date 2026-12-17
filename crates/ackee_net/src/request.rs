//! What gameplay asks of the connection: to join a server, to host, to leave.

/// The connection gameplay asked for, until the engine makes it at the end of the frame: a
/// session starts and ends with nothing of the frame still running in it. A world resource; the
/// last one asked for in a frame is the one made.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NetRequest {
    /// Join the server at `address` (`host`, `host:port` or `[ipv6]:port`), leaving any session
    /// this machine is in.
    Connect {
        address: String,
        /// The connect token to join with (`ackt1_...`).
        token: Option<String>,
    },
    /// Leave the server, or stop hosting.
    Disconnect,
    /// Host the world's scene on a UDP port and play in it.
    Listen {
        port: u16,
        /// Lets in anyone who can reach the port, rather than only players with a connect
        /// token.
        open: bool,
    },
}

impl NetRequest {
    /// Whether this machine will decide for itself once the request is made: it may already
    /// ask for a scene to leave to.
    pub fn leaves(&self) -> bool {
        matches!(self, Self::Disconnect)
    }
}

/// An address as a player types it, taken apart: the host, without an IPv6 address's brackets,
/// and the port, `default` where none is named. `None` for one that cannot be an address.
pub fn split_address(address: &str, default: u16) -> Option<(String, u16)> {
    let address = address.trim();
    let (host, port) = if let Some(rest) = address.strip_prefix('[') {
        let (host, rest) = rest.split_once(']')?;
        (
            host,
            rest.strip_prefix(':').or(rest.is_empty().then_some("")),
        )
    } else if address.matches(':').count() > 1 {
        // A bare IPv6 address names no port.
        (address, Some(""))
    } else {
        match address.split_once(':') {
            Some((host, port)) => (host, (!port.is_empty()).then_some(port)),
            None => (address, Some("")),
        }
    };
    let port = match port? {
        "" => default,
        port => port.parse().ok()?,
    };
    let plain = !host.is_empty()
        && host.len() <= 253
        && host
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | ':' | '%'));
    (plain && port != 0).then(|| (host.to_owned(), port))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_come_apart_as_players_type_them() {
        let split = |address| split_address(address, 7777);
        let is = |host: &str, port| Some((host.to_owned(), port));
        assert_eq!(split("192.168.1.20"), is("192.168.1.20", 7777));
        assert_eq!(split(" 192.168.1.20:9000 "), is("192.168.1.20", 9000));
        assert_eq!(split("play.example.org:80"), is("play.example.org", 80));
        assert_eq!(split("::1"), is("::1", 7777));
        assert_eq!(split("[::1]"), is("::1", 7777));
        assert_eq!(split("[fe80::1%4]:9000"), is("fe80::1%4", 9000));
        for bad in [
            "",
            "  ",
            ":7777",
            "host:",
            "host:0",
            "host:70000",
            "host:x",
            "[::1",
            "[::1]9",
            "a b",
            "http://host",
            "host/path",
        ] {
            assert_eq!(split(bad), None, "{bad:?}");
        }
    }
}
