//! Compact binary encoding of reflected values, for snapshots and (in Phase 9) replication.
//!
//! - [`BitWriter`] / [`BitReader`] pack bits least-significant first into bytes.
//! - Unsigned and signed [varints](BitWriter::write_varint) (LEB128 over whole bytes of bits,
//!   zigzag for signed values).
//! - [`quantize_float`] maps a float in `[min, max]` to `bits` bits; [`write_quat`] packs a
//!   unit quaternion as its three smallest components.
//! - [`write_value`] / [`read_value`] encode a [`PropertyValue`] of a known [`TypeDesc`];
//!   fields with [`Quantization`] metadata use it.
//! - [`schema_hash`] fingerprints a list of fields, so both ends can check they agree on the
//!   layout before trusting each other's bytes.
//!
//! The encoding is deterministic and platform-independent: floats are written by their bits,
//! and quantization rounds the same way everywhere.

use std::fmt;

use crate::{FieldDesc, PropertyValue, Quantization, TypeDesc};

/// Why reading failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DecodeError {
    /// The input ended in the middle of a value.
    UnexpectedEnd,
    /// A length, enum value or varint is out of range.
    Invalid(&'static str),
}

impl fmt::Display for DecodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnexpectedEnd => f.write_str("unexpected end of data"),
            Self::Invalid(what) => write!(f, "invalid data: {what}"),
        }
    }
}

impl std::error::Error for DecodeError {}

/// Longest string or array [`read_value`] accepts, to bound allocations from bad input.
pub const MAX_LENGTH: u64 = 1 << 24;

/// Writes bits, least-significant first.
#[derive(Debug, Clone, Default)]
pub struct BitWriter {
    bytes: Vec<u8>,
    /// Bits used in the last byte (0 when it is full or there is none).
    used: u32,
}

impl BitWriter {
    pub fn new() -> Self {
        Self::default()
    }

    /// Writes the low `count` bits of `value` (`count` up to 64).
    pub fn write_bits(&mut self, value: u64, count: u32) {
        debug_assert!(count <= 64);
        let mut remaining = count;
        let mut value = if count == 64 {
            value
        } else {
            value & ((1u64 << count) - 1)
        };
        while remaining > 0 {
            if self.used == 0 {
                self.bytes.push(0);
            }
            let free = 8 - self.used;
            let take = free.min(remaining);
            let last = self.bytes.last_mut().expect("pushed above");
            *last |= ((value & ((1u64 << take) - 1)) as u8) << self.used;
            value >>= take;
            remaining -= take;
            self.used = (self.used + take) % 8;
        }
    }

    pub fn write_bool(&mut self, value: bool) {
        self.write_bits(u64::from(value), 1);
    }

    /// An unsigned integer in groups of 7 bits, each followed by a continuation bit.
    pub fn write_varint(&mut self, mut value: u64) {
        loop {
            let group = value & 0x7F;
            value >>= 7;
            self.write_bits(group | (u64::from(value != 0) << 7), 8);
            if value == 0 {
                break;
            }
        }
    }

    /// A signed integer, zigzag-encoded so small magnitudes stay short.
    pub fn write_signed_varint(&mut self, value: i64) {
        self.write_varint(((value << 1) ^ (value >> 63)) as u64);
    }

    pub fn write_f32(&mut self, value: f32) {
        self.write_bits(u64::from(value.to_bits()), 32);
    }

    pub fn write_f64(&mut self, value: f64) {
        self.write_bits(value.to_bits(), 64);
    }

    pub fn write_bytes(&mut self, bytes: &[u8]) {
        self.write_varint(bytes.len() as u64);
        for &b in bytes {
            self.write_bits(u64::from(b), 8);
        }
    }

    /// Bits written so far.
    pub fn bit_len(&self) -> usize {
        match self.used {
            0 => self.bytes.len() * 8,
            used => (self.bytes.len() - 1) * 8 + used as usize,
        }
    }

