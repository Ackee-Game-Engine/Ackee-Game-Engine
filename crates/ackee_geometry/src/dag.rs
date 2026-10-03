//! The cluster DAG: levels of clusters over one mesh, each level half the triangles of the one
//! below it.
//!
//! # How a level is built
//!
//! Level 0 is the mesh cut into clusters of at most [`MAX_CLUSTER_VERTICES`] vertices and
//! [`MAX_CLUSTER_TRIANGLES`] triangles — the same cut and the same limits as a meshlet, by the
//! same partitioner ([`ackee_core::spatial::partition`]).
//!
//! Every level after that:
//!
//! 1. **Group.** Neighbouring clusters are gathered into groups of up to [`MAX_GROUP`],
//!    greedily, by how many edges they share. Sharing edges is what matters and not nearness:
//!    a group's boundary is locked, so a group that is a compact patch has little locked and
//!    simplifies well, while a group that is a string of clusters is nearly all boundary and
//!    barely simplifies at all. Clusters that share no edge with anything left — a mesh in
//!    disconnected pieces — are each a group of one, which is where the levels stop.
//! 2. **Simplify.** The group's triangles become one mesh, the vertices on its outer boundary
//!    are locked, and [`fn@crate::simplify`] halves the triangles.
//! 3. **Re-split.** The simplified mesh is cut into clusters again, which is the next level.
//!    Halving a group of four to eight clusters gives two to four, so the cluster count halves
//!    per level and a mesh of two million triangles is about fourteen levels deep.
//! 4. **Record the error.** Every cluster the group produced gets
//!    `error = max(children's errors, the simplification's)`, so the error is monotonic
//!    towards the root by construction rather than by luck.
//!
//! That repeats until the level stops shrinking: the fewest clusters the limits allow (two for
//! a closed surface, whose last halving lands on the 64-vertex limit), the border of an open
//! mesh, which is locked at every level, or a mesh in disconnected pieces, which has a root per
//! piece. The result is a handful of roots rather than exactly one, and nothing downstream
//! minds — the traversal starts from every root there is.
//!
//! # Materials
//!
//! A cluster is drawn with one material, so clusters are only ever grouped with clusters of the
//! same material and the DAG is really one DAG per material, built in the same arrays. A model
//! of three materials has three roots at its top level. Nothing downstream cares: the traversal
//! starts from every root there is.
//!
//! # Pages
//!
//! Cluster *descriptors* are small and always resident. Cluster *geometry* — the vertices and
//! the local triangle indices — is packed into [`PAGE_WORDS`]-word pages, which is what streams
//! ([`crate::format`]). Clusters are laid into pages from the top level down, so page 0 holds
//! the roots: those load with the model and the rest follow the camera.

use std::collections::BTreeMap;

use ackee_core::spatial::{Bounds, partition};
use glam::Vec3;

use crate::format::PAGE_WORDS;
use crate::{Mesh, Vertex};

/// Vertices a cluster holds at most, which is a meshlet's limit
/// ([`ackee_asset::meshlets::MESHLET_MAX_VERTICES`](../../ackee_asset/meshlets/constant.MESHLET_MAX_VERTICES.html)):
/// large clusters go through the meshlet pipeline, so they have to be meshlets.
pub const MAX_CLUSTER_VERTICES: usize = 64;
/// Triangles a cluster holds at most, again a meshlet's limit.
pub const MAX_CLUSTER_TRIANGLES: usize = 124;

/// Clusters a group holds at most. Eight clusters of 124 triangles is about a thousand
/// triangles, which is a mesh the simplifier gets through quickly and large enough that halving
/// it has somewhere to take material from.
pub const MAX_GROUP: usize = 8;

/// Levels a DAG has at most. A level at least halves the cluster count, so 32 covers a mesh of
/// any size a machine could hold; the cap is only here so a simplifier that stalled could never
/// spin.
const MAX_LEVELS: u32 = 32;

/// What a cluster with no parent's error is: no threshold is above it, so a root is never
/// expanded past.
pub const NO_PARENT_ERROR: f32 = f32::MAX;

/// What [`Cluster::group`] holds for a cluster with nothing to expand to.
pub const NO_GROUP: u32 = u32::MAX;

/// One cluster of the DAG.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Cluster {
    /// A sphere containing every vertex, in the mesh's own space. The traversal projects the
    /// error against this sphere's distance to the camera.
    pub center: [f32; 3],
    pub radius: f32,
    /// The cone containing every triangle normal, as [`crate::Mesh`]-space axis and cutoff —
    /// the same test a meshlet's cone is (`meshlet_cone_culled` in `common/meshlet.wgsl`).
    pub cone_axis: [f32; 3],
    pub cone_cutoff: f32,
    /// The sphere the cluster's **error** is measured against, which is the sphere of the
    /// whole group that produced it rather than the cluster's own.
    ///
    /// This is what makes a cut consistent. Whether a cluster is fine enough is decided by
    /// projecting its error onto the screen, and every cluster a group produced has to reach
    /// the same answer — if one of them were expanded and its neighbour were not, the boundary
    /// between them would be interior to the group, where nothing was locked, and there would
    /// be a crack. Sharing the error is not enough: a shared *distance* is needed too, so the
    /// sphere is the group's.
    ///
    /// The spheres nest — a group's contains its children's — which is what makes the
    /// projected error monotonic towards the root as well as the error itself. Without that,
    /// a parent group could project *below* a child's and the traversal would stop at a level
    /// it had already decided was too coarse.
    pub lod_center: [f32; 3],
    pub lod_radius: f32,
    /// How far this cluster's geometry has drifted from the source mesh, in the mesh's own
    /// units: the largest of the simplification that produced it and the errors of the
    /// clusters it replaced. Zero at level 0, which holds the source triangles themselves.
    pub error: f32,
    /// The error of the clusters *this* one would be replaced by going one level coarser, or
    /// [`NO_PARENT_ERROR`] at the root. A cut is every cluster whose `error` is under the
    /// threshold and whose `parent_error` is not, which is what the CPU mirror and the proxy
    /// cut use; the GPU finds the same cut by walking down from the roots instead.
    pub parent_error: f32,
    /// 0 for the source clusters, counting up towards the root.
    pub level: u32,
    /// The page holding this cluster's geometry.
    pub page: u32,
    /// The material this cluster is drawn with: an index into the asset's own material list,
    /// which the loader maps onto engine materials.
    pub material: u32,
    /// The group whose children this cluster expands to, or [`NO_GROUP`] at level 0. Every
    /// cluster a group produced names that group, so expanding any one of them means the same
    /// thing — which is why the traversal claims a group rather than a cluster.
    pub group: u32,
    /// Where the cluster's vertices start inside its page, counted in words.
    pub vertex_offset: u32,
    pub vertex_count: u32,
    /// Where its triangle indices start inside its page, counted in words (four one-byte local
    /// indices each, as the meshlet tables are packed).
    pub triangle_offset: u32,
    pub triangle_count: u32,
}

