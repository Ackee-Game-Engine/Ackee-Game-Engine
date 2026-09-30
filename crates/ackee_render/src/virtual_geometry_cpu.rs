//! The cluster traversal, on the CPU.
//!
//! This is the mirror of what the GPU does per view — the definition the compute traversal has
//! to agree with, and what the tests compare its list against. It is here for the same reason
//! [`crate::clustered::cpu`] is: the rule for which clusters a frame draws is subtle enough
//! that "read the shader" is not a way to know it, and a version that runs in a unit test can
//! be checked against the other definition of the same thing — the independent
//! [`ackee_geometry::VirtualGeometry::cut`], which tests every cluster instead of walking down
//! from the roots.
//!
//! # The rule
//!
//! Walk down from the roots, a level of the DAG at a time. For each candidate cluster:
//!
//! - **Outside the view?** Drop it, and its whole subtree with it. That is the hierarchical
//!   win: a statue behind the camera costs one test, not sixteen thousand.
//! - **Fine enough?** Draw it. "Fine enough" is the cluster's own error, projected onto the
//!   screen, under the threshold — a pixel by default, which is as fine as the screen can show.
//! - **Not fine enough, and its children are all resident?** Expand into them. The decision is
//!   claimed on the *group*, not the cluster: every cluster a group produced expands to the
//!   same children and would otherwise push them all again.
//! - **Not fine enough, but a child's page has not arrived?** Draw it anyway and ask for the
//!   pages. A frame is never allowed to have a hole in it because a disk was slow.
//!
//! Level 0 has nothing to expand into, so the walk always ends.

use ackee_core::math::Vec3;
use ackee_geometry::GeometryHeader;

use crate::gpu_scene::{Aabb, Frustum};

/// What a traversal is told about the view, in the model's own space.
#[derive(Debug, Clone, Copy)]
pub(crate) struct ClusterView {
    /// The camera, in the model's own space.
    pub camera: Vec3,
    /// Pixels that one unit of model-space error covers at one unit from the camera: the
    /// projection's scale times the model's own. An error of `e` at distance `d` therefore
    /// covers `e * scale / d` pixels.
    pub scale: f32,
    /// The screen error a cluster is allowed, in pixels.
    pub error: f32,
    /// The view frustum, in the model's own space. `None` culls nothing, which is what a
    /// test comparing the two traversals uses to take the frustum out of the question.
    pub frustum: Option<Frustum>,
    /// Whether the normal cone may drop a cluster that is being drawn, as it may on the GPU.
    /// Off for a shadow view, whose caster is drawn from both sides.
    pub cone_culling: bool,
    /// Whether the projection is perspective; an orthographic view has no falloff.
    pub perspective: bool,
    /// The most model-space error a drawn cluster may have, whatever it projects to:
    /// `f32::INFINITY` for the raster, the proxy's error for a ray's cut (RTX Mega Geometry),
    /// which must never be coarser than the proxy it replaces. Compared with the error every
    /// cluster of a group shares, so it cracks nothing.
    pub max_error: f32,
}

impl ClusterView {
    /// Whether every triangle of a cluster faces away, widened by the angle its sphere
    /// subtends — the same test `vg_cone_culled` makes.
    pub fn cone_culled(&self, cluster: &ackee_geometry::Cluster) -> bool {
        if !self.cone_culling || cluster.cone_cutoff >= 1.0 {
            return false;
        }
        let to_cluster = Vec3::from(cluster.center) - self.camera;
        let distance = to_cluster.length();
        if distance <= cluster.radius {
            return false;
        }
        (to_cluster / distance).dot(Vec3::from(cluster.cone_axis))
            > cluster.cone_cutoff + cluster.radius / distance
    }

    /// Pixels a cluster's error covers from this camera.
    ///
    /// The distance is to the *near side* of the cluster's bounding sphere, so a cluster the
    /// camera is inside projects an unbounded error and is always expanded — which is right:
    /// from inside a cluster, its error is the whole screen.
    pub fn projected(&self, center: Vec3, radius: f32, error: f32) -> f32 {
        let distance = match self.perspective {
            true => (center.distance(self.camera) - radius).max(1e-4),
            false => 1.0,
        };
        error * self.scale / distance
    }
}

