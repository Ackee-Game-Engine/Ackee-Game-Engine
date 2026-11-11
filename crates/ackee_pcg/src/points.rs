//! Points with attributes, and what a graph places.

use std::collections::BTreeMap;

use crate::graph::Place;

/// One point, in world metres.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Point {
    pub position: [f32; 3],
    /// Radians around +Y.
    pub yaw: f32,
    /// Radians from upright, and the direction it leans (radians around +Y).
    pub tilt: f32,
    pub lean: f32,
    pub scale: f32,
    pub density: f32,
    /// Degrees: the ground's (or the mesh's) slope under it.
    pub slope: f32,
    /// Which point it is ([`crate::random::key`]): hand edits and its own draws go by it.
    pub key: u64,
}

impl Point {
    pub fn at(position: [f32; 3], key: u64) -> Self {
        Self {
            position,
            yaw: 0.0,
            tilt: 0.0,
            lean: 0.0,
            scale: 1.0,
            density: 1.0,
            slope: 0.0,
            key,
        }
    }
}

/// The attributes every point has, by the names filters read them by.
pub const BUILT_IN: [&str; 9] = [
    "x", "y", "z", "yaw", "tilt", "scale", "density", "slope", "height",
];

/// A set of points with named attributes beside the built-in ones (one value per point).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Points {
    pub points: Vec<Point>,
    pub attributes: BTreeMap<String, Vec<f32>>,
}

impl Points {
    pub fn new(points: Vec<Point>) -> Self {
        Self {
            points,
            attributes: BTreeMap::new(),
        }
    }

    pub fn len(&self) -> usize {
        self.points.len()
    }

    pub fn is_empty(&self) -> bool {
        self.points.is_empty()
    }

    /// A point's attribute: a built-in one (`x`, `y` or `height`, `z`, `yaw` and `tilt` in
    /// degrees, `scale`, `density`, `slope`), or a named one (0 where it was never set).
    pub fn get(&self, name: &str, i: usize) -> f32 {
        let p = &self.points[i];
        match name {
            "x" => p.position[0],
            "y" | "height" => p.position[1],
            "z" => p.position[2],
            "yaw" => p.yaw.to_degrees(),
            "tilt" => p.tilt.to_degrees(),
            "scale" => p.scale,
            "density" => p.density,
            "slope" => p.slope,
            other => self.attributes.get(other).map_or(0.0, |v| v[i]),
        }
    }

    /// Sets a named attribute of a point (the column made, zeroed, the first time).
    pub fn set(&mut self, name: &str, i: usize, value: f32) {
        let len = self.points.len();
        let column = match self.attributes.get_mut(name) {
            Some(column) => column,
            None => self.attributes.entry(name.to_owned()).or_default(),
        };
        // Points added since the column was made read 0.
        column.resize(len, 0.0);
        column[i] = value;
    }

    /// Sets a named attribute of every point, from `values` (one a point).
    pub fn set_all(&mut self, name: &str, values: impl IntoIterator<Item = f32>) {
        let mut column: Vec<f32> = values.into_iter().collect();
        column.resize(self.points.len(), 0.0);
        self.attributes.insert(name.to_owned(), column);
    }

    /// Keeps the points `keep` says, with their attributes.
    pub fn retain(&mut self, keep: &[bool]) {
        let mut it = keep.iter();
        self.points.retain(|_| *it.next().expect("a flag a point"));
        for column in self.attributes.values_mut() {
            let mut it = keep.iter();
            column.retain(|_| *it.next().expect("a flag a point"));
        }
    }

    /// Adds another set's points after these, attributes matched by name (zero where one side
    /// lacks a column).
    pub fn extend(&mut self, other: &Points) {
        let (before, added) = (self.points.len(), other.points.len());
        for name in other.attributes.keys() {
            self.attributes
                .entry(name.clone())
                .or_insert_with(|| vec![0.0; before]);
        }
        for (name, column) in &mut self.attributes {
            match other.attributes.get(name) {
                Some(values) => column.extend_from_slice(values),
                None => column.extend(std::iter::repeat_n(0.0, added)),
            }
        }
        self.points.extend_from_slice(&other.points);
    }

    /// The points `order` names, in that order, with their attributes.
    pub fn select(&self, order: &[usize]) -> Points {
        Points {
            points: order.iter().map(|&i| self.points[i]).collect(),
            attributes: self
                .attributes
                .iter()
                .map(|(k, v)| (k.clone(), order.iter().map(|&i| v[i]).collect()))
                .collect(),
        }
    }
}

/// Something a graph placed.
#[derive(Debug, Clone, PartialEq)]
pub struct Instance {
    /// The point's key: what a hand edit names it by.
    pub key: u64,
    pub place: Place,
    pub position: [f32; 3],
    pub yaw: f32,
    pub tilt: f32,
    pub lean: f32,
    pub scale: f32,
}

impl Instance {
    /// Its rotation as an entity's Euler angles in degrees (X, Y, Z), as the scatter writes
    /// its props: the lean split between X and Z, the yaw around Y.
    pub fn euler_degrees(&self) -> [f32; 3] {
        let tilt = self.tilt.to_degrees();
        [
            tilt * libm::cosf(self.lean),
            self.yaw.to_degrees(),
            tilt * libm::sinf(self.lean),
        ]
    }

    fn write(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(&self.key.to_le_bytes());
        let (kind, path) = match &self.place {
            Place::Prefab(p) => (0u8, p),
            Place::Mesh(p) => (1u8, p),
        };
        out.push(kind);
        out.extend_from_slice(&(path.len() as u32).to_le_bytes());
        out.extend_from_slice(path.as_bytes());
        for v in self
            .position
            .iter()
            .chain(&[self.yaw, self.tilt, self.lean, self.scale])
        {
            out.extend_from_slice(&v.to_bits().to_le_bytes());
        }
    }
}

/// One cell's instances, in the order the graph placed them.
#[derive(Debug, Clone, PartialEq)]
pub struct CellOutput {
    pub cell: (i32, i32),
    pub instances: Vec<Instance>,
}

impl CellOutput {
    /// Its bytes: what "byte-identical" compares.
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(16 + self.instances.len() * 64);
        out.extend_from_slice(&self.cell.0.to_le_bytes());
        out.extend_from_slice(&self.cell.1.to_le_bytes());
        out.extend_from_slice(&(self.instances.len() as u32).to_le_bytes());
        for instance in &self.instances {
            instance.write(&mut out);
        }
        out
    }

    /// An FNV-1a hash of its bytes.
    pub fn hash(&self) -> u64 {
        fnv64(&self.to_bytes())
    }
}

/// An FNV-1a hash of every cell's bytes, in order.
pub fn hash_cells(cells: &[CellOutput]) -> u64 {
    let mut bytes = Vec::new();
    for cell in cells {
        bytes.extend_from_slice(&cell.to_bytes());
    }
    fnv64(&bytes)
}

pub fn fnv64(bytes: &[u8]) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    for &b in bytes {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}
