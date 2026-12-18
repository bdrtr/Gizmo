use gizmo_physics_core::BodyHandle;
/// Island-Based Parallel Solver
///
/// Splits the physics world into connected components (islands).
/// Islands that are independent of each other are solved in parallel with Rayon by PhysicsWorld.
/// Islands that are not moving go to sleep and are skipped entirely.
use gizmo_physics_core::ContactManifold;

// ─────────────────────────────────────────────────────────────────────────────
// Island veri yapısı
// ─────────────────────────────────────────────────────────────────────────────

/// A single physics island — dynamic bodies that are in contact with one another
#[derive(Debug, Clone, PartialEq)]
pub struct Island {
    /// Bu island'a ait manifold indisleri (orijinal Vec'teki)
    pub manifold_indices: Vec<usize>,
    /// Sleep state: true once every body in the island is slow enough
    pub sleeping: bool,
}

// ─────────────────────────────────────────────────────────────────────────────
// IslandManager
// ─────────────────────────────────────────────────────────────────────────────

/// Dense assignment in input order. The solver scatters manifolds directly
/// into pre-sized groups, without building an index list per island first.
#[derive(Default)]
pub(crate) struct IslandPartition {
    island_of: Vec<usize>,
    counts: Vec<usize>,
}

impl IslandPartition {
    fn islands(&self) -> Vec<Island> {
        let mut islands: Vec<_> = self
            .counts
            .iter()
            .map(|&count| Island {
                manifold_indices: Vec::with_capacity(count),
                sleeping: false,
            })
            .collect();
        for (i, &island) in self.island_of.iter().enumerate() {
            islands[island].manifold_indices.push(i);
        }
        islands
    }
}

/// Namespace for the island partitioning routines — a zero-sized, stateless type whose
/// methods are all associated functions.
///
/// It deliberately keeps nothing between calls: the partition is recomputed from the
/// current contact set every substep, so islands never go stale when bodies are added,
/// removed or re-indexed. Nothing here touches body state; the caller decides what to do
/// with the returned grouping.
#[derive(Debug, Clone, Copy, Default)]
pub struct IslandManager;

impl IslandManager {
    /// Partition manifolds into connected components (islands).
    /// Two manifolds belong to the same island ↔ they share a dynamic body.
    ///
    /// Algorithm: union-find (path compression + rank)
    pub fn build_islands(
        manifolds: &[ContactManifold],
        entity_is_dynamic: &impl Fn(BodyHandle) -> bool,
    ) -> Vec<Island> {
        Self::build_islands_with_joints(manifolds, &[], entity_is_dynamic).0
    }

    /// [`build_islands`](Self::build_islands), with the joints as edges too: two manifolds share an
    /// island when a path of contacts **and joints** through dynamic bodies joins them. Returns the
    /// islands and, for each entry of `joints`, the island it belongs to — `None` for a joint none of
    /// whose dynamic bodies reaches a contact (a chain hanging free, a pendulum), and for a `None`
    /// entry (a broken joint, or one whose bodies are gone).
    ///
    /// Joints are edges because the solver solves an island's joints in the same sweeps as its
    /// contacts: a body held by a joint and touched by a contact needs both in one solve, or each
    /// undoes the other (`pipeline.rs`, `solve_island_contacts`). With no joints the islands are
    /// exactly `build_islands`', in the same order.
    pub(crate) fn build_islands_with_joints(
        manifolds: &[ContactManifold],
        joints: &[Option<(BodyHandle, BodyHandle)>],
        entity_is_dynamic: &impl Fn(BodyHandle) -> bool,
    ) -> (Vec<Island>, Vec<Option<usize>>) {
        let mut node: rustc_hash::FxHashMap<u32, usize> = rustc_hash::FxHashMap::default();
        node.reserve(manifolds.len());
        let node_of =
            |body: BodyHandle, parent: &mut Vec<usize>, rank: &mut Vec<u8>| -> Option<usize> {
                if !entity_is_dynamic(body) {
                    return None;
                }
                Some(*node.entry(body.id()).or_insert_with(|| {
                    parent.push(parent.len());
                    rank.push(0);
                    parent.len() - 1
                }))
            };
        let (partition, joint_island) = Self::build(
            manifolds.iter().map(|m| [m.entity_a, m.entity_b]),
            manifolds.len(),
            joints,
            0,
            node_of,
        );
        (partition.islands(), joint_island)
    }