/// What one view's traversal came to.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(crate) struct Selection {
    /// The clusters to draw, as indices into the asset's own cluster array.
    pub drawn: Vec<u32>,
    /// Pages the traversal would have expanded into and could not, as the asset's own page
    /// indices, each once.
    pub requested: Vec<u32>,
}

/// Walks the DAG down from its roots and returns the cut.
///
/// `resident` answers whether a page of this asset is in the resident buffer.
pub(crate) fn select(
    header: &GeometryHeader,
    view: &ClusterView,
    resident: &impl Fn(u32) -> bool,
) -> Selection {
    let mut selection = Selection::default();
    let mut claimed = vec![false; header.groups.len()];
    let mut level: Vec<u32> = header.roots.clone();
    // A level at least halves the cluster count going up, so a walk down is bounded by the
    // levels the DAG has; the guard is against a header that claimed otherwise.
    for _ in 0..=header.levels {
        if level.is_empty() {
            break;
        }
        let mut next = Vec::new();
        for &index in &level {
            let Some(cluster) = header.clusters.get(index as usize) else {
                continue;
            };
            let center = Vec3::from(cluster.center);
            if let Some(frustum) = &view.frustum {
                let bounds = Aabb {
                    min: center - Vec3::splat(cluster.radius),
                    max: center + Vec3::splat(cluster.radius),
                };
                if !frustum.intersects(&ackee_core::math::Mat4::IDENTITY, &bounds) {
                    continue;
                }
            }
            // Against the *group's* sphere, not the cluster's: every cluster a group produced
            // has to reach the same answer here or the cut cracks between them.
            let fine_enough = view.projected(
                Vec3::from(cluster.lod_center),
                cluster.lod_radius,
                cluster.error,
            ) <= view.error
                && cluster.error <= view.max_error;
            if fine_enough {
                // The cone only ever drops a cluster that is being *drawn*: a coarse cluster
                // that is expanded has children facing other ways.
                if !view.cone_culled(cluster) {
                    selection.drawn.push(index);
                }
                continue;
            }
            let group = header
                .groups
                .get(cluster.group as usize)
                .filter(|_| cluster.group != ackee_geometry::dag::NO_GROUP);
            let Some(group) = group else {
                // Level 0: there is nothing finer, however large the error projects.
                selection.drawn.push(index);
                continue;
            };
            let children =
                &header.group_children[group.first_child as usize..][..group.child_count as usize];
            // A group another of its clusters already expanded had every child resident; the
            // answer is the same for this one, and asking again is most of a walk's cost.
            if claimed[cluster.group as usize] {
                continue;
            }
            let all_resident = children
                .iter()
                .all(|&child| resident(header.clusters[child as usize].page));
            let missing: Vec<u32> = match all_resident {
                true => Vec::new(),
                false => children
                    .iter()
                    .filter_map(|&child| {
                        let page = header.clusters[child as usize].page;
                        (!resident(page)).then_some(page)
                    })
                    .collect(),
            };
            if missing.is_empty() {
                // Every cluster of a group makes this same decision and expands to these same
                // children, so the first one to get here does it for all of them.
                if !claimed[cluster.group as usize] {
                    claimed[cluster.group as usize] = true;
                    next.extend_from_slice(children);
                }
                continue;
            }
            selection.drawn.push(index);
            selection.requested.extend(missing);
        }
        level = next;
    }
    selection.drawn.sort_unstable();
    selection.requested.sort_unstable();
    selection.requested.dedup();
    selection
}

#[cfg(test)]
mod tests {
    use super::*;
    use ackee_geometry::{Mesh, Part, Vertex};

