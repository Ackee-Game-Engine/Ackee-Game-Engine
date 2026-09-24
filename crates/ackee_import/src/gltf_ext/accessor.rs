//! Reading accessors of any component type, and writing decoded values back as new ones.

use serde_json::{Value, json};

use super::{Document, array, usize_field};

pub(super) const BYTE: u64 = 5120;
pub(super) const UNSIGNED_BYTE: u64 = 5121;
pub(super) const SHORT: u64 = 5122;
pub(super) const UNSIGNED_SHORT: u64 = 5123;
pub(super) const UNSIGNED_INT: u64 = 5125;
pub(super) const FLOAT: u64 = 5126;

/// What an accessor holds, without where.
#[derive(Debug, Clone, Copy)]
pub(super) struct Layout {
    pub component_type: u64,
    pub components: usize,
    pub normalized: bool,
    pub count: usize,
}

impl Layout {
    pub(super) fn of(document: &Document, index: usize) -> Result<Self, String> {
        let accessor = array(&document.json, "accessors")
            .get(index)
            .ok_or_else(|| format!("there is no accessor {index}"))?;
        let component_type = accessor
            .get("componentType")
            .and_then(Value::as_u64)
            .ok_or_else(|| format!("accessor {index} has no componentType"))?;
        component_size(component_type).ok_or_else(|| {
            format!("accessor {index} has an unknown componentType {component_type}")
        })?;
        let components = accessor
            .get("type")
            .and_then(Value::as_str)
            .and_then(type_components)
            .ok_or_else(|| format!("accessor {index} has no type glTF names"))?;
        Ok(Self {
            component_type,
            components,
            normalized: accessor
                .get("normalized")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            count: usize_field(accessor, "count")
                .ok_or_else(|| format!("accessor {index} has no count"))?,
        })
    }

    fn element_size(self) -> usize {
        component_size(self.component_type).unwrap_or(4) * self.components
    }
}

pub(super) fn component_size(component_type: u64) -> Option<usize> {
    Some(match component_type {
        BYTE | UNSIGNED_BYTE => 1,
        SHORT | UNSIGNED_SHORT => 2,
        UNSIGNED_INT | FLOAT => 4,
        _ => return None,
    })
}

fn type_components(kind: &str) -> Option<usize> {
    Some(match kind {
        "SCALAR" => 1,
        "VEC2" => 2,
        "VEC3" => 3,
        "VEC4" | "MAT2" => 4,
        "MAT3" => 9,
        "MAT4" => 16,
        _ => return None,
    })
}

/// Every value of an accessor as floats, normalized integers mapped to [0, 1] or [-1, 1] as
/// the glTF specification defines, and sparse substitutions applied.
pub(super) fn read(document: &Document, index: usize) -> Result<(Layout, Vec<f32>), String> {
    let layout = Layout::of(document, index)?;
    let accessor = &document.json["accessors"][index];
    let size = component_size(layout.component_type).expect("checked by Layout::of");
    let element = layout.element_size();
    let mut values = vec![0.0; layout.count * layout.components];
    if let Some(view) = usize_field(accessor, "bufferView") {
        let bytes = document.view(view)?;
        let stride = usize_field(&document.json["bufferViews"][view], "byteStride")
            .filter(|&stride| stride > 0)
            .unwrap_or(element);
        let offset = usize_field(accessor, "byteOffset").unwrap_or(0);
        if layout.count > 0 {
            let end = offset + (layout.count - 1) * stride + element;
            if end > bytes.len() {
                return Err(format!(
                    "accessor {index} runs past the end of its bufferView"
                ));
            }
        }
        for (i, value) in values.iter_mut().enumerate() {
            let (vertex, component) = (i / layout.components, i % layout.components);
            *value = scalar(bytes, offset + vertex * stride + component * size, layout);
        }
    }
    if let Some(sparse) = accessor.get("sparse") {
        let count = usize_field(sparse, "count").unwrap_or(0);
        let indices = &sparse["indices"];
        let index_type = indices
            .get("componentType")
            .and_then(Value::as_u64)
            .unwrap_or(UNSIGNED_INT);
        let index_size = component_size(index_type)
            .ok_or_else(|| format!("accessor {index} has sparse indices of no known type"))?;
        let index_bytes = document.view(usize_field(indices, "bufferView").unwrap_or(0))?;
        let index_offset = usize_field(indices, "byteOffset").unwrap_or(0);
        let value_source = &sparse["values"];
        let value_bytes = document.view(usize_field(value_source, "bufferView").unwrap_or(0))?;
        let value_offset = usize_field(value_source, "byteOffset").unwrap_or(0);
        let index_layout = Layout {
            component_type: index_type,
            components: 1,
            normalized: false,
            count,
        };
        if index_offset + count * index_size > index_bytes.len()
            || value_offset + count * element > value_bytes.len()
        {
            return Err(format!(
                "accessor {index}'s sparse data runs past its bufferViews"
            ));
        }
        for j in 0..count {
            let target = scalar(index_bytes, index_offset + j * index_size, index_layout) as usize;
            if target >= layout.count {
                return Err(format!(
                    "accessor {index} has a sparse index past its count"
                ));
            }
            for c in 0..layout.components {
                values[target * layout.components + c] =
                    scalar(value_bytes, value_offset + j * element + c * size, layout);
            }
        }
    }
    Ok((layout, values))
}