    /// Writes every bit `other` holds after this writer's own.
    pub fn append(&mut self, other: &BitWriter) {
        let bits = other.bit_len();
        let whole = bits / 8;
        for &byte in &other.bytes[..whole] {
            self.write_bits(u64::from(byte), 8);
        }
        if !bits.is_multiple_of(8) {
            self.write_bits(u64::from(other.bytes[whole]), (bits % 8) as u32);
        }
    }

    /// The written bytes (the last one padded with zero bits).
    pub fn finish(self) -> Vec<u8> {
        self.bytes
    }
}

/// Reads bits written by [`BitWriter`].
#[derive(Debug, Clone)]
pub struct BitReader<'a> {
    bytes: &'a [u8],
    bit: usize,
}

impl<'a> BitReader<'a> {
    pub fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, bit: 0 }
    }

    pub fn read_bits(&mut self, count: u32) -> Result<u64, DecodeError> {
        debug_assert!(count <= 64);
        if self.bit + count as usize > self.bytes.len() * 8 {
            return Err(DecodeError::UnexpectedEnd);
        }
        let mut value = 0u64;
        let mut read = 0;
        while read < count {
            let byte = self.bytes[self.bit / 8];
            let offset = (self.bit % 8) as u32;
            let take = (8 - offset).min(count - read);
            let bits = (u64::from(byte) >> offset) & ((1u64 << take) - 1);
            value |= bits << read;
            read += take;
            self.bit += take as usize;
        }
        Ok(value)
    }

    pub fn read_bool(&mut self) -> Result<bool, DecodeError> {
        Ok(self.read_bits(1)? != 0)
    }

    pub fn read_varint(&mut self) -> Result<u64, DecodeError> {
        let mut value = 0u64;
        for shift in (0..64).step_by(7) {
            let group = self.read_bits(8)?;
            value |= (group & 0x7F) << shift;
            if group & 0x80 == 0 {
                return Ok(value);
            }
        }
        Err(DecodeError::Invalid("varint longer than 64 bits"))
    }

    pub fn read_signed_varint(&mut self) -> Result<i64, DecodeError> {
        let raw = self.read_varint()?;
        Ok(((raw >> 1) as i64) ^ -((raw & 1) as i64))
    }

    pub fn read_f32(&mut self) -> Result<f32, DecodeError> {
        Ok(f32::from_bits(self.read_bits(32)? as u32))
    }

    pub fn read_f64(&mut self) -> Result<f64, DecodeError> {
        Ok(f64::from_bits(self.read_bits(64)?))
    }

    pub fn read_bytes(&mut self) -> Result<Vec<u8>, DecodeError> {
        let length = self.read_length()?;
        // A length the message cannot hold is malformed: say so before allocating for it.
        if length.saturating_mul(8) > self.remaining_bits() {
            return Err(DecodeError::UnexpectedEnd);
        }
        (0..length).map(|_| Ok(self.read_bits(8)? as u8)).collect()
    }

    fn read_length(&mut self) -> Result<usize, DecodeError> {
        let length = self.read_varint()?;
        if length > MAX_LENGTH {
            return Err(DecodeError::Invalid("length too large"));
        }
        Ok(length as usize)
    }

    /// Bits not read yet.
    pub fn remaining_bits(&self) -> usize {
        self.bytes.len() * 8 - self.bit
    }
}

/// The integer a float in `[min, max]` quantizes to with `bits` bits (clamped, rounded to
/// the nearest step).
pub fn quantize_float(value: f64, min: f64, max: f64, bits: u32) -> u64 {
    let steps = ((1u64 << bits) - 1) as f64;
    let t = if max > min {
        ((value - min) / (max - min)).clamp(0.0, 1.0)
    } else {
        0.0
    };
    (t * steps).round() as u64
}

