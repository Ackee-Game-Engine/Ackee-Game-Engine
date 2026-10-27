//! Packet compression (Phase 88c): a server's large messages (spawns, snapshots with new
//! entities) wrapped as [`wire::PACKED`], an LZ4 block of the message, when that is smaller.
//!
//! The compressor is `lz4_flex`'s (already in the tree for content packs). The decompressor is
//! this module's own: a few dozen lines of safe Rust that check every length and offset against
//! the input and a limit, since what it reads came from the network. A packed message never
//! holds another packed message.

use crate::wire;

/// Messages shorter than this are sent as they are: a compressed block of a short, bit-packed
/// message rarely wins.
pub const MIN_PACKED_BYTES: usize = 96;
/// A packed message must save at least this many bytes to be sent packed.
pub const MIN_SAVING_BYTES: usize = 8;

/// Why a packed message could not be read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnpackError {
    /// Not a [`wire::PACKED`] message.
    NotPacked,
    /// Its header, a literal run or a match ran past the end.
    Truncated,
    /// It would unpack past the limit, or to another length than it says.
    BadLength,
    /// A match points before the start of the output.
    BadOffset,
    /// A packed message inside a packed message.
    Nested,
}

impl std::fmt::Display for UnpackError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::NotPacked => "not a packed message",
            Self::Truncated => "a packed message is cut short",
            Self::BadLength => "a packed message has the wrong length",
            Self::BadOffset => "a packed message refers before its start",
            Self::Nested => "a packed message holds another",
        })
    }
}

impl std::error::Error for UnpackError {}

fn write_varint(out: &mut Vec<u8>, mut value: u64) {
    loop {
        let group = (value & 0x7F) as u8;
        value >>= 7;
        if value == 0 {
            out.push(group);
            break;
        }
        out.push(group | 0x80);
    }
}

fn read_varint(bytes: &[u8], at: &mut usize) -> Result<u64, UnpackError> {
    let mut value = 0u64;
    for shift in (0..64).step_by(7) {
        let byte = *bytes.get(*at).ok_or(UnpackError::Truncated)?;
        *at += 1;
        value |= u64::from(byte & 0x7F) << shift;
        if byte & 0x80 == 0 {
            return Ok(value);
        }
    }
    Err(UnpackError::BadLength)
}

/// `message` as a [`wire::PACKED`] message, if that saves at least [`MIN_SAVING_BYTES`];
/// `None` to send it as it is. Packed messages are never packed again.
pub fn pack(message: &[u8]) -> Option<Vec<u8>> {
    if message.len() < MIN_PACKED_BYTES || wire::kind(message) == Some(wire::PACKED) {
        return None;
    }
    let block = lz4_flex::block::compress(message);
    let mut out = Vec::with_capacity(block.len() + 6);
    out.push(wire::PACKED);
    write_varint(&mut out, message.len() as u64);
    out.extend_from_slice(&block);
    (out.len() + MIN_SAVING_BYTES <= message.len()).then_some(out)
}

/// The message a [`wire::PACKED`] message holds, at most `max` bytes long.
pub fn unpack(message: &[u8], max: usize) -> Result<Vec<u8>, UnpackError> {
    if wire::kind(message) != Some(wire::PACKED) {
        return Err(UnpackError::NotPacked);
    }
    let mut at = 1;
    let length = read_varint(message, &mut at)?;
    if length == 0 || length > max as u64 {
        return Err(UnpackError::BadLength);
    }
    let out = decompress_block(&message[at..], length as usize)?;
    if wire::kind(&out) == Some(wire::PACKED) {
        return Err(UnpackError::Nested);
    }
    Ok(out)
}

/// An LZ4 block (the format `lz4_flex::block::compress` writes) that decompresses to exactly
/// `length` bytes.
fn decompress_block(input: &[u8], length: usize) -> Result<Vec<u8>, UnpackError> {
    let mut out: Vec<u8> = Vec::with_capacity(length);
    let mut at = 0;
    // A length's extra bytes: each adds up to 255, a byte below 255 ends it.
    let extend = |at: &mut usize, mut value: usize| -> Result<usize, UnpackError> {
        loop {
            let byte = *input.get(*at).ok_or(UnpackError::Truncated)?;
            *at += 1;
            value = value
                .checked_add(usize::from(byte))
                .ok_or(UnpackError::BadLength)?;
            if value > length {
                return Err(UnpackError::BadLength);
            }
            if byte != 255 {
                return Ok(value);
            }
        }
    };
    loop {
        let token = *input.get(at).ok_or(UnpackError::Truncated)?;
        at += 1;
        let mut literals = usize::from(token >> 4);
        if literals == 15 {
            literals = extend(&mut at, literals)?;
        }
        let end = at.checked_add(literals).ok_or(UnpackError::Truncated)?;
        let run = input.get(at..end).ok_or(UnpackError::Truncated)?;
        if out.len() + run.len() > length {
            return Err(UnpackError::BadLength);
        }
        out.extend_from_slice(run);
        at = end;
        // The last sequence is literals alone.
        if at == input.len() {
            break;
        }
        let offset = match input.get(at..at + 2) {
            Some(pair) => usize::from(u16::from_le_bytes([pair[0], pair[1]])),
            None => return Err(UnpackError::Truncated),
        };
        at += 2;
        if offset == 0 || offset > out.len() {
            return Err(UnpackError::BadOffset);
        }
        let mut matched = usize::from(token & 0x0F);
        if matched == 15 {
            matched = extend(&mut at, matched)?;
        }
        matched += 4;
        if out.len() + matched > length {
            return Err(UnpackError::BadLength);
        }
        let start = out.len() - offset;
        // A match may overlap what it writes, so copy a byte at a time.
        for i in 0..matched {
            let byte = out[start + i];
            out.push(byte);
        }
    }
    match out.len() == length {
        true => Ok(out),
        false => Err(UnpackError::BadLength),
    }
}