    /// [`build_islands_with_joints`](Self::build_islands_with_joints) for manifolds and joints
    /// given by their bodies' indices in the world's rows (`ends`, one pair a manifold, as the
    /// narrow phase found them): the same islands, in the same order, with no id looked up —
    /// two hash lookups a manifold end, on the thread the whole solve waits for.
    pub(crate) fn build_islands_by_index(
        ends: impl ExactSizeIterator<Item = [u32; 2]>,
        joints: &[Option<(u32, u32)>],
        is_dynamic: impl Fn(usize) -> bool,
        bodies: usize,
    ) -> (IslandPartition, Vec<Option<usize>>) {
        let count = ends.len();
        // When there are at least as many contact ends as rows, use rows
        // as union-find nodes. Sparse scenes keep compact nodes so a handful
        // of awake bodies does not require three full-world arrays.
        if bodies <= count.saturating_mul(2) {
            return Self::build(ends, count, joints, bodies, |body, _, _| {
                let row = body as usize;
                is_dynamic(row).then_some(row)
            });
        }

        let mut node = vec![u32::MAX; bodies];
        let node_of = |body: u32, parent: &mut Vec<usize>, rank: &mut Vec<u8>| -> Option<usize> {
            if !is_dynamic(body as usize) {
                return None;
            }
            let slot = &mut node[body as usize];
            if *slot == u32::MAX {
                parent.push(parent.len());
                rank.push(0);
                *slot = (parent.len() - 1) as u32;
            }
            Some(*slot as usize)
        };
        Self::build(ends, count, joints, 0, node_of)
    }

    /// The union-find both builders share. `node_of` names a body's node, making it on first
    /// sight unless the caller preallocated body rows. An island is a connected set of
    /// manifolds, and the islands come in the order of their first manifolds.
    fn build<E: Copy>(
        ends: impl Iterator<Item = [E; 2]>,
        manifold_count: usize,
        joints: &[Option<(E, E)>],
        initial_nodes: usize,
        mut node_of: impl FnMut(E, &mut Vec<usize>, &mut Vec<u8>) -> Option<usize>,
    ) -> (IslandPartition, Vec<Option<usize>>) {
        if manifold_count == 0 {
            return (IslandPartition::default(), vec![None; joints.len()]);
        }

        // ── Union-find over the dynamic bodies ────────────────────────────────
        // A static or kinematic body joins nothing: it can be touched by any number of islands,
        // which never exchange an impulse through it.
        let mut parent: Vec<usize> = (0..initial_nodes).collect();
        let mut rank = vec![0u8; initial_nodes];
        if initial_nodes == 0 {
            // Compact nodes are appended on first use. A stack typically
            // introduces one dynamic body per contact pair.
            parent.reserve(manifold_count);
            rank.reserve(manifold_count);
        }

        fn find(parent: &mut [usize], mut i: usize) -> usize {
            while parent[i] != i {
                parent[i] = parent[parent[i]]; // Path splitting / compression
                i = parent[i];
            }
            i
        }

        fn union(parent: &mut [usize], rank: &mut [u8], a: usize, b: usize) {
            let ra = find(parent, a);
            let rb = find(parent, b);
            if ra == rb {
                return;
            }
            // Rank-based union
            match rank[ra].cmp(&rank[rb]) {
                std::cmp::Ordering::Less => parent[ra] = rb,
                std::cmp::Ordering::Greater => parent[rb] = ra,
                std::cmp::Ordering::Equal => {
                    parent[rb] = ra;
                    rank[ra] += 1;
                }
            }
        }

        // Each manifold's dynamic node (either body's: they are joined), or none.
        let mut manifold_node: Vec<usize> = Vec::with_capacity(manifold_count);
        for [a, b] in ends {
            let a = node_of(a, &mut parent, &mut rank);
            let b = node_of(b, &mut parent, &mut rank);
            if let (Some(a), Some(b)) = (a, b) {
                union(&mut parent, &mut rank, a, b);
            }
            manifold_node.push(a.or(b).unwrap_or(usize::MAX));
        }
        let joint_node: Vec<Option<usize>> = joints
            .iter()
            .map(|pair| {
                let (a, b) = (*pair)?;
                let a = node_of(a, &mut parent, &mut rank);
                let b = node_of(b, &mut parent, &mut rank);
                if let (Some(a), Some(b)) = (a, b) {
                    union(&mut parent, &mut rank, a, b);
                }
                a.or(b)
            })
            .collect();

        // ── Group the manifolds by root ───────────────────────────────────────
        // A manifold with no dynamic body (two kinematic bodies, say) is an island of its own.
        let n = manifold_count;
        // Islands in the order of their first manifold, each one's manifolds in order — a fixed
        // order from process to process, which the solve, its warm start and debugging rely on
        // (islands are disjoint, so the physics would not care). A root's island is opened when its
        // first manifold comes up, so walking the manifolds in order builds them sorted. They were
        // gathered in a `std` hash map by root — whose order changes from process to process — and
        // sorted after; the roots are node indices, so a vector indexes them.
        let mut island_of_root: Vec<usize> = vec![usize::MAX; parent.len()];
        // Once all unions are complete the nodes can be replaced in place
        // by island ids. A manifold without a dynamic end has no shared root.
        let mut island_of = manifold_node;
        let mut counts = Vec::new();
        for slot in &mut island_of {
            let island = if *slot == usize::MAX {
                counts.len()
            } else {
                let root = find(&mut parent, *slot);
                if island_of_root[root] == usize::MAX {
                    island_of_root[root] = counts.len();
                }
                island_of_root[root]
            };
            if island == counts.len() {
                counts.push(0);
            }
            counts[island] += 1;
            *slot = island;
        }
        let joint_island = joint_node
            .into_iter()
            .map(|k| {
                k.and_then(|k| {
                    let island = island_of_root[find(&mut parent, k)];
                    (island != usize::MAX).then_some(island)
                })
            })
            .collect();
        // Hot path (per substep) → trace. Shows how the contact set partitioned into
        // independently-solvable islands (drives the parallel solve + sleep decisions).
        tracing::trace!(
            manifold_count = n,
            island_count = counts.len(),
            "contact islands built"
        );
        (IslandPartition { island_of, counts }, joint_island)
    }

