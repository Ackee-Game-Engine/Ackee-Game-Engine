//! `*.ackgeo`: a cluster DAG on disk, as a header and a page per entry.
//!
//! The header holds everything that has to be resident before a single cluster can be drawn —
//! the cluster descriptors, the groups, the roots and the page table — and nothing that is big.
//! A million-triangle statue is about sixteen thousand clusters at level 0 and a few thousand
//! above, so its header is a couple of megabytes and its geometry is a hundred.
//!
//! The geometry is in **pages** of [`PAGE_WORDS`] words, each written as its own pack entry
//! ([`page_name`]). Two things follow from that. A page is LZ4-compressed on its own, because
//! that is what `ackee_vfs`'s pack does to every entry, so streaming one page decompresses one
//! page. And a page is read by name through the VFS like any other file, on the I/O workers,
//! which is the whole of [`crate`]'s involvement in streaming: the renderer asks for
//! `page_name(asset, 7)` and gets bytes.
//!
//! Floats are stored bit for bit and every count is a `u32` little-endian, so a DAG written
//! twice from the same mesh is the same bytes.

use crate::dag::{Cluster, ClusterGroup, Page, VirtualGeometry};

pub const GEOMETRY_MAGIC: &[u8; 8] = b"ACKVGEO\0";
pub const GEOMETRY_VERSION: u32 = 1;

/// Words a page holds at most: 128 KiB, which is small enough that a page arriving late costs
/// one cluster's worth of detail for a frame and large enough that a fly-through asks for tens
/// of pages a second rather than thousands.
pub const PAGE_WORDS: usize = 32 * 1024;

/// Fields a [`Cluster`] is written as, which is also how many words one takes.
const CLUSTER_WORDS: usize = 22;

/// The suffix of a virtual geometry asset, beside the model it was built from.
pub const GEOMETRY_SUFFIX: &str = ".ackgeo";

/// The pack name of the virtual geometry cooked for a model: the model's name plus
/// [`GEOMETRY_SUFFIX`], the same shape as the convex hull cooked beside a model.
pub fn geometry_name(model: &str) -> String {
    format!("{model}{GEOMETRY_SUFFIX}")
}

/// The suffix of the proxy mesh cooked beside a virtual model.
pub const PROXY_SUFFIX: &str = ".proxy";

/// The screen-independent error, in the model's own units, the proxy is cut at.
///
/// A centimetre: fine enough that a collider, a light bake or a reflection of the model is the
/// shape a player sees, coarse enough that it is a mesh a machine holds all of rather than the
/// millions of triangles the file has.
pub const PROXY_ERROR: f32 = 0.01;

/// The pack name of the proxy mesh cooked for a model.
pub fn proxy_name(model: &str) -> String {
    format!("{model}{PROXY_SUFFIX}")
}

/// The pack name of a virtual geometry asset's page: the asset's name, `.p`, and the index.
pub fn page_name(asset: &str, page: u32) -> String {
    format!("{asset}.p{page}")
}

/// Whether these bytes are an `*.ackgeo` header.
pub fn is_geometry(bytes: &[u8]) -> bool {
    bytes.starts_with(GEOMETRY_MAGIC)
}