    /// A closed surface of enough triangles for several levels, so a cut has somewhere to move
    /// between.
    fn dag() -> ackee_geometry::VirtualGeometry {
        let mut mesh = Mesh::default();
        let (rings, segments) = (48usize, 64usize);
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
        ackee_geometry::build(&[Part { mesh, material: 0 }]).expect("a DAG")
    }

    fn header(dag: &ackee_geometry::VirtualGeometry) -> GeometryHeader {
        ackee_geometry::decode(&ackee_geometry::encode(dag)).expect("a header")
    }

    fn view(error: f32, scale: f32) -> ClusterView {
        ClusterView {
            camera: Vec3::new(0.0, 0.0, 6.0),
            scale,
            error,
            frustum: None,
            cone_culling: false,
            perspective: true,
            max_error: f32::INFINITY,
        }
    }

    /// The traversal has to agree with the other definition of the same thing: every cluster
    /// whose own error is under the threshold and whose parent's is not.
    ///
    /// They are only the same cut when the threshold is a distance rather than a projection,
    /// so the comparison is made with `scale` set to the distance — which makes the projected
    /// error equal to the model-space error for a cluster at the origin.
    #[test]
    fn the_walk_finds_the_same_cut_as_testing_every_cluster() {
        let dag = dag();
        let header = header(&dag);
        // Far enough that every cluster's distance is about the same, so a projected
        // threshold is a model-space one.
        let distance = 4000.0;
        for threshold in [0.0, 0.0005, 0.002, 0.01, 0.1] {
            let mut walked = select(
                &header,
                &ClusterView {
                    camera: Vec3::new(0.0, 0.0, distance),
                    scale: distance,
                    error: threshold,
                    frustum: None,
                    cone_culling: false,
                    perspective: true,
                    max_error: f32::INFINITY,
                },
                &|_| true,
            );
            let mut tested = dag.cut(threshold);
            walked.drawn.sort_unstable();
            tested.sort_unstable();
            assert_eq!(
                walked.drawn, tested,
                "the walk and the test disagree at {threshold}"
            );
            assert!(walked.requested.is_empty(), "everything was resident");
        }
    }

    /// Whatever the threshold, the clusters drawn cover the surface once: that is what makes a
    /// cut a cut rather than a selection.
    ///
    /// Measured as the cut's *border* — the edges only one triangle holds. A crack between two
    /// levels shows up as a pair of border edges in the middle of the surface, and an overlap
    /// as an edge held four times, so comparing the border against the source mesh's own
    /// catches both without needing the mesh to be closed.
    #[test]
    fn every_cut_covers_the_surface_once() {
        let dag = dag();
        let header = header(&dag);
        let border = |drawn: &[u32]| {
            let mut edges: std::collections::BTreeMap<[[u32; 3]; 2], u32> = Default::default();
            for &index in drawn {
                for triangle in dag.world_triangles(&dag.clusters[index as usize]) {
                    let bits = triangle.map(|p| p.map(|f| (f + 0.0).to_bits()));
                    // The sphere's poles are a fan of degenerate triangles, which have no
                    // edges worth counting and would make their neighbours' look held four
                    // times over.
                    if bits[0] == bits[1] || bits[1] == bits[2] || bits[0] == bits[2] {
                        continue;
                    }
                    for pair in [[0, 1], [1, 2], [2, 0]] {
                        let (a, b) = (bits[pair[0]], bits[pair[1]]);
                        *edges
                            .entry(if a <= b { [a, b] } else { [b, a] })
                            .or_default() += 1;
                    }
                }
            }
            assert!(
                edges.values().all(|&count| count <= 2),
                "an edge is held by more than two triangles: the cut overlaps itself"
            );
            let mut border: Vec<[[u32; 3]; 2]> = edges
                .into_iter()
                .filter(|(_, count)| *count == 1)
                .map(|(edge, _)| edge)
                .collect();
            border.sort_unstable();
            border
        };
        // The source mesh, which is what every cut has to have the same border as.
        let source: Vec<u32> = (0..dag.clusters.len() as u32)
            .filter(|&index| dag.clusters[index as usize].level == 0)
            .collect();
        let wanted = border(&source);
        for error in [0.02, 0.2, 2.0, 50.0] {
            let selection = select(&header, &view(error, 900.0), &|_| true);
            assert!(!selection.drawn.is_empty(), "nothing was drawn at {error}");
            assert_eq!(
                border(&selection.drawn),
                wanted,
                "the cut at {error} does not have the source mesh's border"
            );
        }
    }