    /// Split manifolds by island group — each island gets its own manifold Vec
    pub fn split_manifolds(
        manifolds: Vec<ContactManifold>,
        islands: &[Island],
    ) -> Vec<Vec<ContactManifold>> {
        let mut manifold_opts: Vec<Option<ContactManifold>> =
            manifolds.into_iter().map(Some).collect();

        islands
            .iter()
            .map(|island| {
                let mut indices = island.manifold_indices.clone();
                indices.sort_unstable(); // Deterministik çözüm sırası için sort
                indices
                    .into_iter()
                    .filter_map(|i| manifold_opts[i].take())
                    .collect()
            })
            .collect()
    }

    /// [`split_manifolds`](Self::split_manifolds) with each manifold's bodies' indices
    /// (`build_islands_by_index`'s `ends`) carried along: the same groups in the same order. Each
    /// manifold moves once, straight into its island's list.
    pub(crate) fn split_by_island<T>(
        manifolds: Vec<ContactManifold>,
        ends: Vec<T>,
        partition: IslandPartition,
    ) -> Vec<(Vec<ContactManifold>, Vec<T>)> {
        let IslandPartition { island_of, counts } = partition;
        debug_assert_eq!(island_of.len(), manifolds.len());
        debug_assert_eq!(island_of.len(), ends.len());
        // A single island already owns both inputs in solver order.
        if counts.len() == 1 {
            return vec![(manifolds, ends)];
        }
        let mut groups: Vec<_> = counts
            .into_iter()
            .map(|count| (Vec::with_capacity(count), Vec::with_capacity(count)))
            .collect();
        for ((island, manifold), end) in island_of.into_iter().zip(manifolds).zip(ends) {
            let (group, group_ends) = &mut groups[island];
            group.push(manifold);
            group_ends.push(end);
        }
        groups
    }

    /// Decide whether the island may go to sleep.
    /// If the total impulse across all its contact points is under the threshold → sleep
    pub fn should_sleep(manifolds: &[ContactManifold], impulse_threshold: f32) -> bool {
        if manifolds.is_empty() {
            return false;
        }

        manifolds.iter().all(|m| {
            m.lifetime > 3 && // En az birkaç frame aktif olmalı (warm-up)
            m.contacts.iter().all(|c| {
                c.normal_impulse.abs() < impulse_threshold
                    && c.tangent_impulse.length() < impulse_threshold
            })
        })
    }
}

// ─────────────────────────────────────────────────────────────────────────────
// PhysicsMetrics — Profiling
// ─────────────────────────────────────────────────────────────────────────────