/// Serializes a DAG's header. The pages are written separately, with [`encode_page`].
pub fn encode(geometry: &VirtualGeometry) -> Vec<u8> {
    let mut w = Writer(Vec::new());
    w.0.extend_from_slice(GEOMETRY_MAGIC);
    w.u32(GEOMETRY_VERSION);
    w.u32(geometry.levels);
    w.u32(geometry.materials);
    w.u32(geometry.root_pages);
    w.u32(geometry.source_triangles);
    w.f32s(&geometry.bounds_min);
    w.f32s(&geometry.bounds_max);
    w.u32(geometry.clusters.len() as u32);
    w.u32(geometry.groups.len() as u32);
    w.u32(geometry.group_children.len() as u32);
    w.u32(geometry.roots.len() as u32);
    w.u32(geometry.pages.len() as u32);
    for cluster in &geometry.clusters {
        w.f32s(&cluster.center);
        w.f32(cluster.radius);
        w.f32s(&cluster.lod_center);
        w.f32(cluster.lod_radius);
        w.f32s(&cluster.cone_axis);
        w.f32(cluster.cone_cutoff);
        w.f32(cluster.error);
        w.f32(cluster.parent_error);
        w.u32(cluster.level);
        w.u32(cluster.page);
        w.u32(cluster.material);
        w.u32(cluster.group);
        w.u32(cluster.vertex_offset);
        w.u32(cluster.vertex_count);
        w.u32(cluster.triangle_offset);
        w.u32(cluster.triangle_count);
    }
    for group in &geometry.groups {
        w.u32(group.first_child);
        w.u32(group.child_count);
        w.f32(group.error);
    }
    geometry.group_children.iter().for_each(|&c| w.u32(c));
    geometry.roots.iter().for_each(|&r| w.u32(r));
    // The page table: how many words each page holds, which is what the reader checks a page's
    // bytes against and what the renderer reserves room for.
    geometry
        .pages
        .iter()
        .for_each(|page| w.u32(page.words.len() as u32));
    w.0
}

/// The header of a DAG, without its pages: what a loader keeps resident.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct GeometryHeader {
    pub clusters: Vec<Cluster>,
    pub groups: Vec<ClusterGroup>,
    pub group_children: Vec<u32>,
    pub roots: Vec<u32>,
    /// Words each page holds.
    pub pages: Vec<u32>,
    pub root_pages: u32,
    pub levels: u32,
    pub materials: u32,
    pub source_triangles: u32,
    pub bounds_min: [f32; 3],
    pub bounds_max: [f32; 3],
}

impl GeometryHeader {
    /// Clusters whose `error` is under `threshold` and whose `parent_error` is not, as
    /// [`VirtualGeometry::cut`] defines it.
    pub fn cut(&self, threshold: f32) -> Vec<u32> {
        (0..self.clusters.len() as u32)
            .filter(|&index| {
                let cluster = &self.clusters[index as usize];
                cluster.error <= threshold && cluster.parent_error > threshold
            })
            .collect()
    }

    /// The bytes a page's words take, which is what a read is checked against.
    pub fn page_bytes(&self, page: u32) -> usize {
        self.pages.get(page as usize).copied().unwrap_or(0) as usize * 4
    }
}