/// A client transport that unpacks [`wire::PACKED`] messages as they are received (Phase
/// 88c), so everything above it sees the message the server packed. A packed message that
/// cannot be unpacked is dropped and counted, as any malformed message is.
#[derive(Debug)]
pub struct Unpacking<T> {
    inner: T,
    /// Packed messages that could not be unpacked.
    pub dropped: u64,
}

impl<T: crate::Transport> Unpacking<T> {
    pub fn new(inner: T) -> Self {
        Self { inner, dropped: 0 }
    }

    pub fn inner(&self) -> &T {
        &self.inner
    }
}

impl<T: crate::Transport> crate::Transport for Unpacking<T> {
    fn update(&mut self, delta: std::time::Duration) {
        self.inner.update(delta);
    }
    fn flush(&mut self) {
        self.inner.flush();
    }
    fn poll_event(&mut self) -> Option<crate::TransportEvent> {
        self.inner.poll_event()
    }
    fn state(&self) -> crate::ConnectionState {
        self.inner.state()
    }
    fn peers(&self) -> Vec<crate::PeerId> {
        self.inner.peers()
    }
    fn is_connected(&self, peer: crate::PeerId) -> bool {
        self.inner.is_connected(peer)
    }
    fn send(
        &mut self,
        peer: crate::PeerId,
        channel: crate::Channel,
        message: &[u8],
    ) -> Result<(), crate::SendError> {
        self.inner.send(peer, channel, message)
    }
    fn receive(&mut self, peer: crate::PeerId, channel: crate::Channel) -> Option<Vec<u8>> {
        loop {
            let message = self.inner.receive(peer, channel)?;
            if wire::kind(&message) != Some(wire::PACKED) {
                return Some(message);
            }
            match unpack(&message, crate::MAX_MESSAGE_BYTES) {
                Ok(inner) => return Some(inner),
                Err(error) => {
                    self.dropped += 1;
                    tracing::warn!(%error, "dropped a packed message");
                }
            }
        }
    }
    fn disconnect(&mut self, peer: crate::PeerId) {
        self.inner.disconnect(peer);
    }
    fn stats(&self, peer: crate::PeerId) -> Option<crate::PeerStats> {
        self.inner.stats(peer)
    }
    fn peer_address(&self, peer: crate::PeerId) -> Option<u64> {
        self.inner.peer_address(peer)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn message(len: usize) -> Vec<u8> {
        let mut bytes = vec![wire::SNAPSHOT];
        // Repetitive, as a full snapshot's components and defaults are.
        bytes.extend((0..len - 1).map(|i| ((i % 23) as u8).wrapping_mul(7) ^ ((i / 97) as u8)));
        bytes
    }

    #[test]
    fn a_large_repetitive_message_packs_and_unpacks_exactly() {
        let original = message(4000);
        let packed = pack(&original).expect("it compresses");
        assert_eq!(wire::kind(&packed), Some(wire::PACKED));
        assert!(packed.len() < original.len() / 2, "{} bytes", packed.len());
        assert_eq!(unpack(&packed, crate::MAX_MESSAGE_BYTES).unwrap(), original);
    }

    #[test]
    fn short_or_incompressible_messages_go_as_they_are() {
        assert!(pack(&message(40)).is_none());
        let mut noise = vec![wire::SNAPSHOT];
        let mut x = 0x2545_F491_4F6C_DD1Du64;
        for _ in 0..600 {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            noise.push(x as u8);
        }
        assert!(pack(&noise).is_none(), "noise does not compress");
        let packed = pack(&message(500)).unwrap();
        assert!(
            pack(&packed).is_none(),
            "a packed message is not packed again"
        );
    }

    #[test]
    fn bad_packed_messages_are_refused_not_trusted() {
        let original = message(3000);
        let packed = pack(&original).unwrap();
        assert_eq!(unpack(&original, 1 << 16), Err(UnpackError::NotPacked));
        assert_eq!(unpack(&packed, 100), Err(UnpackError::BadLength));
        assert!(unpack(&packed[..packed.len() - 3], 1 << 16).is_err());
        // A length larger than what the block holds.
        let mut longer = vec![wire::PACKED];
        write_varint(&mut longer, original.len() as u64 + 1);
        longer.extend_from_slice(&packed[3..]);
        assert!(unpack(&longer, 1 << 16).is_err());
        // A match before the start.
        let bad = [wire::PACKED, 8, 0x14, 1, 0x40, 0x00];
        assert!(unpack(&bad, 1 << 16).is_err());
        // Packed inside packed.
        let inner = pack(&original).unwrap();
        let mut outer = vec![wire::PACKED];
        write_varint(&mut outer, inner.len() as u64);
        outer.extend(lz4_flex::block::compress(&inner));
        assert_eq!(unpack(&outer, 1 << 16), Err(UnpackError::Nested));
        // Every truncation and every single-byte change fails cleanly or decodes something.
        for cut in 0..packed.len() {
            let _ = unpack(&packed[..cut], 1 << 16);
        }
        for i in 0..packed.len() {
            let mut changed = packed.clone();
            changed[i] ^= 0x5A;
            if let Ok(out) = unpack(&changed, 1 << 16) {
                assert!(out.len() <= 1 << 16);
            }
        }
    }
}