/// One component at `at`, widened as `layout` says.
fn scalar(bytes: &[u8], at: usize, layout: Layout) -> f32 {
    let normalized = layout.normalized;
    match layout.component_type {
        BYTE => {
            let v = f32::from(bytes[at] as i8);
            if normalized { (v / 127.0).max(-1.0) } else { v }
        }
        UNSIGNED_BYTE => {
            let v = f32::from(bytes[at]);
            if normalized { v / 255.0 } else { v }
        }
        SHORT => {
            let v = f32::from(i16::from_le_bytes([bytes[at], bytes[at + 1]]));
            if normalized {
                (v / 32767.0).max(-1.0)
            } else {
                v
            }
        }
        UNSIGNED_SHORT => {
            let v = f32::from(u16::from_le_bytes([bytes[at], bytes[at + 1]]));
            if normalized { v / 65535.0 } else { v }
        }
        UNSIGNED_INT => {
            u32::from_le_bytes(bytes[at..at + 4].try_into().expect("four bytes")) as f32
        }
        _ => f32::from_le_bytes(bytes[at..at + 4].try_into().expect("four bytes")),
    }
}

/// Points accessor `index` at `values`, written as `component_type` in a new buffer view,
/// dense and with no byte offset. Floats get fresh bounds, which glTF requires of positions
/// and which the quantized or compressed originals only had in their own units. A float
/// accessor is never normalized.
pub(super) fn write(
    document: &mut Document,
    index: usize,
    values: &[f32],
    components: usize,
    component_type: u64,
) {
    let size = component_size(component_type).expect("a known component type");
    let element = size * components;
    // Vertex attributes start every element on four bytes.
    let stride = element.next_multiple_of(4);
    let count = values.len() / components.max(1);
    let mut bytes = Vec::with_capacity(count * stride);
    for vertex in values.chunks(components.max(1)) {
        for &value in vertex {
            match component_type {
                BYTE => bytes.push(value.round().clamp(-128.0, 127.0) as i8 as u8),
                UNSIGNED_BYTE => bytes.push(value.round().clamp(0.0, 255.0) as u8),
                SHORT => bytes.extend_from_slice(
                    &(value.round().clamp(-32768.0, 32767.0) as i16).to_le_bytes(),
                ),
                UNSIGNED_SHORT => bytes
                    .extend_from_slice(&(value.round().clamp(0.0, 65535.0) as u16).to_le_bytes()),
                UNSIGNED_INT => {
                    bytes.extend_from_slice(&(value.round().max(0.0) as u32).to_le_bytes())
                }
                _ => bytes.extend_from_slice(&value.to_le_bytes()),
            }
        }
        bytes.resize(bytes.len() + stride - element, 0);
    }
    let view = document.push_view(&bytes, (stride != element).then_some(stride));

    let accessor = document.json["accessors"][index]
        .as_object_mut()
        .expect("an accessor is an object");
    accessor.insert("bufferView".into(), json!(view));
    accessor.remove("byteOffset");
    accessor.remove("sparse");
    accessor.insert("count".into(), json!(count));
    accessor.insert("componentType".into(), json!(component_type));
    if component_type == FLOAT {
        accessor.remove("normalized");
        let mut min = vec![f32::INFINITY; components];
        let mut max = vec![f32::NEG_INFINITY; components];
        for vertex in values.chunks(components.max(1)) {
            for (c, &value) in vertex.iter().enumerate() {
                min[c] = min[c].min(value);
                max[c] = max[c].max(value);
            }
        }
        if count == 0 {
            min.fill(0.0);
            max.fill(0.0);
        }
        accessor.insert("min".into(), json!(min));
        accessor.insert("max".into(), json!(max));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalized_integers_widen_as_the_specification_says() {
        let layout = |component_type| Layout {
            component_type,
            components: 1,
            normalized: true,
            count: 1,
        };
        assert_eq!(scalar(&[0x81], 0, layout(BYTE)), -1.0);
        assert_eq!(scalar(&[0x80], 0, layout(BYTE)), -1.0);
        assert_eq!(scalar(&[255], 0, layout(UNSIGNED_BYTE)), 1.0);
        assert_eq!(scalar(&32767i16.to_le_bytes(), 0, layout(SHORT)), 1.0);
        assert_eq!(scalar(&[0, 0], 0, layout(UNSIGNED_SHORT)), 0.0);
        let plain = Layout {
            normalized: false,
            ..layout(SHORT)
        };
        assert_eq!(scalar(&(-300i16).to_le_bytes(), 0, plain), -300.0);
    }
}
