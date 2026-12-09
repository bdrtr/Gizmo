//! Networks of places: what is connected to what, and the shortest line between two.
//!
//! A strategy game's logistics are a graph — road cells joined to their neighbours, depots joined
//! by roads, rail stations by track — and it asks two questions of it every time the network
//! changes: *which depots are connected to the town center?* and *what is the shortest line from
//! here to there?* [`Graph`] answers both over the game's own keys (cells, building ids), with no
//! grid or world behind it.
//!
//! Deterministic: nodes and their edges are kept in key order, ties in a search are broken by key,
//! so a lockstep simulation gets the same answer on every machine.

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet, BinaryHeap};

/// An undirected graph with weighted edges between keys.
#[derive(Clone, Debug)]
pub struct Graph<K> {
    edges: BTreeMap<K, BTreeMap<K, f32>>,
}

impl<K> Default for Graph<K> {
    fn default() -> Self {
        Self {
            edges: BTreeMap::new(),
        }
    }
}

impl<K: Copy + Ord> Graph<K> {
    /// An empty graph.
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds `node` with no edges (nothing if it is there).
    pub fn add_node(&mut self, node: K) {
        self.edges.entry(node).or_default();
    }

    /// Joins `a` and `b` with an edge `length` long (both added if missing; a second edge between
    /// them replaces the first). A negative or non-finite length counts as 0; an edge from a node
    /// to itself is ignored.
    pub fn add_edge(&mut self, a: K, b: K, length: f32) {
        if a == b {
            self.add_node(a);
            return;
        }
        let length = if length.is_finite() {
            length.max(0.0)
        } else {
            0.0
        };
        self.edges.entry(a).or_default().insert(b, length);
        self.edges.entry(b).or_default().insert(a, length);
    }

    /// Removes the edge between `a` and `b`, if there is one.
    pub fn remove_edge(&mut self, a: K, b: K) {
        if let Some(e) = self.edges.get_mut(&a) {
            e.remove(&b);
        }
        if let Some(e) = self.edges.get_mut(&b) {
            e.remove(&a);
        }
    }

    /// Removes `node` and every edge to it.
    pub fn remove_node(&mut self, node: K) {
        if let Some(edges) = self.edges.remove(&node) {
            for other in edges.keys() {
                if let Some(e) = self.edges.get_mut(other) {
                    e.remove(&node);
                }
            }
        }
    }

    /// Whether `node` is in the graph.
    pub fn contains(&self, node: K) -> bool {
        self.edges.contains_key(&node)
    }

    /// How many nodes there are.
    pub fn len(&self) -> usize {
        self.edges.len()
    }

    /// Whether there are none.
    pub fn is_empty(&self) -> bool {
        self.edges.is_empty()
    }