/// Deserializes a header written by [`encode`].
pub fn decode(bytes: &[u8]) -> Result<GeometryHeader, String> {
    let mut r = Reader(bytes);
    if r.take(8)? != GEOMETRY_MAGIC {
        return Err("not a virtual geometry asset".into());
    }
    let version = r.u32()?;
    if version != GEOMETRY_VERSION {
        return Err(format!(
            "virtual geometry version {version} is not supported (expected {GEOMETRY_VERSION}); cook the game again"
        ));
    }
    let mut header = GeometryHeader {
        levels: r.u32()?,
        materials: r.u32()?,
        root_pages: r.u32()?,
        source_triangles: r.u32()?,
        ..Default::default()
    };
    header.bounds_min = r.f32s()?;
    header.bounds_max = r.f32s()?;
    let clusters = r.u32()? as usize;
    let groups = r.u32()? as usize;
    let children = r.u32()? as usize;
    let roots = r.u32()? as usize;
    let pages = r.u32()? as usize;
    // Every count is checked against the bytes that are left before anything is allocated, so a
    // truncated or hostile file cannot ask for a gigabyte of clusters.
    let wanted = clusters * CLUSTER_WORDS * 4 + groups * 12 + (children + roots + pages) * 4;
    if wanted != r.0.len() {
        return Err(format!(
            "virtual geometry is truncated or has trailing bytes ({} left, {wanted} wanted)",
            r.0.len()
        ));
    }
    header.clusters = (0..clusters)
        .map(|_| {
            Ok(Cluster {
                center: r.f32s()?,
                radius: r.f32()?,
                lod_center: r.f32s()?,
                lod_radius: r.f32()?,
                cone_axis: r.f32s()?,
                cone_cutoff: r.f32()?,
                error: r.f32()?,
                parent_error: r.f32()?,
                level: r.u32()?,
                page: r.u32()?,
                material: r.u32()?,
                group: r.u32()?,
                vertex_offset: r.u32()?,
                vertex_count: r.u32()?,
                triangle_offset: r.u32()?,
                triangle_count: r.u32()?,
            })
        })
        .collect::<Result<_, String>>()?;
    header.groups = (0..groups)
        .map(|_| {
            Ok(ClusterGroup {
                first_child: r.u32()?,
                child_count: r.u32()?,
                error: r.f32()?,
            })
        })
        .collect::<Result<_, String>>()?;
    header.group_children = (0..children).map(|_| r.u32()).collect::<Result<_, _>>()?;
    header.roots = (0..roots).map(|_| r.u32()).collect::<Result<_, _>>()?;
    header.pages = (0..pages).map(|_| r.u32()).collect::<Result<_, _>>()?;

    // Everything the header names has to be inside the header, or a shader would read past a
    // buffer on the strength of a number from a file.
    for (at, cluster) in header.clusters.iter().enumerate() {
        if cluster.page as usize >= header.pages.len() {
            return Err(format!("cluster {at} names page {}", cluster.page));
        }
        let words = header.pages[cluster.page as usize] as usize;
        let vertices = cluster.vertex_count as usize * crate::VERTEX_FLOATS;
        let triangles = (cluster.triangle_count as usize * 3).div_ceil(4);
        if cluster.vertex_offset as usize + vertices > words
            || cluster.triangle_offset as usize + triangles > words
        {
            return Err(format!("cluster {at} reaches past its page"));
        }
        if cluster.vertex_count as usize > crate::dag::MAX_CLUSTER_VERTICES
            || cluster.triangle_count as usize > crate::dag::MAX_CLUSTER_TRIANGLES
        {
            return Err(format!("cluster {at} is over the cluster limits"));
        }
        if cluster.group != crate::dag::NO_GROUP && cluster.group as usize >= header.groups.len() {
            return Err(format!("cluster {at} names group {}", cluster.group));
        }
    }
    for (at, group) in header.groups.iter().enumerate() {
        if group.first_child as usize + group.child_count as usize > header.group_children.len() {
            return Err(format!("group {at} reaches past the children"));
        }
    }
    for &index in header.group_children.iter().chain(&header.roots) {
        if index as usize >= header.clusters.len() {
            return Err(format!("cluster {index} does not exist"));
        }
    }
    if header
        .pages
        .iter()
        .any(|&words| words as usize > PAGE_WORDS)
    {
        return Err("a page is over the page size".into());
    }
    Ok(header)
}

/// Serializes one page, which becomes its own pack entry.
pub fn encode_page(page: &Page) -> Vec<u8> {
    page.words.iter().flat_map(|w| w.to_le_bytes()).collect()
}

/// Reads a page back, checking it is the length the header said.
pub fn decode_page(bytes: &[u8], words: usize) -> Result<Vec<u32>, String> {
    if bytes.len() != words * 4 {
        return Err(format!(
            "a page of {words} words came back as {} bytes",
            bytes.len()
        ));
    }
    Ok(bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|&b| u32::from_le_bytes(b))
        .collect())
}

struct Writer(Vec<u8>);

impl Writer {
    fn u32(&mut self, value: u32) {
        self.0.extend_from_slice(&value.to_le_bytes());
    }

    fn f32(&mut self, value: f32) {
        self.0.extend_from_slice(&value.to_le_bytes());
    }