/// Profiling counters for the last completed `PhysicsWorld::step`.
///
/// Purely observational: nothing here is read back by the simulation, so the measurement
/// cannot perturb the result and these values are excluded from the world's serialized
/// state. They are therefore *not* part of the replay/rollback state either — two runs
/// that hash identically will still report different timings.
///
/// **Accumulation window.** One render frame may run many fixed substeps. The timers and
/// the contact/island counts are zeroed at the start of a step and summed over every
/// substep of that step; the body counts are sampled once, after the last substep. A step
/// whose accumulator had not filled therefore reports zeroed timers with fresh body
/// counts, while a step that returns before simulating anything — paused, or servicing a
/// rewind — leaves the whole struct holding the previous frame's numbers.
#[derive(Debug, Default, Clone)]
#[non_exhaustive]
pub struct PhysicsMetrics {
    /// Wall-clock milliseconds spent updating broadphase proxies and gathering candidate
    /// pairs.
    pub broadphase_ms: f32,
    /// Wall-clock milliseconds spent turning candidate pairs into contact manifolds,
    /// including the collision/trigger event bookkeeping that runs with it.
    pub narrowphase_ms: f32,
    /// Wall-clock milliseconds spent in the constraint solve — contacts *and* joints are
    /// one stage here, so a heavy ragdoll shows up in this number and not elsewhere.
    pub solver_ms: f32,
    /// Wall time partitioning contacts and assigning joints to islands.
    pub island_build_ms: f32,
    /// Wall time running all island jobs, including scheduling and waiting for workers.
    pub island_solve_ms: f32,
    /// Wall time committing island results and releasing retired manifolds.
    pub island_writeback_ms: f32,
    /// Support ordering and depth calculation, summed across islands.
    ///
    /// Unlike the three wall timers above, the order, prepare, sweep and relax
    /// counters overlap across parallel islands and can exceed `solver_ms`.
    pub solver_order_ms: f32,
    /// Of [`solver_ms`](Self::solver_ms): building the per-contact constraint rows.
    pub solver_prepare_ms: f32,
    /// Of [`solver_ms`](Self::solver_ms): the biased sweeps, the main iteration.
    pub solver_sweep_ms: f32,
    /// Of [`solver_ms`](Self::solver_ms): the relax pass that applies restitution.
    pub solver_relax_ms: f32,
    /// Of [`narrowphase_ms`](Self::narrowphase_ms): the collision maths itself — shape
    /// dispatch, SAT, GJK.
    ///
    /// Worth having beside its twin below: `docs/ENGINE.md` §7 records that box-box SAT is
    /// ~3 % of a frame, and the pair of numbers is what keeps that claim checkable rather
    /// than remembered.
    pub narrowphase_dispatch_ms: f32,
    /// Of [`narrowphase_ms`](Self::narrowphase_ms): everything around the maths — material
    /// combination, warm-starting, the contact cache, collision events.
    pub narrowphase_manifold_ms: f32,
    /// Wall-clock milliseconds spent in *both* integration stages: velocity integration
    /// before the solver and position integration plus CCD resolution after it.
    pub integration_ms: f32,
    /// Islands built, summed over the step's substeps — with several substeps this is a
    /// multiple of the islands actually present, not the current partition size.
    pub island_count: usize,
    /// Dynamic bodies asleep after the last substep. Static and kinematic bodies are never
    /// counted even when they carry the sleeping flag — which static bodies built through
    /// `RigidBody::new_static` do from the start.
    pub sleeping_count: usize,
    /// Contact *points* — not manifolds — fed to the solver.
    pub contact_count: usize,
    /// Bodies registered in the world after the last substep, all body types included.
    pub body_count: usize,
    /// Biased contact sweeps the solver actually ran, summed over the step's islands *and*
    /// substeps. Divide by [`island_count`](Self::island_count) for a per-island average.
    ///
    /// This is the *effective* sweep count the depth-adaptive policy handed out, which is not
    /// [`ConstraintSolver::iterations`](crate::solver::ConstraintSolver::iterations): a deep
    /// island gets `min(96, max(iterations, max(28, 3·depth/2)))` instead, so the configured
    /// value is a floor the caller cannot lower unless
    /// [`adaptive_iterations`](crate::solver::ConstraintSolver::adaptive_iterations) is off.
    ///
    /// Read it when you want to know where solver time is going — the sweep count, not the
    /// per-contact cost, is what makes a large contact island expensive — and when you want to
    /// know whether a change to the sweep policy touched a given scene at all. A test that
    /// passes without this number moving has not exercised the policy.
    pub solver_sweeps: usize,
    /// Largest island support depth seen this step, over islands and substeps.
    ///
    /// Support depth is the BFS eccentricity of the island's contact graph rooted at its
    /// static/kinematic anchors — or, for an island with no anchor at all, at its lowest-indexed
    /// body. It is the sole input to the adaptive sweep count above.
    ///
    /// Do not read it as a stack height. For a column it is the height, but for a
    /// mutually-touching cluster it is the cluster's diameter, and for a wide block it is the
    /// height while saying nothing about the mass riding on it.
    pub max_island_depth: u32,
}