/// The clusters one simplification replaced: what a cluster of the level above expands to.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ClusterGroup {
    /// Where this group's children start in [`VirtualGeometry::group_children`].
    pub first_child: u32,
    pub child_count: u32,
    /// The error every cluster the group produced carries, kept here too so the traversal can
    /// test a group without reading a cluster.
    pub error: f32,
}

/// One page of cluster geometry: vertices and packed triangle indices, [`PAGE_WORDS`] words at
/// most.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Page {
    pub words: Vec<u32>,
}

/// A built DAG, ready to be written as an `*.ackgeo` file.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct VirtualGeometry {
    /// Every cluster, ordered from the top level down — so the roots come first and page 0
    /// holds them.
    pub clusters: Vec<Cluster>,
    pub groups: Vec<ClusterGroup>,
    /// The groups' children, in runs named by [`ClusterGroup::first_child`].
    pub group_children: Vec<u32>,
    pub pages: Vec<Page>,
    /// Pages holding the top level, which are pages `0..root_pages` and load with the model.
    pub root_pages: u32,
    /// The top level's clusters, which is where a traversal starts.
    pub roots: Vec<u32>,
    /// Levels the DAG has, at least one.
    pub levels: u32,
    /// The whole mesh's bounds.
    pub bounds_min: [f32; 3],
    pub bounds_max: [f32; 3],
    /// Materials the clusters reference, which is [`Part::material`] over the parts built.
    pub materials: u32,
    /// Triangles at level 0, which is the source mesh's count.
    pub source_triangles: u32,
}

impl VirtualGeometry {
    /// Clusters whose `error` is under `threshold` and whose `parent_error` is not: the cut a
    /// threshold names, found by testing every cluster rather than by walking down from the
    /// roots.
    ///
    /// This is the definition the GPU traversal has to agree with, and what the proxy cut, the
    /// acceleration structure and the tests are taken from. Linear in the DAG, which is why
    /// nothing does it per frame.
    pub fn cut(&self, threshold: f32) -> Vec<u32> {
        (0..self.clusters.len() as u32)
            .filter(|&index| {
                let cluster = &self.clusters[index as usize];
                cluster.error <= threshold && cluster.parent_error > threshold
            })
            .collect()
    }

    /// A cluster's triangles as `(a, b, c)` triples of vertex indices into its own page, for
    /// tools and tests.
    pub fn triangles_of(&self, cluster: &Cluster) -> Vec<[u32; 3]> {
        let page = &self.pages[cluster.page as usize];
        (0..cluster.triangle_count as usize)
            .map(|t| {
                std::array::from_fn(|corner| {
                    let at = t * 3 + corner;
                    let word = page.words[cluster.triangle_offset as usize + at / 4];
                    (word >> ((at % 4) * 8)) & 0xff
                })
            })
            .collect()
    }

    /// A cluster's vertices, read back out of its page.
    pub fn vertices_of(&self, cluster: &Cluster) -> Vec<Vertex> {
        let page = &self.pages[cluster.page as usize];
        let floats: Vec<f32> = page.words[cluster.vertex_offset as usize..]
            [..cluster.vertex_count as usize * crate::VERTEX_FLOATS]
            .iter()
            .map(|&word| f32::from_bits(word))
            .collect();
        floats
            .as_chunks::<{ crate::VERTEX_FLOATS }>()
            .0
            .iter()
            .map(|floats| Vertex::from_floats(floats))
            .collect()
    }

    /// The world positions of a cluster's triangles, which is what a watertightness check
    /// compares between levels.
    pub fn world_triangles(&self, cluster: &Cluster) -> Vec<[[f32; 3]; 3]> {
        let vertices = self.vertices_of(cluster);
        self.triangles_of(cluster)
            .iter()
            .map(|t| t.map(|i| vertices[i as usize].position))
            .collect()
    }
}