/// The float an integer from [`quantize_float`] stands for.
pub fn dequantize_float(quantized: u64, min: f64, max: f64, bits: u32) -> f64 {
    let steps = ((1u64 << bits) - 1) as f64;
    min + (quantized as f64 / steps) * (max - min)
}

/// Bits per component for [`write_quat`].
pub const QUAT_COMPONENT_BITS: u32 = 10;

/// Packs a unit quaternion (x, y, z, w) as the index of its largest component (2 bits) and the
/// other three, which lie in ±1/√2, with [`QUAT_COMPONENT_BITS`] bits each. The sign is chosen
/// so the largest component is positive (q and -q are the same rotation).
pub fn write_quat(writer: &mut BitWriter, q: [f32; 4]) {
    let (largest, _) = q
        .iter()
        .enumerate()
        .fold((0, -1.0f32), |(best, best_abs), (i, c)| {
            if c.abs() > best_abs {
                (i, c.abs())
            } else {
                (best, best_abs)
            }
        });
    let sign = if q[largest] < 0.0 { -1.0 } else { 1.0 };
    writer.write_bits(largest as u64, 2);
    let limit = std::f64::consts::FRAC_1_SQRT_2;
    for (i, c) in q.iter().enumerate() {
        if i != largest {
            let value = f64::from(c * sign);
            writer.write_bits(
                quantize_float(value, -limit, limit, QUAT_COMPONENT_BITS),
                QUAT_COMPONENT_BITS,
            );
        }
    }
}

pub fn read_quat(reader: &mut BitReader<'_>) -> Result<[f32; 4], DecodeError> {
    let largest = reader.read_bits(2)? as usize;
    let limit = std::f64::consts::FRAC_1_SQRT_2;
    let mut q = [0.0f32; 4];
    let mut sum = 0.0f64;
    for (i, slot) in q.iter_mut().enumerate() {
        if i != largest {
            let value = dequantize_float(
                reader.read_bits(QUAT_COMPONENT_BITS)?,
                -limit,
                limit,
                QUAT_COMPONENT_BITS,
            );
            *slot = value as f32;
            sum += value * value;
        }
    }
    q[largest] = (1.0 - sum).max(0.0).sqrt() as f32;
    Ok(q)
}

fn write_floats(writer: &mut BitWriter, values: &[f32], quantization: Option<&Quantization>) {
    for &v in values {
        match quantization {
            Some(q) => {
                writer.write_bits(quantize_float(f64::from(v), q.min, q.max, q.bits), q.bits)
            }
            None => writer.write_f32(v),
        }
    }
}

fn read_floats<const N: usize>(
    reader: &mut BitReader<'_>,
    quantization: Option<&Quantization>,
) -> Result<[f32; N], DecodeError> {
    let mut out = [0.0f32; N];
    for slot in &mut out {
        *slot = match quantization {
            Some(q) => dequantize_float(reader.read_bits(q.bits)?, q.min, q.max, q.bits) as f32,
            None => reader.read_f32()?,
        };
    }
    Ok(out)
}

/// Writes a value of type `ty`. Floats and vectors use `quantization` when given (and
/// quaternions always use [`write_quat`] then). Fails if the value doesn't match the type.
pub fn write_value(
    writer: &mut BitWriter,
    ty: &TypeDesc,
    value: &PropertyValue,
    quantization: Option<&Quantization>,
) -> Result<(), crate::WriteError> {
    if !value.matches(ty) {
        return Err(crate::WriteError::TypeMismatch {
            expected: ty.display_name(),
            got: value.kind().name().to_owned(),
        });
    }
    write_matched(writer, ty, value, quantization);
    Ok(())
}