impl PhysicsMetrics {
    /// Emit the whole set as a single `tracing` event at debug level.
    ///
    /// Nothing is drawn or printed to stdout: the line only appears if a subscriber is installed
    /// and enables debug for this crate. (It was `print_hud` until 2026-11-21, a name that
    /// promised both.)
    pub fn log_debug(&self) {
        tracing::debug!(
            island_count = self.island_count,
            sleeping_count = self.sleeping_count,
            contact_count = self.contact_count,
            body_count = self.body_count,
            solver_sweeps = self.solver_sweeps,
            max_island_depth = self.max_island_depth,
            broadphase_ms = self.broadphase_ms,
            narrowphase_ms = self.narrowphase_ms,
            solver_ms = self.solver_ms,
            integration_ms = self.integration_ms,
            "[Physics Metrics] Islands:{} Sleep:{} Contacts:{} Bodies:{} Sweeps:{} Depth:{} | Broad:{:.2}ms Narrow:{:.2}ms Solver:{:.2}ms Integrate:{:.2}ms",
            self.island_count, self.sleeping_count, self.contact_count, self.body_count,
            self.solver_sweeps, self.max_island_depth,
            self.broadphase_ms, self.narrowphase_ms, self.solver_ms, self.integration_ms,
        );
    }

    /// Sum of the four phase timers, in milliseconds.
    ///
    /// A lower bound on the real cost of the step rather than a measurement of it: only
    /// the four timed phases are included, so per-frame work outside them — the
    /// rewind-history snapshot, for one — is invisible here.
    pub fn total_ms(&self) -> f32 {
        self.broadphase_ms + self.narrowphase_ms + self.solver_ms + self.integration_ms
    }
}