impl VirtualGeometry {
    /// The clusters of a cut, gathered back into one ordinary mesh.
    ///
    /// This is the **proxy**: what everything that cannot walk a DAG on the GPU uses instead.
    /// Physics wants a triangle mesh, the light bake wants one, the editor's picking wants one,
    /// a Downlevel GPU has no resident page buffer to read clusters out of, and a ray needs an
    /// acceleration structure built from something. All of them want the same thing — the model
    /// at a detail a machine can hold all of — and a cut of the DAG is exactly that, with the
    /// error to say how coarse it is.
    ///
    /// The vertices are welded by position across clusters, so a cut that mixes levels comes out
    /// as one surface rather than as a pile of disconnected patches. Deterministic: the clusters
    /// are walked in index order, and so are their triangles.
    pub fn cut_mesh(&self, threshold: f32) -> Mesh {
        let mut mesh = Mesh::default();
        let mut welded: BTreeMap<[u32; 3], u32> = BTreeMap::new();
        for index in self.cut(threshold) {
            let cluster = &self.clusters[index as usize];
            let vertices = self.vertices_of(cluster);
            let mut mapping = Vec::with_capacity(vertices.len());
            for vertex in &vertices {
                let key = vertex.position.map(|f| (f + 0.0).to_bits());
                let at = *welded.entry(key).or_insert_with(|| {
                    mesh.vertices.push(*vertex);
                    mesh.vertices.len() as u32 - 1
                });
                mapping.push(at);
            }
            for triangle in self.triangles_of(cluster) {
                mesh.indices
                    .extend(triangle.iter().map(|&corner| mapping[corner as usize]));
            }
        }
        mesh
    }
}

/// One mesh of a model, with the material its clusters are drawn with.
#[derive(Debug, Clone, PartialEq)]
pub struct Part {
    pub mesh: Mesh,
    pub material: u32,
}

/// Builds the cluster DAG over a model's parts, or `None` when there is nothing to cluster.
pub fn build(parts: &[Part]) -> Option<VirtualGeometry> {
    let mut built = Built::default();
    for part in parts {
        built.level_zero(part);
    }
    if built.clusters.is_empty() {
        return None;
    }
    built.materials = parts
        .iter()
        .map(|part| part.material + 1)
        .max()
        .unwrap_or(0);
    built.source_triangles = built
        .clusters
        .iter()
        .map(|cluster| cluster.triangles.len() as u32)
        .sum();

    // One DAG per material, in the same arrays: a simplified cluster is drawn with one
    // material, so a group can only ever hold clusters that share one.
    let materials: Vec<u32> = {
        let mut all: Vec<u32> = built.clusters.iter().map(|c| c.material).collect();
        all.sort_unstable();
        all.dedup();
        all
    };
    let mut roots = Vec::new();
    let mut levels = 1;
    for material in materials {
        let mut level: Vec<u32> = (0..built.clusters.len() as u32)
            .filter(|&index| {
                built.clusters[index as usize].material == material
                    && built.clusters[index as usize].level == 0
            })
            .collect();
        let mut depth = 1;
        while level.len() > 1 && depth < MAX_LEVELS {
            let next = built.coarsen(&level, depth, material);
            // A level that did not shrink the cluster count is not progress, and going round
            // again would only lose detail: a mesh in disconnected pieces ends here, with a
            // root per piece.
            if next.is_empty() || next.len() >= level.len() {
                break;
            }
            level = next;
            depth += 1;
        }
        levels = levels.max(depth);
        roots.extend_from_slice(&level);
    }

    Some(built.finish(&roots, levels))
}

/// A cluster while the DAG is being built: its geometry is still a mesh of its own, before the
/// pages are laid out.
#[derive(Debug, Clone)]
struct RawCluster {
    vertices: Vec<Vertex>,
    /// Local indices into `vertices`, three per triangle.
    triangles: Vec<[u8; 3]>,
    center: Vec3,
    radius: f32,
    lod_center: Vec3,
    lod_radius: f32,
    cone_axis: Vec3,
    cone_cutoff: f32,
    error: f32,
    parent_error: f32,
    level: u32,
    material: u32,
    group: u32,
}

#[derive(Debug, Default)]
struct Built {
    clusters: Vec<RawCluster>,
    groups: Vec<ClusterGroup>,
    group_children: Vec<u32>,
    materials: u32,
    source_triangles: u32,
}

impl Built {
    /// Cuts one part into level 0 clusters.
    fn level_zero(&mut self, part: &Part) {
        let mut triangles: Vec<[u32; 3]> = part.mesh.triangles().collect();
        if triangles.is_empty() {
            return;
        }
        let positions: Vec<Vec3> = part
            .mesh
            .vertices
            .iter()
            .map(|v| Vec3::from(v.position))
            .collect();
        let groups = partition(
            &mut triangles,
            |t| Bounds::from_points(t.iter().map(|&i| positions[i as usize])),
            fits,
        );
        for group in groups {
            let cluster = emit(&group, &part.mesh.vertices, 0, part.material, 0.0);
            self.clusters.push(cluster);
        }
    }