    /// `node`'s neighbours and the edges' lengths, in key order (empty for a node not there).
    pub fn neighbours(&self, node: K) -> impl Iterator<Item = (K, f32)> + '_ {
        self.edges
            .get(&node)
            .into_iter()
            .flat_map(|e| e.iter().map(|(&k, &l)| (k, l)))
    }

    /// Every node reachable from `from`, `from` included (empty if it is not in the graph).
    pub fn reachable(&self, from: K) -> BTreeSet<K> {
        let mut seen = BTreeSet::new();
        if !self.contains(from) {
            return seen;
        }
        let mut stack = vec![from];
        seen.insert(from);
        while let Some(at) = stack.pop() {
            for (next, _) in self.neighbours(at) {
                if seen.insert(next) {
                    stack.push(next);
                }
            }
        }
        seen
    }

    /// Whether `a` and `b` are connected (a node is connected to itself).
    pub fn connected(&self, a: K, b: K) -> bool {
        self.contains(b) && self.reachable(a).contains(&b)
    }

    /// The connected parts, each in key order, ordered by their smallest key.
    pub fn components(&self) -> Vec<Vec<K>> {
        let mut left: BTreeSet<K> = self.edges.keys().copied().collect();
        let mut out = Vec::new();
        while let Some(&first) = left.iter().next() {
            let part = self.reachable(first);
            for k in &part {
                left.remove(k);
            }
            out.push(part.into_iter().collect());
        }
        out
    }

    /// The shortest line from `from` to `to`: its length and its nodes, `from` first and `to` last.
    /// Of equally short lines, the one through smaller keys first. `None` when they are not
    /// connected.
    pub fn shortest(&self, from: K, to: K) -> Option<(f32, Vec<K>)> {
        if !self.contains(from) || !self.contains(to) {
            return None;
        }
        let mut best: BTreeMap<K, (f32, Option<K>)> = BTreeMap::new();
        let mut done: BTreeSet<K> = BTreeSet::new();
        let mut open = BinaryHeap::new();
        best.insert(from, (0.0, None));
        open.push(Open(0.0, from));
        while let Some(Open(length, at)) = open.pop() {
            if !done.insert(at) {
                continue;
            }
            if at == to {
                let mut line = vec![to];
                let mut k = to;
                while let Some(&(_, Some(prev))) = best.get(&k) {
                    line.push(prev);
                    k = prev;
                }
                line.reverse();
                return Some((length, line));
            }
            for (next, edge) in self.neighbours(at) {
                if done.contains(&next) {
                    continue;
                }
                let through = length + edge;
                let better = best.get(&next).is_none_or(|&(l, prev)| {
                    through < l || (through == l && prev.is_some_and(|p| at < p))
                });
                if better {
                    best.insert(next, (through, Some(at)));
                    open.push(Open(through, next));
                }
            }
        }
        None
    }
}

/// A search entry: shortest first, then the smaller key.
struct Open<K>(f32, K);

impl<K: Ord> PartialEq for Open<K> {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}

impl<K: Ord> Eq for Open<K> {}

impl<K: Ord> PartialOrd for Open<K> {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl<K: Ord> Ord for Open<K> {
    fn cmp(&self, other: &Self) -> Ordering {
        other
            .0
            .total_cmp(&self.0)
            .then_with(|| other.1.cmp(&self.1))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Two roads: a square 1-2-3-4 with a long diagonal 1-3, and 5-6 apart.
    fn roads() -> Graph<u32> {
        let mut g = Graph::new();
        g.add_edge(1, 2, 1.0);
        g.add_edge(2, 3, 1.0);
        g.add_edge(3, 4, 1.0);
        g.add_edge(4, 1, 1.0);
        g.add_edge(1, 3, 2.5);
        g.add_edge(5, 6, 1.0);
        g.add_node(7);
        g
    }

    #[test]
    fn what_is_connected_to_what() {
        let g = roads();
        assert_eq!(
            g.reachable(1).into_iter().collect::<Vec<_>>(),
            vec![1, 2, 3, 4]
        );
        assert!(g.connected(2, 4));
        assert!(!g.connected(1, 5));
        assert!(g.connected(7, 7));
        assert!(!g.connected(1, 99));
        assert_eq!(g.components(), vec![vec![1, 2, 3, 4], vec![5, 6], vec![7]]);
    }

    #[test]
    fn the_shortest_line_and_its_tie() {
        let g = roads();
        // 1 → 3: through 2 or through 4 (both 2.0, the diagonal is 2.5); through the smaller key.
        assert_eq!(g.shortest(1, 3), Some((2.0, vec![1, 2, 3])));
        assert_eq!(g.shortest(3, 1), Some((2.0, vec![3, 2, 1])));
        assert_eq!(g.shortest(4, 4), Some((0.0, vec![4])));
        assert_eq!(g.shortest(1, 6), None);
    }

    #[test]
    fn a_cut_road_disconnects_and_reroutes() {
        let mut g = roads();
        g.remove_edge(1, 2);
        g.remove_edge(1, 4);
        assert_eq!(
            g.shortest(1, 4),
            Some((3.5, vec![1, 3, 4])),
            "only the diagonal is left"
        );
        g.remove_node(3);
        assert!(!g.connected(1, 4));
        assert_eq!(g.neighbours(1).count(), 0);
    }
}