// ─────────────────────────────────────────────────────────────────────────────
// Testler
// ─────────────────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use gizmo_math::Vec3;
    use gizmo_physics_core::BodyHandle;
    use gizmo_physics_core::{ContactManifold, ContactPoint};

    fn make_manifold(ea: u32, eb: u32) -> ContactManifold {
        let mut m = ContactManifold::new(BodyHandle::from_id(ea), BodyHandle::from_id(eb));
        m.contacts.push(ContactPoint {
            point: Vec3::ZERO,
            normal: Vec3::Y,
            penetration: 0.01,
            local_point_a: Vec3::ZERO,
            local_point_b: Vec3::ZERO,
            normal_impulse: 0.0,
            tangent_impulse: Vec3::ZERO,
            sliding: false,
        });
        m
    }

    #[test]
    fn unused_body_rows_do_not_change_contact_or_joint_assignments() {
        // Eight rows select direct indexing. Adding one unrelated row
        // switches to compact nodes for the same four contacts.
        let ends = [[0, 5], [1, 0], [0, 3], [1, 2]];
        let joints = [Some((3, 4)), Some((4, 5)), Some((6, 7)), None];
        for bodies in [8, 9] {
            let (partition, joint_islands) = IslandManager::build_islands_by_index(
                ends.into_iter(),
                &joints,
                |i| i >= 2,
                bodies,
            );
            assert_eq!(partition.island_of, [0, 1, 0, 2]);
            assert_eq!(partition.counts, [2, 1, 1]);
            assert_eq!(joint_islands, [Some(0), Some(0), None, None]);
        }
    }

    #[test]
    fn partition_preserves_first_seen_order_across_joint_merges_and_static_pairs() {
        // 0 and 1 are static. Their repeated pair must open two separate islands.
        let ends = [[0, 2], [0, 1], [0, 3], [1, 4], [0, 1], [1, 3]];
        let joints = [Some((2, 4)), None, Some((5, 6))];
        let (partition, joint_islands) =
            IslandManager::build_islands_by_index(ends.into_iter(), &joints, |i| i >= 2, 7);
        assert_eq!(partition.island_of, [0, 1, 2, 0, 3, 2]);
        assert_eq!(partition.counts, [2, 1, 2, 1]);
        assert_eq!(joint_islands, [Some(0), None, None]);
        let manifolds = ends.map(|[a, b]| make_manifold(a, b));
        let groups = IslandManager::split_by_island(manifolds.into(), (0..6).collect(), partition);
        assert_eq!(
            groups.into_iter().map(|(_, tags)| tags).collect::<Vec<_>>(),
            [vec![0, 3], vec![1], vec![2, 5], vec![4]]
        );
    }

    /// The builder the step uses (`build_islands_by_index`, bodies by row) and the one by id give
    /// the same islands in the same order, the same island for each joint, and the same groups
    /// once split — over a scrambled contact graph with static bodies, joints and a broken one.
    #[test]
    fn the_islands_by_index_are_the_islands_by_id() {
        // Body `i` sits at row `(i * 7) % 40`, so rows and ids disagree; ids 0..5 are static.
        let row = |id: u32| (id * 7) % 40;
        let is_dyn = |e: BodyHandle| e.id() >= 5;
        let mut seed = 12345u32;
        let mut next = || {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            (seed >> 16) % 40
        };
        let manifolds: Vec<ContactManifold> = (0..22)
            .map(|_| {
                let (a, b) = (next(), next());
                make_manifold(a, if a == b { (b + 1) % 40 } else { b })
            })
            .collect();
        let joints_by_id = [
            Some((3u32, 17u32)),
            None,
            Some((22, 9)),
            Some((1, 2)),
            Some((38, 30)),
        ];
        let pair = |j: &Option<(u32, u32)>| {
            j.map(|(a, b)| (BodyHandle::from_id(a), BodyHandle::from_id(b)))
        };
        let joints: Vec<_> = joints_by_id.iter().map(pair).collect();
        let (by_id, joint_by_id) =
            IslandManager::build_islands_with_joints(&manifolds, &joints, &is_dyn);

        let ends: Vec<[u32; 2]> = manifolds
            .iter()
            .map(|m| [row(m.entity_a.id()), row(m.entity_b.id())])
            .collect();
        let joint_rows: Vec<_> = joints_by_id
            .iter()
            .map(|j| j.map(|(a, b)| (row(a), row(b))))
            .collect();
        let dynamic_row = |r: usize| (0..40u32).any(|id| row(id) as usize == r && id >= 5);
        let (by_index, joint_by_index) = IslandManager::build_islands_by_index(
            ends.iter().copied(),
            &joint_rows,
            dynamic_row,
            40,
        );

        assert!(
            by_id.len() > 3,
            "the graph should break into several islands, got {}",
            by_id.len()
        );
        assert_eq!(by_id, by_index.islands());
        assert_eq!(joint_by_id, joint_by_index);

        let pairs_of = |groups: Vec<Vec<ContactManifold>>| -> Vec<Vec<(u32, u32)>> {
            groups
                .into_iter()
                .map(|g| {
                    g.iter()
                        .map(|m| (m.entity_a.id(), m.entity_b.id()))
                        .collect()
                })
                .collect()
        };
        let split_by_id = pairs_of(IslandManager::split_manifolds(manifolds.clone(), &by_id));
        let split = IslandManager::split_by_island(manifolds, ends, by_index);
        for (group, group_ends) in &split {
            for (m, end) in group.iter().zip(group_ends) {
                assert_eq!(
                    *end,
                    [row(m.entity_a.id()), row(m.entity_b.id())],
                    "an end travelled with another manifold"
                );
            }
        }
        assert_eq!(
            split_by_id,
            pairs_of(split.into_iter().map(|(g, _)| g).collect())
        );
    }

    #[test]
    fn test_single_island() {
        // A-B ve B-C → tek island
        let manifolds = vec![make_manifold(1, 2), make_manifold(2, 3)];
        let is_dyn = |e: BodyHandle| e.id() != 0;
        let islands = IslandManager::build_islands(&manifolds, &is_dyn);
        assert_eq!(islands.len(), 1, "A-B and B-C should form one island");
        assert_eq!(islands[0].manifold_indices.len(), 2);
    }

    #[test]
    fn one_island_reuses_both_input_buffers_after_a_joint_merge() {
        let ends = vec![[0, 2], [0, 1]];
        let manifolds = vec![make_manifold(0, 2), make_manifold(0, 1)];
        let (partition, _) = IslandManager::build_islands_by_index(
            ends.iter().copied(),
            &[Some((1, 2))],
            |i| i != 0,
            3,
        );
        let buffers = (manifolds.as_ptr(), ends.as_ptr());
        let groups = IslandManager::split_by_island(manifolds, ends, partition);
        assert_eq!(groups.len(), 1);
        let (contacts, rows) = &groups[0];
        assert_eq!((contacts.as_ptr(), rows.as_ptr()), buffers);
        assert_eq!(rows, &[[0, 2], [0, 1]]);
        assert_eq!(contacts[0].entity_b.id(), 2);
        assert_eq!(contacts[1].entity_b.id(), 1);
    }

    #[test]
    fn test_two_islands() {
        // A-B ve C-D → iki ayrı island
        let manifolds = vec![make_manifold(1, 2), make_manifold(3, 4)];
        let is_dyn = |e: BodyHandle| e.id() != 0;
        let islands = IslandManager::build_islands(&manifolds, &is_dyn);
        assert_eq!(islands.len(), 2, "A-B and C-D should form two islands");
    }

    fn pair(a: u32, b: u32) -> Option<(BodyHandle, BodyHandle)> {
        Some((BodyHandle::from_id(a), BodyHandle::from_id(b)))
    }

    /// A joint is an island edge: two contacts joined only through a chain of joints — whose middle
    /// link touches nothing — are one island, and each joint is in it.
    #[test]
    fn joints_join_the_contacts_they_reach_into_one_island() {
        // 1 rests on the ground (0), 3 on it too; 1–2 and 2–3 are joints, 2 touches nothing.
        let manifolds = vec![make_manifold(0, 1), make_manifold(0, 3)];
        let is_dyn = |e: BodyHandle| e.id() != 0;
        assert_eq!(
            IslandManager::build_islands(&manifolds, &is_dyn).len(),
            2,
            "without the joints, two islands"
        );
        let (islands, of_joint) = IslandManager::build_islands_with_joints(
            &manifolds,
            &[pair(1, 2), pair(2, 3)],
            &is_dyn,
        );
        assert_eq!(islands.len(), 1, "the chain joins them");
        assert_eq!(islands[0].manifold_indices, vec![0, 1]);
        assert_eq!(of_joint, vec![Some(0), Some(0)]);
    }

    /// A joint no contact reaches — a pendulum swinging free, a broken one (`None`) — is in no
    /// island, and the contacts' islands are exactly `build_islands`'.
    #[test]
    fn a_joint_no_contact_reaches_is_in_no_island() {
        let manifolds = vec![
            make_manifold(0, 1),
            make_manifold(2, 3),
            make_manifold(0, 3),
        ];
        let is_dyn = |e: BodyHandle| e.id() != 0;
        // 5 hangs from the static 0 on a joint, and 6–7 swing together; neither touches anything.
        let (islands, of_joint) = IslandManager::build_islands_with_joints(
            &manifolds,
            &[pair(0, 5), None, pair(6, 7)],
            &is_dyn,
        );
        assert_eq!(islands, IslandManager::build_islands(&manifolds, &is_dyn));
        assert_eq!(of_joint, vec![None, None, None]);
        // A joint to a static body is its dynamic body's.
        let (_, of_joint) =
            IslandManager::build_islands_with_joints(&manifolds, &[pair(0, 1)], &is_dyn);
        assert_eq!(of_joint, vec![Some(0)]);
    }

    #[test]
    fn test_empty_manifolds() {
        let is_dyn = |_: BodyHandle| true;
        let islands = IslandManager::build_islands(&[], &is_dyn);
        assert!(islands.is_empty());
    }

    #[test]
    fn test_sleeping_detection() {
        let mut m = make_manifold(1, 2);
        m.lifetime = 4;
        m.contacts[0].normal_impulse = 0.001; // Çok düşük
        assert!(IslandManager::should_sleep(&[m], 0.01));

        let mut m2 = make_manifold(1, 2);
        m2.lifetime = 4;
        m2.contacts[0].normal_impulse = 100.0; // Yüksek aktivite
        assert!(!IslandManager::should_sleep(&[m2], 0.01));
    }
}