    /// Groups `level`, simplifies each group and cuts it into clusters again. Returns the new
    /// level's clusters.
    fn coarsen(&mut self, level: &[u32], depth: u32, material: u32) -> Vec<u32> {
        let groups = group_clusters(&self.clusters, level);
        let mut next = Vec::new();
        for children in groups {
            // A group of one has no neighbour to merge with, so simplifying it would lose
            // detail without lowering the cluster count. It is carried into the next level as
            // it is, by being left in the list its caller compares lengths of.
            if children.len() < 2 {
                next.extend_from_slice(&children);
                continue;
            }
            let group_index = self.groups.len() as u32;
            let (mesh, locked) = merge(&self.clusters, &children);
            let target = mesh.triangle_count() / 2;
            let result = crate::simplify(&mesh, &locked, target);
            if result.mesh.triangle_count() == 0 {
                next.extend_from_slice(&children);
                continue;
            }
            let child_error = children
                .iter()
                .fold(0.0f32, |most, &c| most.max(self.clusters[c as usize].error));
            // Monotonic by construction: a parent's error is at least every child's.
            let error = child_error.max(result.error);
            // The sphere the whole group's error is measured against: one that contains every
            // child's own sphere *and* every child's LOD sphere, so the spheres nest all the
            // way to the root and a coarser level can never project a smaller error.
            let (lod_center, lod_radius) = {
                let mut bounds = Bounds::EMPTY;
                for &child in &children {
                    let child = &self.clusters[child as usize];
                    for (center, radius) in [
                        (child.center, child.radius),
                        (child.lod_center, child.lod_radius),
                    ] {
                        bounds.grow(center - Vec3::splat(radius));
                        bounds.grow(center + Vec3::splat(radius));
                    }
                }
                bounds.bounding_sphere()
            };

            let mut triangles: Vec<[u32; 3]> = result.mesh.triangles().collect();
            let positions: Vec<Vec3> = result
                .mesh
                .vertices
                .iter()
                .map(|v| Vec3::from(v.position))
                .collect();
            let cut = partition(
                &mut triangles,
                |t| Bounds::from_points(t.iter().map(|&i| positions[i as usize])),
                fits,
            );
            // Simplifying a group whose boundary is most of it can leave as many clusters as
            // it started with, which would be a level that costs a page and buys nothing.
            if cut.len() >= children.len() {
                next.extend_from_slice(&children);
                continue;
            }
            for &child in &children {
                self.clusters[child as usize].parent_error = error;
            }
            self.groups.push(ClusterGroup {
                first_child: self.group_children.len() as u32,
                child_count: children.len() as u32,
                error,
            });
            self.group_children.extend_from_slice(&children);
            for group in cut {
                next.push(self.clusters.len() as u32);
                let cluster = emit(&group, &result.mesh.vertices, depth, material, error);
                self.clusters.push(RawCluster {
                    group: group_index,
                    lod_center,
                    lod_radius,
                    ..cluster
                });
            }
        }
        next
    }

    /// Lays the clusters into pages and reorders them from the top level down, so page 0 holds
    /// the roots.
    fn finish(self, roots: &[u32], levels: u32) -> VirtualGeometry {
        // Roots first, then coarse to fine, and within a level the order they were built in,
        // which is spatial: a page then holds clusters that are near each other and stream
        // together. Roots lead because page 0 loads with the model and the roots are what a
        // traversal starts from — and a level that could not be grouped leaves roots below the
        // top level, so sorting by level alone would scatter them.
        let is_root: Vec<bool> = {
            let mut flags = vec![false; self.clusters.len()];
            roots.iter().for_each(|&root| flags[root as usize] = true);
            flags
        };
        let mut order: Vec<u32> = (0..self.clusters.len() as u32).collect();
        order.sort_by_key(|&index| {
            (
                !is_root[index as usize],
                std::cmp::Reverse(self.clusters[index as usize].level),
                index,
            )
        });
        let mut moved = vec![0u32; self.clusters.len()];
        for (at, &index) in order.iter().enumerate() {
            moved[index as usize] = at as u32;
        }

        let mut pages: Vec<Page> = vec![Page::default()];
        let mut clusters = Vec::with_capacity(order.len());
        let mut bounds = Bounds::EMPTY;
        let mut root_pages = 0;
        for &index in &order {
            let raw = &self.clusters[index as usize];
            let words = cluster_words(raw);
            let page = pages.last_mut().expect("a page");
            let page = if page.words.len() + words > PAGE_WORDS && !page.words.is_empty() {
                pages.push(Page::default());
                pages.last_mut().expect("a page")
            } else {
                page
            };
            let vertex_offset = page.words.len() as u32;
            page.words.extend(
                raw.vertices
                    .iter()
                    .flat_map(|v| v.to_floats())
                    .map(f32::to_bits),
            );
            let triangle_offset = page.words.len() as u32;
            page.words.extend(pack_triangles(&raw.triangles));
            if is_root[index as usize] {
                root_pages = pages.len() as u32;
            }
            for vertex in &raw.vertices {
                bounds.grow(Vec3::from(vertex.position));
            }
            clusters.push(Cluster {
                center: raw.center.to_array(),
                radius: raw.radius,
                lod_center: raw.lod_center.to_array(),
                lod_radius: raw.lod_radius,
                cone_axis: raw.cone_axis.to_array(),
                cone_cutoff: raw.cone_cutoff,
                error: raw.error,
                parent_error: raw.parent_error,
                level: raw.level,
                page: pages.len() as u32 - 1,
                material: raw.material,
                group: raw.group,
                vertex_offset,
                vertex_count: raw.vertices.len() as u32,
                triangle_offset,
                triangle_count: raw.triangles.len() as u32,
            });
        }

        VirtualGeometry {
            clusters,
            groups: self.groups,
            group_children: self
                .group_children
                .iter()
                .map(|&child| moved[child as usize])
                .collect(),
            pages,
            root_pages: root_pages.max(1),
            roots: roots.iter().map(|&root| moved[root as usize]).collect(),
            levels,
            bounds_min: if bounds.is_empty() {
                [0.0; 3]
            } else {
                bounds.min.to_array()
            },
            bounds_max: if bounds.is_empty() {
                [0.0; 3]
            } else {
                bounds.max.to_array()
            },
            materials: self.materials,
            source_triangles: self.source_triangles,
        }
    }
}

/// Words a cluster's geometry takes in a page: its vertices as floats, then its local indices
/// packed four to a word.
fn cluster_words(cluster: &RawCluster) -> usize {
    cluster.vertices.len() * crate::VERTEX_FLOATS + (cluster.triangles.len() * 3).div_ceil(4)
}

/// Three one-byte local indices per triangle, four to a word, padded out.
fn pack_triangles(triangles: &[[u8; 3]]) -> Vec<u32> {
    let bytes: Vec<u8> = triangles.iter().flatten().copied().collect();
    let mut words = Vec::with_capacity(bytes.len().div_ceil(4));
    for chunk in bytes.chunks(4) {
        let mut word = 0u32;
        for (at, &byte) in chunk.iter().enumerate() {
            word |= u32::from(byte) << (at * 8);
        }
        words.push(word);
    }
    words
}