fn write_matched(
    writer: &mut BitWriter,
    ty: &TypeDesc,
    value: &PropertyValue,
    quantization: Option<&Quantization>,
) {
    match (ty, value) {
        (_, PropertyValue::Bool(v)) => writer.write_bool(*v),
        (_, PropertyValue::I32(v)) => writer.write_signed_varint(i64::from(*v)),
        (_, PropertyValue::I64(v)) => writer.write_signed_varint(*v),
        (_, PropertyValue::U32(v)) => writer.write_varint(u64::from(*v)),
        (_, PropertyValue::U64(v)) => writer.write_varint(*v),
        (_, PropertyValue::F32(v)) => write_floats(writer, &[*v], quantization),
        (_, PropertyValue::F64(v)) => match quantization {
            Some(q) => writer.write_bits(quantize_float(*v, q.min, q.max, q.bits), q.bits),
            None => writer.write_f64(*v),
        },
        (_, PropertyValue::Vec2(v)) => write_floats(writer, v, quantization),
        (_, PropertyValue::Vec3(v)) => write_floats(writer, v, quantization),
        (_, PropertyValue::Vec4(v) | PropertyValue::Color(v)) => {
            write_floats(writer, v, quantization)
        }
        (_, PropertyValue::Quat(v)) => match quantization {
            Some(_) => write_quat(writer, *v),
            None => write_floats(writer, v, None),
        },
        (_, PropertyValue::Mat4(v)) => write_floats(writer, v, None),
        (_, PropertyValue::String(s) | PropertyValue::Asset(s)) => writer.write_bytes(s.as_bytes()),
        (_, PropertyValue::Entity(bits)) => writer.write_varint(*bits),
        (TypeDesc::Enum(desc), PropertyValue::Enum(v)) => {
            let index = desc
                .values
                .iter()
                .position(|(_, x)| x == v)
                .expect("matched");
            writer.write_varint(index as u64);
        }
        (TypeDesc::Array(element), PropertyValue::Array(items)) => {
            writer.write_varint(items.len() as u64);
            for item in items {
                write_matched(writer, element, item, quantization);
            }
        }
        (TypeDesc::FixedArray(element, _), PropertyValue::Array(items)) => {
            for item in items {
                write_matched(writer, element, item, quantization);
            }
        }
        (TypeDesc::Struct(desc), PropertyValue::Struct(values)) => {
            // Every field in declaration order; missing ones are written as defaults.
            for field in &desc.fields {
                let default;
                let v = match values.iter().find(|(n, _)| *n == field.name) {
                    Some((_, v)) => v,
                    None => {
                        default = PropertyValue::default_for(&field.ty);
                        &default
                    }
                };
                write_matched(writer, &field.ty, v, field.meta.quantization.as_ref());
            }
        }
        _ => unreachable!("the value matches the type"),
    }
}