    /// A finer threshold draws more clusters, and one so coarse that nothing is worth
    /// expanding draws the roots.
    #[test]
    fn a_finer_threshold_draws_more() {
        let header = header(&dag());
        let fine = select(&header, &view(0.01, 900.0), &|_| true);
        // Coarse enough that no cluster anywhere is worth expanding.
        let coarse = select(&header, &view(1e9, 900.0), &|_| true);
        assert!(
            fine.drawn.len() > coarse.drawn.len(),
            "{} against {}",
            fine.drawn.len(),
            coarse.drawn.len()
        );
        let mut roots = header.roots.clone();
        roots.sort_unstable();
        assert_eq!(coarse.drawn, roots);
    }

    /// The rule a frame's correctness rests on: a cluster whose children have not streamed in
    /// is drawn itself, and the pages are asked for. Never a hole.
    #[test]
    fn a_cluster_whose_children_are_missing_is_drawn_and_its_pages_requested() {
        let header = header(&dag());
        // Only the root pages are there, which is what has just been spawned looks like.
        let resident = |page: u32| page < header.root_pages;
        let selection = select(&header, &view(0.001, 4000.0), &resident);
        assert!(!selection.drawn.is_empty(), "nothing was drawn");
        for &index in &selection.drawn {
            assert!(
                resident(header.clusters[index as usize].page),
                "a cluster was drawn out of a page that is not resident"
            );
        }
        assert!(
            !selection.requested.is_empty(),
            "a cut this fine wants pages it has not got"
        );
        for &page in &selection.requested {
            assert!(!resident(page), "a resident page was requested");
        }
        // And the requests settle: feeding them back in, a few rounds get there.
        let mut have: std::collections::BTreeSet<u32> = (0..header.root_pages).collect();
        let mut rounds = 0;
        loop {
            let selection = select(&header, &view(0.001, 4000.0), &|page| have.contains(&page));
            if selection.requested.is_empty() {
                break;
            }
            have.extend(selection.requested);
            rounds += 1;
            assert!(rounds < 64, "the request loop does not settle");
        }
        assert!(
            rounds > 1,
            "the requests arrived in one round, so nothing streamed"
        );
    }

    /// Nothing outside the view is drawn, and its subtree is not even looked at — which is
    /// what the walk is for.
    #[test]
    fn a_cluster_outside_the_view_takes_its_subtree_with_it() {
        let header = header(&dag());
        // A frustum looking the other way, far from the sphere at the origin.
        let projection = ackee_core::math::camera::rh::proj::directx::perspective(
            60f32.to_radians(),
            1.0,
            0.1,
            100.0,
        );
        let away = ackee_core::math::camera::rh::view::look_at_mat4(
            Vec3::new(0.0, 0.0, 60.0),
            Vec3::new(0.0, 0.0, 200.0),
            Vec3::Y,
        );
        let selection = select(
            &header,
            &ClusterView {
                camera: Vec3::new(0.0, 0.0, 60.0),
                scale: 900.0,
                error: 0.01,
                frustum: Some(Frustum::new(&(projection * away))),
                cone_culling: false,
                perspective: true,
                max_error: f32::INFINITY,
            },
            &|_| true,
        );
        assert!(
            selection.drawn.is_empty(),
            "{} clusters were drawn behind the camera",
            selection.drawn.len()
        );
    }

    /// A header whose clusters or groups point at nothing must not panic: it came off a disk.
    #[test]
    fn a_header_with_nothing_in_it_selects_nothing() {
        let empty = GeometryHeader::default();
        assert_eq!(
            select(&empty, &view(1.0, 900.0), &|_| true),
            Selection::default()
        );
    }
}