/// Whether a group of triangles fits one cluster: both limits, the vertex one over the
/// distinct vertices it actually uses.
fn fits(triangles: &[[u32; 3]]) -> bool {
    if triangles.len() > MAX_CLUSTER_TRIANGLES {
        return false;
    }
    if triangles.len() <= 1 {
        return true;
    }
    let mut distinct: Vec<u32> = triangles.iter().flatten().copied().collect();
    distinct.sort_unstable();
    distinct.dedup();
    distinct.len() <= MAX_CLUSTER_VERTICES
}

/// Builds one cluster from a group of triangles over `vertices`, copying the vertices it uses
/// into it in first-use order.
fn emit(
    triangles: &[[u32; 3]],
    vertices: &[Vertex],
    level: u32,
    material: u32,
    error: f32,
) -> RawCluster {
    let mut local: Vec<u32> = Vec::with_capacity(MAX_CLUSTER_VERTICES);
    let mut indices: Vec<[u8; 3]> = Vec::with_capacity(triangles.len());
    for triangle in triangles {
        indices.push(triangle.map(|index| {
            let at = match local.iter().position(|&v| v == index) {
                Some(at) => at,
                None => {
                    local.push(index);
                    local.len() - 1
                }
            };
            at as u8
        }));
    }
    let own: Vec<Vertex> = local.iter().map(|&i| vertices[i as usize]).collect();
    let bounds = Bounds::from_points(own.iter().map(|v| Vec3::from(v.position)));
    let (center, radius) = bounds.bounding_sphere();
    let (cone_axis, cone_cutoff) = normal_cone(&indices, &own);
    RawCluster {
        vertices: own,
        triangles: indices,
        center,
        radius,
        // A level 0 cluster has no group behind it and an error of zero, so its LOD sphere is
        // never projected against anything; its own is the honest answer and the one the
        // nesting is built up from.
        lod_center: center,
        lod_radius: radius,
        cone_axis,
        cone_cutoff,
        error,
        parent_error: NO_PARENT_ERROR,
        level,
        material,
        group: NO_GROUP,
    }
}

/// What no direction beats, for a cluster whose normals span more than a hemisphere.
const CONE_NEVER_CULLS: f32 = 1.0;

/// The cone every triangle normal of a cluster lies in, the same construction a meshlet's is:
/// the axis is the normalized sum of the face normals, and the cutoff follows from the widest.
fn normal_cone(triangles: &[[u8; 3]], vertices: &[Vertex]) -> (Vec3, f32) {
    let normals: Vec<Vec3> = triangles
        .iter()
        .filter_map(|t| {
            let [a, b, c] = t.map(|i| Vec3::from(vertices[i as usize].position));
            (b - a).cross(c - a).try_normalize()
        })
        .collect();
    let axis = normals
        .iter()
        .fold(Vec3::ZERO, |sum, n| sum + *n)
        .normalize_or_zero();
    if axis == Vec3::ZERO {
        return (Vec3::Z, CONE_NEVER_CULLS);
    }
    let widest = normals
        .iter()
        .fold(1.0f32, |lowest, n| lowest.min(axis.dot(*n)));
    if widest <= 0.0 {
        return (axis, CONE_NEVER_CULLS);
    }
    (axis, (1.0 - widest * widest).max(0.0).sqrt())
}

/// A cluster's edges, as ordered pairs of quantized positions, so two clusters that meet share
/// the key exactly.
fn cluster_edges(cluster: &RawCluster) -> Vec<[[u32; 3]; 2]> {
    let key = |vertex: &Vertex| vertex.position.map(|f| (f + 0.0).to_bits());
    let mut edges = Vec::with_capacity(cluster.triangles.len() * 3);
    for triangle in &cluster.triangles {
        for pair in [[0, 1], [1, 2], [2, 0]] {
            let (a, b) = (
                key(&cluster.vertices[triangle[pair[0]] as usize]),
                key(&cluster.vertices[triangle[pair[1]] as usize]),
            );
            edges.push(if a <= b { [a, b] } else { [b, a] });
        }
    }
    edges.sort_unstable();
    edges.dedup();
    edges
}

/// Gathers `level` into groups of at most [`MAX_GROUP`] clusters, greedily, by shared edges.
///
/// A group grows by taking the ungrouped cluster that shares the most edges with what it has so
/// far; ties go to the lowest index, so the grouping depends on nothing but the clusters and
/// their order. A cluster that shares an edge with nothing left — a mesh in pieces — starts a
/// group of its own, which the caller carries up unchanged.
fn group_clusters(clusters: &[RawCluster], level: &[u32]) -> Vec<Vec<u32>> {
    let edges: Vec<Vec<[[u32; 3]; 2]>> = level
        .iter()
        .map(|&index| cluster_edges(&clusters[index as usize]))
        .collect();
    // Which clusters of the level hold each edge: two of them, for an edge inside the mesh.
    let mut holders: BTreeMap<[[u32; 3]; 2], Vec<usize>> = BTreeMap::new();
    for (at, cluster) in edges.iter().enumerate() {
        for edge in cluster {
            holders.entry(*edge).or_default().push(at);
        }
    }
    let shared: Vec<Vec<(usize, u32)>> = (0..level.len())
        .map(|at| {
            let mut counts: BTreeMap<usize, u32> = BTreeMap::new();
            for edge in &edges[at] {
                for &holder in &holders[edge] {
                    if holder != at {
                        *counts.entry(holder).or_default() += 1;
                    }
                }
            }
            counts.into_iter().collect()
        })
        .collect();

    let mut grouped = vec![false; level.len()];
    let mut groups = Vec::new();
    for seed in 0..level.len() {
        if grouped[seed] {
            continue;
        }
        grouped[seed] = true;
        let mut group = vec![seed];
        while group.len() < MAX_GROUP {
            // Edges each ungrouped neighbour shares with the whole group so far, summed over
            // the members, so a cluster touching three of them beats one touching a single
            // member along a longer edge.
            let mut totals: BTreeMap<usize, u32> = BTreeMap::new();
            for &member in &group {
                for &(neighbour, count) in &shared[member] {
                    if !grouped[neighbour] {
                        *totals.entry(neighbour).or_default() += count;
                    }
                }
            }
            // The map is in index order, so `>` alone breaks ties towards the lowest index.
            let Some((&neighbour, _)) = totals.iter().max_by_key(|&(_, &count)| count) else {
                break;
            };
            grouped[neighbour] = true;
            group.push(neighbour);
        }
        groups.push(group.iter().map(|&at| level[at]).collect());
    }
    groups
}