    fn f32s(&mut self, values: &[f32]) {
        values.iter().for_each(|&value| self.f32(value));
    }
}

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, count: usize) -> Result<&'a [u8], String> {
        if self.0.len() < count {
            return Err("virtual geometry is truncated".into());
        }
        let (head, rest) = self.0.split_at(count);
        self.0 = rest;
        Ok(head)
    }

    fn u32(&mut self) -> Result<u32, String> {
        Ok(u32::from_le_bytes(
            self.take(4)?.try_into().expect("four bytes"),
        ))
    }

    fn f32(&mut self) -> Result<f32, String> {
        Ok(f32::from_le_bytes(
            self.take(4)?.try_into().expect("four bytes"),
        ))
    }

    fn f32s(&mut self) -> Result<[f32; 3], String> {
        Ok([self.f32()?, self.f32()?, self.f32()?])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dag::Part;
    use crate::{Mesh, Vertex};

    fn grid(n: usize) -> Mesh {
        let mut mesh = Mesh::default();
        for z in 0..=n {
            for x in 0..=n {
                let (u, v) = (x as f32 / n as f32, z as f32 / n as f32);
                mesh.vertices.push(Vertex {
                    position: [x as f32, (u * 5.0).sin() * (v * 5.0).cos(), z as f32],
                    normal: [0.0, 1.0, 0.0],
                    uv: [u, v],
                    tangent: [1.0, 0.0, 0.0, 1.0],
                    uv1: [u, v],
                });
            }
        }
        let row = (n + 1) as u32;
        for z in 0..n as u32 {
            for x in 0..n as u32 {
                let a = z * row + x;
                mesh.indices
                    .extend_from_slice(&[a, a + row, a + row + 1, a, a + row + 1, a + 1]);
            }
        }
        mesh
    }

    fn built() -> VirtualGeometry {
        crate::build(&[Part {
            mesh: grid(48),
            material: 0,
        }])
        .expect("a DAG")
    }

    #[test]
    fn a_header_round_trips() {
        let dag = built();
        let header = decode(&encode(&dag)).expect("a header");
        assert_eq!(header.clusters, dag.clusters);
        assert_eq!(header.groups, dag.groups);
        assert_eq!(header.group_children, dag.group_children);
        assert_eq!(header.roots, dag.roots);
        assert_eq!(header.levels, dag.levels);
        assert_eq!(header.materials, dag.materials);
        assert_eq!(header.root_pages, dag.root_pages);
        assert_eq!(header.source_triangles, dag.source_triangles);
        assert_eq!(header.bounds_min, dag.bounds_min);
        assert_eq!(header.bounds_max, dag.bounds_max);
        assert_eq!(
            header.pages,
            dag.pages
                .iter()
                .map(|page| page.words.len() as u32)
                .collect::<Vec<u32>>()
        );
        // The cut a threshold names is the same read back as it was built.
        for threshold in [0.0, 0.01, 0.5, f32::MAX / 2.0] {
            assert_eq!(header.cut(threshold), dag.cut(threshold));
        }
    }

    #[test]
    fn pages_round_trip() {
        let dag = built();
        for (index, page) in dag.pages.iter().enumerate() {
            let bytes = encode_page(page);
            assert_eq!(bytes.len(), page.words.len() * 4);
            assert_eq!(
                decode_page(&bytes, page.words.len()).expect("a page"),
                page.words
            );
            assert!(decode_page(&bytes, page.words.len() + 1).is_err());
            assert_eq!(
                page_name("statue.ackgeo", index as u32),
                format!("statue.ackgeo.p{index}")
            );
        }
    }

    #[test]
    fn the_same_dag_always_encodes_the_same_bytes() {
        let once = encode(&built());
        let again = encode(&built());
        assert_eq!(once, again);
        assert!(is_geometry(&once));
    }

    #[test]
    fn a_broken_file_is_an_error_and_not_a_panic() {
        let bytes = encode(&built());
        assert!(decode(b"nonsense").is_err());
        assert!(decode(&bytes[..bytes.len() - 4]).is_err());
        let mut trailing = bytes.clone();
        trailing.push(0);
        assert!(decode(&trailing).is_err());
        // A version bump has to be a clear message rather than a misread file.
        let mut wrong_version = bytes.clone();
        wrong_version[8..12].copy_from_slice(&99u32.to_le_bytes());
        assert!(
            decode(&wrong_version)
                .expect_err("a version error")
                .contains("cook the game again")
        );
        // A cluster pointing past its page must be caught here, not by a shader.
        let mut past = bytes.clone();
        // The header is the magic, five counts, the bounds and five more counts; the first
        // cluster's `vertex_offset` is its nineteenth word.
        let cluster = 8 + 5 * 4 + 24 + 5 * 4;
        past[cluster + 18 * 4..cluster + 19 * 4].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(decode(&past).is_err());
    }
}
