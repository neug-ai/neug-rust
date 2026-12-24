// Copyright 2026 Alibaba Group Holding Limited.
// SPDX-License-Identifier: Apache-2.0

use super::Native;
use petgraph::{Direction, visit::*};
use std::collections::VecDeque;

// petgraph 0.8 Csr only supplies outgoing neighbors. For Kosaraju we
// construct a second, transposed Csr and report its setup cost separately.
pub struct Both<'a>(pub &'a Native, pub &'a Native);

impl GraphBase for Both<'_> {
    type NodeId = u32;
    type EdgeId = usize;
}
impl Visitable for Both<'_> {
    type Map = <Native as Visitable>::Map;
    fn visit_map(&self) -> Self::Map {
        self.0.visit_map()
    }
    fn reset_map(&self, map: &mut Self::Map) {
        self.0.reset_map(map);
    }
}
impl<'a> IntoNeighbors for &'a Both<'_> {
    type Neighbors = <&'a Native as IntoNeighbors>::Neighbors;
    fn neighbors(self, u: u32) -> Self::Neighbors {
        self.0.neighbors(u)
    }
}
impl IntoNodeIdentifiers for &Both<'_> {
    type NodeIdentifiers = <&'static Native as IntoNodeIdentifiers>::NodeIdentifiers;
    fn node_identifiers(self) -> Self::NodeIdentifiers {
        self.0.node_identifiers()
    }
}
impl IntoNeighborsDirected for &Both<'_> {
    type NeighborsDirected = Self::Neighbors;
    fn neighbors_directed(self, u: u32, d: Direction) -> Self::Neighbors {
        if d == Direction::Incoming {
            self.1.neighbors(u)
        } else {
            self.0.neighbors(u)
        }
    }
}

pub fn bfs<G: IntoNeighbors + Visitable>(g: G, start: G::NodeId) -> Vec<G::NodeId> {
    let mut visit = Bfs::new(g, start);
    std::iter::from_fn(|| visit.next(g)).collect()
}

pub fn dfs<G: IntoNeighbors + Visitable>(g: G, start: G::NodeId) -> Vec<G::NodeId> {
    let mut visit = Dfs::new(g, start);
    std::iter::from_fn(|| visit.next(g)).collect()
}

// Same dense marks on both sides, possible only because this fixture has
// one label, known node bounds and a predictable selection.
pub fn dense_bfs<G: IntoNeighbors>(
    g: G,
    start: G::NodeId,
    n: usize,
    index: impl Fn(G::NodeId) -> usize,
) -> Vec<G::NodeId> {
    let mut seen = vec![false; n];
    let mut order = Vec::new();
    let mut q = VecDeque::from([start]);
    seen[index(start)] = true;
    while let Some(u) = q.pop_front() {
        order.push(u);
        for v in g.neighbors(u) {
            if !std::mem::replace(&mut seen[index(v)], true) {
                q.push_back(v);
            }
        }
    }
    order
}

// Sparse push kernel, not petgraph's dense page_rank implementation.
pub fn rank<G: IntoNeighbors + IntoNodeIdentifiers>(
    g: G,
    n: usize,
    index: impl Fn(G::NodeId) -> usize,
) -> Vec<f64> {
    let mut degree = vec![0usize; n];
    for u in g.node_identifiers() {
        degree[index(u)] = g.neighbors(u).count();
    }
    let mut score = vec![1.0 / n as f64; n];
    let mut next = vec![0.0; n];
    for _ in 0..10 {
        let sinks: f64 = score
            .iter()
            .zip(&degree)
            .filter_map(|(&v, &d)| (d == 0).then_some(v))
            .sum();
        next.fill((0.15 + 0.85 * sinks) / n as f64);
        for u in g.node_identifiers() {
            let i = index(u);
            if degree[i] == 0 {
                continue;
            }
            let part = 0.85 * score[i] / degree[i] as f64;
            for v in g.neighbors(u) {
                next[index(v)] += part;
            }
        }
        std::mem::swap(&mut score, &mut next);
    }
    score
}

pub fn scan<G: IntoNeighbors + IntoNodeIdentifiers>(
    g: G,
    index: impl Fn(G::NodeId) -> usize,
) -> u64 {
    let mut sum = 0;
    for u in g.node_identifiers() {
        for v in g.neighbors(u) {
            sum += index(v) as u64 + 1;
        }
    }
    sum
}

pub fn weighted<G: IntoEdges<EdgeWeight = f64> + IntoNodeIdentifiers>(
    g: G,
    index: impl Fn(G::NodeId) -> usize,
) -> u64 {
    let mut sum = 0;
    for u in g.node_identifiers() {
        for e in g.edges(u) {
            sum += (index(e.target()) as u64 + 1) * (*e.weight() as u64);
        }
    }
    sum
}
