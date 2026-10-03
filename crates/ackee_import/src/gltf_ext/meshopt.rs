//! `EXT_meshopt_compression`, and its ratified twin `KHR_meshopt_compression`: buffer views
//! whose bytes are meshoptimizer streams, decoded through meshoptimizer's own decoders.
//!
//! A compressed buffer view points into a fallback buffer that holds nothing useful; the
//! extension on it says where the compressed stream is and how to decode it. Decoding writes
//! the plain bytes into the fallback buffer where the view already points, so every accessor
//! reading the view is right without being touched.

use serde_json::Value;

use super::{Document, array, extension, remove_extension, usize_field};

pub(super) const EXT: &str = "EXT_meshopt_compression";
pub(super) const KHR: &str = "KHR_meshopt_compression";

/// Whether a buffer is only a fallback for meshopt streams, with no data of its own.
pub(super) fn is_fallback(buffer: &Value) -> bool {
    [EXT, KHR].iter().any(|name| {
        extension(buffer, name)
            .and_then(|e| e.get("fallback"))
            .and_then(Value::as_bool)
            .unwrap_or(false)
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    Attributes,
    Triangles,
    Indices,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Filter {
    None,
    Octahedral,
    Quaternion,
    Exponential,
    Color,
}

/// One compressed buffer view, as its extension describes it.
struct Stream {
    name: &'static str,
    buffer: usize,
    offset: usize,
    length: usize,
    stride: usize,
    count: usize,
    mode: Mode,
    filter: Filter,
}

impl Stream {
    fn parse(
        view: usize,
        name: &'static str,
        ext: &serde_json::Map<String, Value>,
    ) -> Result<Self, String> {
        let field = |key: &str| {
            ext.get(key)
                .and_then(Value::as_u64)
                .and_then(|n| usize::try_from(n).ok())
        };
        let missing = |key: &str| format!("bufferView {view}: {name} has no {key}");
        let mode = match ext.get("mode").and_then(Value::as_str) {
            Some("ATTRIBUTES") => Mode::Attributes,
            Some("TRIANGLES") => Mode::Triangles,
            Some("INDICES") => Mode::Indices,
            other => return Err(format!("bufferView {view}: unknown {name} mode {other:?}")),
        };
        let filter = match ext.get("filter").and_then(Value::as_str) {
            None | Some("NONE") => Filter::None,
            Some("OCTAHEDRAL") => Filter::Octahedral,
            Some("QUATERNION") => Filter::Quaternion,
            Some("EXPONENTIAL") => Filter::Exponential,
            Some("COLOR") if name == KHR => Filter::Color,
            Some(other) => return Err(format!("bufferView {view}: unknown {name} filter {other}")),
        };
        let stream = Self {
            name,
            buffer: field("buffer").ok_or_else(|| missing("buffer"))?,
            offset: field("byteOffset").unwrap_or(0),
            length: field("byteLength").ok_or_else(|| missing("byteLength"))?,
            stride: field("byteStride").ok_or_else(|| missing("byteStride"))?,
            count: field("count").ok_or_else(|| missing("count"))?,
            mode,
            filter,
        };
        stream.check(view)?;
        Ok(stream)
    }

    /// The limits meshoptimizer asserts on, checked first so a malformed file is an error
    /// rather than an abort.
    fn check(&self, view: usize) -> Result<(), String> {
        let stride = self.stride;
        let valid = match self.mode {
            Mode::Attributes => (1..=256).contains(&stride) && stride.is_multiple_of(4),
            Mode::Triangles => matches!(stride, 2 | 4) && self.count.is_multiple_of(3),
            Mode::Indices => matches!(stride, 2 | 4),
        };
        let filter_valid = match self.filter {
            Filter::None => true,
            _ if self.mode != Mode::Attributes => false,
            Filter::Octahedral | Filter::Color => matches!(stride, 4 | 8),
            Filter::Quaternion => stride == 8,
            Filter::Exponential => stride.is_multiple_of(4),
        };
        if !valid || !filter_valid {
            return Err(format!(
                "bufferView {view}: {} {:?} data with a stride of {stride} and a count of {} \
                 is not something meshoptimizer encodes",
                self.name, self.mode, self.count
            ));
        }
        if self.count.checked_mul(stride).is_none() {
            return Err(format!(
                "bufferView {view}: {} count is too large",
                self.name
            ));
        }
        Ok(())
    }

    #[expect(unsafe_code, reason = "meshoptimizer's decoders are C functions")]
    fn decode(&self, source: &[u8]) -> Result<Vec<u8>, String> {
        let mut out = vec![0u8; self.count * self.stride];
        let destination = out.as_mut_ptr().cast();
        // SAFETY: `out` holds `count * stride` bytes, which is what each decoder writes, and
        // `check` has kept the stride and count inside what the decoders accept.
        let status = unsafe {
            match self.mode {
                Mode::Attributes => ::meshopt::ffi::meshopt_decodeVertexBuffer(
                    destination,
                    self.count,
                    self.stride,
                    source.as_ptr(),
                    source.len(),
                ),
                Mode::Triangles => ::meshopt::ffi::meshopt_decodeIndexBuffer(
                    destination,
                    self.count,
                    self.stride,
                    source.as_ptr(),
                    source.len(),
                ),
                Mode::Indices => ::meshopt::ffi::meshopt_decodeIndexSequence(
                    destination,
                    self.count,
                    self.stride,
                    source.as_ptr(),
                    source.len(),
                ),
            }
        };
        if status != 0 {
            return Err(format!(
                "meshoptimizer could not decode the {:?} stream (error {status})",
                self.mode
            ));
        }
        let destination = out.as_mut_ptr().cast();
        // SAFETY: as above; the filters work in place on the same `count * stride` bytes.
        unsafe {
            match self.filter {
                Filter::None => {}
                Filter::Octahedral => {
                    ::meshopt::ffi::meshopt_decodeFilterOct(destination, self.count, self.stride)
                }
                Filter::Quaternion => {
                    ::meshopt::ffi::meshopt_decodeFilterQuat(destination, self.count, self.stride)
                }
                Filter::Exponential => {
                    ::meshopt::ffi::meshopt_decodeFilterExp(destination, self.count, self.stride)
                }
                Filter::Color => {
                    ::meshopt::ffi::meshopt_decodeFilterColor(destination, self.count, self.stride)
                }
            }
        }
        Ok(out)
    }
}

pub(super) fn decode(document: &mut Document) -> Result<(), String> {
    for index in 0..array(&document.json, "bufferViews").len() {
        let view = &document.json["bufferViews"][index];
        let Some((name, ext)) = [EXT, KHR]
            .into_iter()
            .find_map(|name| extension(view, name).map(|ext| (name, ext)))
        else {
            continue;
        };
        let stream = Stream::parse(index, name, ext)?;
        let target = usize_field(view, "buffer")
            .ok_or_else(|| format!("bufferView {index} names no buffer"))?;
        let target_offset = usize_field(view, "byteOffset").unwrap_or(0);
        let target_length = usize_field(view, "byteLength").unwrap_or(0);

        let source = document
            .buffers
            .get(stream.buffer)
            .and_then(|data| data.get(stream.offset..stream.offset.checked_add(stream.length)?))
            .ok_or_else(|| {
                format!("bufferView {index}: the {name} stream runs past the end of its buffer")
            })?;
        let decoded = stream
            .decode(source)
            .map_err(|e| format!("bufferView {index}: {e}"))?;
        if decoded.len() > target_length {
            return Err(format!(
                "bufferView {index} is {target_length} bytes, too small for the {} it decodes to",
                decoded.len()
            ));
        }
        let data = document
            .buffers
            .get_mut(target)
            .ok_or_else(|| format!("bufferView {index} names a buffer that is not there"))?;
        let end = target_offset + decoded.len();
        if data.len() < end {
            data.resize(end, 0);
        }
        data[target_offset..end].copy_from_slice(&decoded);
        remove_extension(&mut document.json["bufferViews"][index], name);
    }
    Ok(())
}