/// Reads a value of type `ty` written by [`write_value`] with the same quantization.
pub fn read_value(
    reader: &mut BitReader<'_>,
    ty: &TypeDesc,
    quantization: Option<&Quantization>,
) -> Result<PropertyValue, DecodeError> {
    Ok(match ty {
        TypeDesc::Bool => PropertyValue::Bool(reader.read_bool()?),
        TypeDesc::I32 => PropertyValue::I32(
            i32::try_from(reader.read_signed_varint()?)
                .map_err(|_| DecodeError::Invalid("i32 out of range"))?,
        ),
        TypeDesc::I64 => PropertyValue::I64(reader.read_signed_varint()?),
        TypeDesc::U32 => PropertyValue::U32(
            u32::try_from(reader.read_varint()?)
                .map_err(|_| DecodeError::Invalid("u32 out of range"))?,
        ),
        TypeDesc::U64 => PropertyValue::U64(reader.read_varint()?),
        TypeDesc::F32 => PropertyValue::F32(read_floats::<1>(reader, quantization)?[0]),
        TypeDesc::F64 => PropertyValue::F64(match quantization {
            Some(q) => dequantize_float(reader.read_bits(q.bits)?, q.min, q.max, q.bits),
            None => reader.read_f64()?,
        }),
        TypeDesc::Vec2 => PropertyValue::Vec2(read_floats(reader, quantization)?),
        TypeDesc::Vec3 => PropertyValue::Vec3(read_floats(reader, quantization)?),
        TypeDesc::Vec4 => PropertyValue::Vec4(read_floats(reader, quantization)?),
        TypeDesc::Color => PropertyValue::Color(read_floats(reader, quantization)?),
        TypeDesc::Quat => PropertyValue::Quat(match quantization {
            Some(_) => read_quat(reader)?,
            None => read_floats(reader, None)?,
        }),
        TypeDesc::Mat4 => PropertyValue::Mat4(read_floats(reader, None)?),
        TypeDesc::String | TypeDesc::Asset => {
            let text = String::from_utf8(reader.read_bytes()?)
                .map_err(|_| DecodeError::Invalid("text is not UTF-8"))?;
            if matches!(ty, TypeDesc::String) {
                PropertyValue::String(text)
            } else {
                PropertyValue::Asset(text)
            }
        }
        TypeDesc::Entity => PropertyValue::Entity(reader.read_varint()?),
        TypeDesc::Enum(desc) => {
            let index = reader.read_varint()? as usize;
            let (_, value) = desc
                .values
                .get(index)
                .ok_or(DecodeError::Invalid("enum index"))?;
            PropertyValue::Enum(*value)
        }
        TypeDesc::Array(element) => {
            let length = reader.read_length()?;
            // Each element takes at least one bit; don't allocate for more than could follow.
            if length > reader.remaining_bits() {
                return Err(DecodeError::UnexpectedEnd);
            }
            PropertyValue::Array(
                (0..length)
                    .map(|_| read_value(reader, element, quantization))
                    .collect::<Result<_, _>>()?,
            )
        }
        TypeDesc::FixedArray(element, count) => PropertyValue::Array(
            (0..*count)
                .map(|_| read_value(reader, element, quantization))
                .collect::<Result<_, _>>()?,
        ),
        TypeDesc::Struct(desc) => PropertyValue::Struct(
            desc.fields
                .iter()
                .map(|f| {
                    Ok((
                        f.name.clone(),
                        read_value(reader, &f.ty, f.meta.quantization.as_ref())?,
                    ))
                })
                .collect::<Result<_, DecodeError>>()?,
        ),
    })
}

/// A 64-bit FNV-1a fingerprint of field names, offsets aside: types (recursively, with enum
/// values and struct fields) and quantization. Two sides with the same hash encode values the
/// same way.
pub fn schema_hash(fields: &[FieldDesc]) -> u64 {
    let mut hash = Fnv::new();
    hash_fields(&mut hash, fields);
    hash.0
}

struct Fnv(u64);

impl Fnv {
    fn new() -> Self {
        Self(0xcbf2_9ce4_8422_2325)
    }
    fn bytes(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.0 ^= u64::from(b);
            self.0 = self.0.wrapping_mul(0x0100_0000_01b3);
        }
    }
    fn str(&mut self, s: &str) {
        self.bytes(&(s.len() as u64).to_le_bytes());
        self.bytes(s.as_bytes());
    }
    fn u64(&mut self, v: u64) {
        self.bytes(&v.to_le_bytes());
    }
}

fn hash_fields(hash: &mut Fnv, fields: &[FieldDesc]) {
    hash.u64(fields.len() as u64);
    for field in fields {
        hash.str(&field.name);
        hash_type(hash, &field.ty);
        match &field.meta.quantization {
            Some(q) => {
                hash.u64(1);
                hash.u64(q.min.to_bits());
                hash.u64(q.max.to_bits());
                hash.u64(u64::from(q.bits));
            }
            None => hash.u64(0),
        }
    }
}