/// Merges a group's clusters into one mesh, welded by position, with the vertices on the
/// group's outer boundary locked.
///
/// An edge held by one triangle of the group is on its boundary. That covers the group's outer
/// edge and any hole inside it, and both have to stay put: the clusters on the far side of
/// either are somebody else's, at a level this simplification knows nothing about.
///
/// Locks are worked out fresh for every group and never inherited from a finer level. They do
/// not need to be, and inheriting them stalls the DAG: the boundary a group locked at level 1
/// is *interior* to whichever group swallows it at level 2, and a cut that mixes the two levels
/// either expands both sides of that boundary or neither, so there is nothing there to keep.
/// Carrying the flags up instead locks a growing share of every level until nothing collapses
/// at all and the DAG stops two levels short.
fn merge(clusters: &[RawCluster], children: &[u32]) -> (Mesh, Vec<bool>) {
    let mut mesh = Mesh::default();
    let mut locked = Vec::new();
    let mut welded: BTreeMap<[u32; 3], u32> = BTreeMap::new();
    for &child in children {
        let cluster = &clusters[child as usize];
        let mut mapping = Vec::with_capacity(cluster.vertices.len());
        for vertex in &cluster.vertices {
            let key = vertex.position.map(|f| (f + 0.0).to_bits());
            let index = *welded.entry(key).or_insert_with(|| {
                mesh.vertices.push(*vertex);
                locked.push(false);
                mesh.vertices.len() as u32 - 1
            });
            mapping.push(index);
        }
        for triangle in &cluster.triangles {
            mesh.indices
                .extend(triangle.iter().map(|&i| mapping[i as usize]));
        }
    }
    // The group's own boundary: an edge only one triangle holds.
    let mut counts: BTreeMap<[u32; 2], u32> = BTreeMap::new();
    for triangle in mesh.triangles() {
        for pair in [[0, 1], [1, 2], [2, 0]] {
            let (a, b) = (triangle[pair[0]], triangle[pair[1]]);
            *counts
                .entry(if a <= b { [a, b] } else { [b, a] })
                .or_default() += 1;
        }
    }
    for (edge, count) in counts {
        if count == 1 {
            locked[edge[0] as usize] = true;
            locked[edge[1] as usize] = true;
        }
    }
    (mesh, locked)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A grid of `n` by `n` quads, displaced so the surface has something to simplify.
    fn grid(n: usize) -> Mesh {
        let mut mesh = Mesh::default();
        for z in 0..=n {
            for x in 0..=n {
                let (u, v) = (x as f32 / n as f32, z as f32 / n as f32);
                let height = (u * 6.0).sin() * (v * 6.0).cos() * 0.5;
                mesh.vertices.push(Vertex {
                    position: [x as f32, height, z as f32],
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

    fn part(mesh: Mesh) -> Part {
        Part { mesh, material: 0 }
    }

    #[test]
    fn level_zero_covers_every_source_triangle_exactly_once() {
        let mesh = grid(48);
        let dag = build(&[part(mesh.clone())]).expect("a DAG");
        let mut seen: Vec<[[u32; 3]; 3]> = dag
            .clusters
            .iter()
            .filter(|cluster| cluster.level == 0)
            .flat_map(|cluster| dag.world_triangles(cluster))
            .map(|t| t.map(|p| p.map(f32::to_bits)))
            .collect();
        let mut wanted: Vec<[[u32; 3]; 3]> = mesh
            .triangles()
            .map(|t| t.map(|i| mesh.vertices[i as usize].position.map(f32::to_bits)))
            .collect();
        assert_eq!(seen.len(), wanted.len(), "no triangle twice, none missing");
        seen.sort_unstable();
        wanted.sort_unstable();
        assert_eq!(seen, wanted, "level 0 is the source mesh");
        assert_eq!(dag.source_triangles as usize, mesh.triangle_count());
    }

    /// The projected error has to be monotonic as well as the error: a group's LOD sphere
    /// contains its children's, so a coarser level is never *further* away and can never
    /// project a smaller error than the level it replaced.
    #[test]
    fn lod_spheres_nest_towards_the_root() {
        let dag = build(&[part(grid(64))]).expect("a DAG");
        for group in &dag.groups {
            let children =
                &dag.group_children[group.first_child as usize..][..group.child_count as usize];
            // Every cluster a group produced shares the group's sphere, or two of them could
            // disagree about whether to expand and leave a crack between them.
            let parents: Vec<&Cluster> = dag
                .clusters
                .iter()
                .filter(|c| {
                    c.group != NO_GROUP && std::ptr::eq(&dag.groups[c.group as usize], group)
                })
                .collect();
            for pair in parents.windows(2) {
                assert_eq!(pair[0].lod_center, pair[1].lod_center);
                assert_eq!(pair[0].lod_radius, pair[1].lod_radius);
                assert_eq!(pair[0].error, pair[1].error);
            }
            let Some(parent) = parents.first() else {
                continue;
            };
            let centre = Vec3::from(parent.lod_center);
            for &child in children {
                let child = &dag.clusters[child as usize];
                for (center, radius) in [
                    (child.center, child.radius),
                    (child.lod_center, child.lod_radius),
                ] {
                    let distance = centre.distance(Vec3::from(center)) + radius;
                    assert!(
                        distance <= parent.lod_radius + 1e-3,
                        "a child's sphere reaches {distance} outside its group's {}",
                        parent.lod_radius
                    );
                }
            }
        }
    }

    #[test]
    fn the_error_only_grows_towards_the_root() {
        let dag = build(&[part(grid(64))]).expect("a DAG");
        assert!(dag.levels > 2, "{} levels is not a DAG", dag.levels);
        for group in &dag.groups {
            for &child in
                &dag.group_children[group.first_child as usize..][..group.child_count as usize]
            {
                let child = &dag.clusters[child as usize];
                assert!(
                    group.error >= child.error,
                    "a group's error {} is under its child's {}",
                    group.error,
                    child.error
                );
                assert_eq!(
                    child.parent_error, group.error,
                    "a child's parent error is its group's"
                );
            }
        }
        for cluster in &dag.clusters {
            assert!(cluster.error <= cluster.parent_error, "{cluster:?}");
            if cluster.level == 0 {
                assert_eq!(cluster.error, 0.0, "level 0 holds the source triangles");
            }
        }
        for &root in &dag.roots {
            assert_eq!(dag.clusters[root as usize].parent_error, NO_PARENT_ERROR);
        }
    }

    /// The property the whole scheme rests on: whatever threshold a cut is taken at, the
    /// clusters it selects cover the surface once — no triangle twice, no hole — and the
    /// boundaries between the levels it mixes line up to the bit.
    #[test]
    fn any_consistent_cut_is_watertight() {
        let dag = build(&[part(grid(56))]).expect("a DAG");
        let mut thresholds: Vec<f32> = dag.clusters.iter().map(|c| c.error).collect();
        thresholds.push(0.0);
        thresholds.push(f32::MAX / 2.0);
        thresholds.sort_by(f32::total_cmp);
        thresholds.dedup();
        for &threshold in &thresholds {
            let cut = dag.cut(threshold);
            assert!(!cut.is_empty(), "the cut at {threshold} is empty");
            // Every edge of the drawn surface is held by two triangles, except the ones on the
            // mesh's own border, which are held by one. A crack between two levels would show
            // up as a pair of border edges in the middle of the surface — so the border of the
            // cut has to be the border of the source mesh, whatever the threshold.
            let mut counts: BTreeMap<[[u32; 3]; 2], u32> = BTreeMap::new();
            for &index in &cut {
                for triangle in dag.world_triangles(&dag.clusters[index as usize]) {
                    let bits = triangle.map(|p| p.map(|f| (f + 0.0).to_bits()));
                    for pair in [[0, 1], [1, 2], [2, 0]] {
                        let (a, b) = (bits[pair[0]], bits[pair[1]]);
                        *counts
                            .entry(if a <= b { [a, b] } else { [b, a] })
                            .or_default() += 1;
                    }
                }
            }
            let border = counts.values().filter(|&&count| count == 1).count();
            let inner = counts.values().filter(|&&count| count == 2).count();
            assert_eq!(
                border + inner,
                counts.len(),
                "an edge at {threshold} is held by more than two triangles"
            );
            // A 56 by 56 grid has 4 * 56 border edges, and a cut never changes them.
            assert_eq!(
                border, 224,
                "the cut at {threshold} has {border} border edges, so it has a crack"
            );
        }
    }

    #[test]
    fn a_cut_gets_coarser_as_the_threshold_rises() {
        let dag = build(&[part(grid(64))]).expect("a DAG");
        let fine = dag.cut(0.0);
        let coarse = dag.cut(f32::MAX / 2.0);
        assert!(
            fine.len() > coarse.len(),
            "{} clusters at zero error, {} at any error",
            fine.len(),
            coarse.len()
        );
        assert!(
            fine.iter().all(|&c| dag.clusters[c as usize].level == 0),
            "a zero threshold is the source mesh"
        );
        let mut roots = dag.roots.clone();
        roots.sort_unstable();
        let mut coarse = coarse;
        coarse.sort_unstable();
        assert_eq!(coarse, roots, "any error is the roots");
    }

    #[test]
    fn clusters_stay_within_their_limits_and_inside_their_pages() {
        let dag = build(&[part(grid(48))]).expect("a DAG");
        for cluster in &dag.clusters {
            assert!(
                cluster.vertex_count as usize <= MAX_CLUSTER_VERTICES,
                "{cluster:?}"
            );
            assert!(
                cluster.triangle_count as usize <= MAX_CLUSTER_TRIANGLES,
                "{cluster:?}"
            );
            assert!(
                cluster.triangle_count > 0,
                "an empty cluster is a wasted draw"
            );
            let page = &dag.pages[cluster.page as usize];
            assert!(page.words.len() <= PAGE_WORDS, "a page is over the limit");
            assert!(
                cluster.vertex_offset as usize
                    + cluster.vertex_count as usize * crate::VERTEX_FLOATS
                    <= page.words.len()
            );
            assert!(
                cluster.triangle_offset as usize
                    + (cluster.triangle_count as usize * 3).div_ceil(4)
                    <= page.words.len()
            );
            for triangle in dag.triangles_of(cluster) {
                assert!(triangle.iter().all(|&i| i < cluster.vertex_count));
            }
            // The bounding sphere holds the cluster's vertices, which is what the traversal
            // projects against.
            let center = Vec3::from(cluster.center);
            for vertex in dag.vertices_of(cluster) {
                assert!(
                    Vec3::from(vertex.position).distance(center) <= cluster.radius + 1e-3,
                    "{vertex:?} is outside {cluster:?}"
                );
            }
        }
    }

    #[test]
    fn the_roots_are_in_the_first_pages() {
        let dag = build(&[part(grid(64))]).expect("a DAG");
        for &root in &dag.roots {
            assert!(
                dag.clusters[root as usize].page < dag.root_pages,
                "a root is in page {} but only {} pages load with the model",
                dag.clusters[root as usize].page,
                dag.root_pages
            );
        }
        assert!(
            dag.root_pages < dag.pages.len() as u32,
            "every page loads at once, so nothing streams"
        );
    }

    #[test]
    fn materials_keep_their_own_dags() {
        let parts = vec![
            Part {
                mesh: grid(24),
                material: 0,
            },
            Part {
                mesh: grid(24),
                material: 2,
            },
        ];
        let dag = build(&parts).expect("a DAG");
        assert_eq!(dag.materials, 3, "the highest material index plus one");
        for group in &dag.groups {
            let children =
                &dag.group_children[group.first_child as usize..][..group.child_count as usize];
            let materials: Vec<u32> = children
                .iter()
                .map(|&c| dag.clusters[c as usize].material)
                .collect();
            assert!(
                materials.windows(2).all(|pair| pair[0] == pair[1]),
                "a group mixes materials: {materials:?}"
            );
        }
        for material in [0, 2] {
            assert!(
                dag.roots
                    .iter()
                    .any(|&root| dag.clusters[root as usize].material == material),
                "material {material} has no root"
            );
        }
    }

    /// A closed surface has no border to lock, so its levels run down to the fewest clusters
    /// the limits allow — which is two, not one: Euler says a closed triangulation of 124
    /// triangles has 64 vertices, exactly [`MAX_CLUSTER_VERTICES`], so the last halving lands
    /// on the vertex limit and the re-split gives a pair.
    ///
    /// An open surface stops earlier, and that is the trade the boundary lock makes: the outer
    /// edge of a grid is a real mesh border, it is locked at every level, and the DAG stops
    /// once the border is all that is left. It costs a handful of clusters at the top of an
    /// open mesh and keeps its silhouette exact to the bit; a statue or a prop, which is what
    /// this is for, is closed and pays nothing.
    #[test]
    fn a_closed_mesh_reduces_to_the_fewest_clusters_the_limits_allow() {
        let mut mesh = Mesh::default();
        let (rings, segments) = (40usize, 56usize);
        for ring in 0..=rings {
            let phi = ring as f32 / rings as f32 * std::f32::consts::PI;
            for segment in 0..segments {
                let theta = segment as f32 / segments as f32 * std::f32::consts::TAU;
                let normal = Vec3::new(phi.sin() * theta.cos(), phi.cos(), phi.sin() * theta.sin());
                mesh.vertices.push(Vertex {
                    position: normal.to_array(),
                    normal: normal.to_array(),
                    uv: [0.0, 0.0],
                    tangent: [1.0, 0.0, 0.0, 1.0],
                    uv1: [0.0, 0.0],
                });
            }
        }
        let row = segments as u32;
        for ring in 0..rings as u32 {
            for segment in 0..row {
                let next = (segment + 1) % row;
                let (a, b) = (ring * row + segment, ring * row + next);
                let (c, d) = ((ring + 1) * row + segment, (ring + 1) * row + next);
                mesh.indices.extend_from_slice(&[a, c, d, a, d, b]);
            }
        }
        let dag = build(&[part(mesh)]).expect("a DAG");
        assert!(
            dag.roots.len() <= 2,
            "{} roots over {} levels",
            dag.roots.len(),
            dag.levels
        );
        assert!(dag.levels >= 4, "{} levels", dag.levels);
    }

    #[test]
    fn the_same_mesh_always_gives_the_same_dag() {
        let mesh = grid(40);
        let once = build(&[part(mesh.clone())]).expect("a DAG");
        let again = build(&[part(mesh)]).expect("a DAG");
        assert_eq!(once, again);
    }

    /// The proxy has to be the same surface a cut is, not a pile of patches: welded across
    /// clusters, and with the mesh's own border and nothing else.
    #[test]
    fn a_cut_gathers_back_into_one_mesh() {
        let dag = build(&[part(grid(48))]).expect("a DAG");
        let fine = dag.cut_mesh(0.0);
        assert_eq!(
            fine.triangle_count(),
            dag.source_triangles as usize,
            "a cut at no error is the source mesh"
        );
        let coarse = dag.cut_mesh(f32::MAX / 2.0);
        assert!(
            coarse.triangle_count() < fine.triangle_count() / 2,
            "{} triangles against {}",
            coarse.triangle_count(),
            fine.triangle_count()
        );
        for mesh in [&fine, &coarse] {
            assert!(!mesh.vertices.is_empty());
            let mut edges: BTreeMap<[u32; 2], u32> = BTreeMap::new();
            for triangle in mesh.triangles() {
                for pair in [[0, 1], [1, 2], [2, 0]] {
                    let (a, b) = (triangle[pair[0]], triangle[pair[1]]);
                    *edges
                        .entry(if a <= b { [a, b] } else { [b, a] })
                        .or_default() += 1;
                }
            }
            // Welded: the grid's border is 4 * 48 edges whatever the cut, and nothing inside it
            // is held once.
            assert_eq!(edges.values().filter(|&&count| count == 1).count(), 192);
        }
    }

    #[test]
    fn nothing_to_cluster_is_not_an_error() {
        assert!(build(&[]).is_none());
        assert!(build(&[part(Mesh::default())]).is_none());
    }
}