fn hash_type(hash: &mut Fnv, ty: &TypeDesc) {
    hash.u64(ty.kind() as u64);
    match ty {
        TypeDesc::Enum(desc) => {
            hash.str(&desc.name);
            hash.u64(desc.values.len() as u64);
            for (name, value) in &desc.values {
                hash.str(name);
                hash.u64(*value as u64);
            }
        }
        TypeDesc::Struct(desc) => {
            hash.str(&desc.name);
            hash_fields(hash, &desc.fields);
        }
        TypeDesc::Array(element) => hash_type(hash, element),
        TypeDesc::FixedArray(element, count) => {
            hash_type(hash, element);
            hash.u64(*count as u64);
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::{EnumDesc, FieldMeta, StructDesc};

    #[test]
    fn bits_and_varints_round_trip() {
        let mut w = BitWriter::new();
        w.write_bits(0b101, 3);
        w.write_bool(true);
        w.write_bits(u64::MAX, 64);
        w.write_varint(300);
        w.write_signed_varint(-2);
        w.write_signed_varint(i64::MIN);
        w.write_f32(-1.5);
        w.write_bytes(b"hi");
        let bits = w.bit_len();
        let bytes = w.finish();
        assert_eq!(bytes.len(), bits.div_ceil(8));
        let mut r = BitReader::new(&bytes);
        assert_eq!(r.read_bits(3), Ok(0b101));
        assert_eq!(r.read_bool(), Ok(true));
        assert_eq!(r.read_bits(64), Ok(u64::MAX));
        assert_eq!(r.read_varint(), Ok(300));
        assert_eq!(r.read_signed_varint(), Ok(-2));
        assert_eq!(r.read_signed_varint(), Ok(i64::MIN));
        assert_eq!(r.read_f32(), Ok(-1.5));
        assert_eq!(r.read_bytes(), Ok(b"hi".to_vec()));
        assert!(r.remaining_bits() < 8);
        assert_eq!(
            BitReader::new(&[0x80]).read_varint(),
            Err(DecodeError::UnexpectedEnd)
        );
    }

    #[test]
    fn quantization_is_bounded_and_quaternions_stay_close() {
        for (value, bits) in [(0.0, 8), (3.3, 12), (-10.0, 10), (10.0, 16), (99.0, 4)] {
            let q = quantize_float(value, -10.0, 10.0, bits);
            assert!(q < (1 << bits));
            let back = dequantize_float(q, -10.0, 10.0, bits);
            let step = 20.0 / f64::from((1u32 << bits) - 1);
            assert!(
                (back - value.clamp(-10.0, 10.0)).abs() <= step / 2.0 + 1e-9,
                "{value} {bits} {back}"
            );
        }
        for q in [
            [0.0, 0.0, 0.0, 1.0],
            [0.5, -0.5, 0.5, -0.5],
            [0.2, 0.3, -0.1, 0.927],
            [-0.9, 0.1, 0.3, 0.2],
        ] {
            let len = q.iter().map(|c: &f32| c * c).sum::<f32>().sqrt();
            let q = q.map(|c| c / len);
            let mut w = BitWriter::new();
            write_quat(&mut w, q);
            assert_eq!(w.bit_len(), 2 + 3 * QUAT_COMPONENT_BITS as usize);
            let bytes = w.finish();
            let back = read_quat(&mut BitReader::new(&bytes)).unwrap();
            let dot: f32 = q.iter().zip(back).map(|(a, b)| a * b).sum();
            assert!(dot.abs() > 0.9999, "{q:?} -> {back:?}");
        }
    }

    #[test]
    fn reflected_values_round_trip_and_hash_their_schema() {
        let mood = Arc::new(EnumDesc {
            name: "Mood".into(),
            values: vec![("Calm".into(), 0), ("Angry".into(), 3)],
        });
        let quantized = FieldMeta {
            quantization: Some(Quantization {
                min: -10.0,
                max: 10.0,
                bits: 12,
            }),
            ..FieldMeta::default()
        };
        let stats = Arc::new(StructDesc {
            name: "Stats".into(),
            size: 32,
            align: 8,
            fields: vec![
                FieldDesc::new("title", TypeDesc::String, 0),
                FieldDesc {
                    meta: quantized.clone(),
                    ..FieldDesc::new("speed", TypeDesc::F32, 16)
                },
                FieldDesc::new("mood", TypeDesc::Enum(mood.clone()), 20),
            ],
        });
        let fields = vec![
            FieldDesc::new("stats", TypeDesc::Struct(stats.clone()), 0),
            FieldDesc::new("tags", TypeDesc::Array(Box::new(TypeDesc::String)), 32),
            FieldDesc::new(
                "corners",
                TypeDesc::FixedArray(Box::new(TypeDesc::I32), 3),
                48,
            ),
            FieldDesc::new("rotation", TypeDesc::Quat, 60),
            FieldDesc::new("owner", TypeDesc::Entity, 76),
        ];
        let values = [
            PropertyValue::Struct(vec![
                ("title".into(), PropertyValue::String("Hero".into())),
                ("speed".into(), PropertyValue::F32(2.5)),
                ("mood".into(), PropertyValue::Enum(3)),
            ]),
            PropertyValue::Array(vec![
                PropertyValue::String("a".into()),
                PropertyValue::String("".into()),
            ]),
            PropertyValue::Array(vec![
                PropertyValue::I32(-1),
                PropertyValue::I32(0),
                PropertyValue::I32(1 << 30),
            ]),
            PropertyValue::Quat([0.0, 0.0, 0.0, 1.0]),
            PropertyValue::Entity((7 << 32) | 9),
        ];
        let mut w = BitWriter::new();
        for (field, value) in fields.iter().zip(&values) {
            write_value(&mut w, &field.ty, value, field.meta.quantization.as_ref()).unwrap();
        }
        let bytes = w.finish();
        let mut r = BitReader::new(&bytes);
        for (field, value) in fields.iter().zip(&values) {
            let back = read_value(&mut r, &field.ty, field.meta.quantization.as_ref()).unwrap();
            match (value, &back) {
                (PropertyValue::Struct(a), PropertyValue::Struct(b)) => {
                    assert_eq!(a[0], b[0]);
                    assert_eq!(a[2], b[2]);
                    let (PropertyValue::F32(x), PropertyValue::F32(y)) = (&a[1].1, &b[1].1) else {
                        panic!()
                    };
                    assert!((x - y).abs() < 0.01, "quantized speed {y}");
                }
                _ => assert_eq!(value, &back, "{}", field.name),
            }
        }
        assert!(
            write_value(
                &mut BitWriter::new(),
                &TypeDesc::Enum(mood.clone()),
                &PropertyValue::Enum(5),
                None
            )
            .is_err()
        );

        let hash = schema_hash(&fields);
        assert_eq!(hash, schema_hash(&fields.clone()));
        let mut renamed = fields.clone();
        renamed[1].name = "labels".into();
        assert_ne!(hash, schema_hash(&renamed));
        let mut moved = fields.clone();
        moved[1].offset = 1000;
        assert_eq!(
            hash,
            schema_hash(&moved),
            "offsets don't affect the encoding"
        );
        let mut requantized = fields;
        if let TypeDesc::Struct(desc) = &mut requantized[0].ty {
            Arc::make_mut(desc).fields[1].meta.quantization = None;
        }
        assert_ne!(hash, schema_hash(&requantized));

        // Truncated input fails cleanly instead of panicking.
        for cut in 0..bytes.len() {
            let mut r = BitReader::new(&bytes[..cut]);
            let complete = requantized.iter().all(|field| {
                read_value(&mut r, &field.ty, field.meta.quantization.as_ref()).is_ok()
            });
            assert!(
                !complete || cut == bytes.len(),
                "cut at {cut} read everything"
            );
        }
        let mut huge = BitWriter::new();
        huge.write_varint(MAX_LENGTH + 1);
        let huge = huge.finish();
        assert!(read_value(&mut BitReader::new(&huge), &TypeDesc::String, None).is_err());
    }
}
