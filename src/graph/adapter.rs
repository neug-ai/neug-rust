// Copyright 2026 Alibaba Group Holding Limited.
// SPDX-License-Identifier: Apache-2.0

use super::{Direction, Edges, GraphEdge, GraphView, Neighbors, Nodes};
use crate::Result;
use petgraph::{
    Directed,
    visit::{
        Data, EdgeRef, GraphBase, GraphProp, IntoEdgeReferences, IntoEdges, IntoNeighbors,
        IntoNeighborsDirected, IntoNodeIdentifiers, VisitMap, Visitable,
    },
};
use std::collections::HashSet;

impl GraphBase for GraphView {
    type NodeId = i64;
    // The ordinal in a source's visible outgoing row distinguishes parallel edges.
    type EdgeId = (i64, usize);
}

impl GraphProp for GraphView {
    type EdgeType = Directed;
}

impl Data for GraphView {
    type NodeWeight = ();
    type EdgeWeight = f64;
}

// Local IDs are u32. Allocate 8 KiB bitmap pages on demand for the first
// prefix visited. Never size a bitmap by a global ID or scan the graph up
// front. IDs with a different prefix retain full identity in the sparse set.
type Page = [u64; 1024];

#[derive(Clone, Debug, Default)]
pub struct GraphVisits {
    prefix: i64,
    pages: Vec<Option<Box<Page>>>,
    other: HashSet<i64>,
}

impl GraphVisits {
    fn insert(&mut self, id: i64) -> bool {
        if self.pages.is_empty() {
            self.prefix = id >> 32;
        }
        if id >> 32 != self.prefix {
            return self.other.insert(id);
        }
        let (page, word, mask) = Self::position(id);
        if page >= self.pages.len() {
            self.pages.resize_with(page + 1, || None);
        }
        let bits = self.pages[page].get_or_insert_with(|| Box::new([0; 1024]));
        bits[word] |= mask;
        true
    }

    #[inline]
    fn position(id: i64) -> (usize, usize, u64) {
        let local = id as u32 as usize;
        (local >> 16, (local >> 6) & 1023, 1 << (local & 63))
    }
}

impl VisitMap<i64> for GraphVisits {
    #[inline]
    fn visit(&mut self, id: i64) -> bool {
        let (page, word, mask) = Self::position(id);
        if id >> 32 == self.prefix {
            if let Some(bits) = self.pages.get_mut(page).and_then(Option::as_mut) {
                let fresh = bits[word] & mask == 0;
                bits[word] |= mask;
                return fresh;
            }
        }
        self.insert(id)
    }

    #[inline]
    fn is_visited(&self, &id: &i64) -> bool {
        if id >> 32 != self.prefix {
            return self.other.contains(&id);
        }
        let (page, word, mask) = Self::position(id);
        self.pages
            .get(page)
            .and_then(Option::as_ref)
            .is_some_and(|p| p[word] & mask != 0)
    }

    fn unvisit(&mut self, id: i64) -> bool {
        if id >> 32 != self.prefix {
            return self.other.remove(&id);
        }
        let (page, word, mask) = Self::position(id);
        let Some(bits) = self.pages.get_mut(page).and_then(Option::as_mut) else {
            return false;
        };
        let seen = bits[word] & mask != 0;
        bits[word] &= !mask;
        seen
    }
}

impl Visitable for GraphView {
    type Map = GraphVisits;

    fn visit_map(&self) -> Self::Map {
        GraphVisits::default()
    }

    fn reset_map(&self, map: &mut Self::Map) {
        map.pages.clear();
        map.other.clear();
    }
}

// petgraph cannot return cursor errors. End the iterator and propagate the first
// error from read_graph, so the caller cannot receive a partial success.
impl GraphView {
    #[cold]
    fn record_error(&self, error: crate::Error) {
        self.traversal_error.borrow_mut().get_or_insert(error);
    }

    #[inline(always)]
    fn record<T>(&self, result: Result<T>) -> Option<T> {
        result.map_err(|e| self.record_error(e)).ok()
    }

    #[inline]
    fn traverse<I>(&self, iter: Result<I>) -> Traverse<'_, I> {
        Traverse {
            graph: self,
            iter: self.record(iter),
        }
    }
}

pub struct Traverse<'g, I> {
    graph: &'g GraphView,
    iter: Option<I>,
}

impl<I: Iterator<Item = Result<T>>, T> Iterator for Traverse<'_, I> {
    type Item = T;

    #[inline(always)]
    fn next(&mut self) -> Option<T> {
        self.graph.record(self.iter.as_mut()?.next()?)
    }
}

impl<'g> IntoNodeIdentifiers for &'g GraphView {
    type NodeIdentifiers = Traverse<'g, Nodes<'g>>;

    #[inline]
    fn node_identifiers(self) -> Self::NodeIdentifiers {
        self.traverse(self.try_nodes())
    }
}

impl<'g> IntoNeighbors for &'g GraphView {
    type Neighbors = Traverse<'g, Neighbors<'g>>;

    #[inline(always)]
    fn neighbors(self, node: i64) -> Self::Neighbors {
        self.traverse(self.try_neighbors(node, Direction::Outgoing))
    }
}

impl IntoNeighborsDirected for &GraphView {
    type NeighborsDirected = Self::Neighbors;

    #[inline(always)]
    fn neighbors_directed(self, node: i64, dir: petgraph::Direction) -> Self::NeighborsDirected {
        let direction = match dir {
            petgraph::Outgoing => Direction::Outgoing,
            petgraph::Incoming => Direction::Incoming,
        };
        self.traverse(self.try_neighbors(node, direction))
    }
}

#[derive(Clone, Copy, Debug)]
pub struct PetEdge(GraphEdge, usize);

impl EdgeRef for PetEdge {
    type NodeId = i64;
    type EdgeId = (i64, usize);
    type Weight = f64;

    fn source(&self) -> i64 {
        self.0.source
    }
    fn target(&self) -> i64 {
        self.0.target
    }
    fn weight(&self) -> &f64 {
        &self.0.weight
    }
    fn id(&self) -> Self::EdgeId {
        (self.0.source, self.1)
    }
}

pub struct Outgoing<'g>(std::iter::Enumerate<Traverse<'g, Edges<'g>>>);

impl Iterator for Outgoing<'_> {
    type Item = PetEdge;
    #[inline]
    fn next(&mut self) -> Option<PetEdge> {
        self.0.next().map(|(index, edge)| PetEdge(edge, index))
    }
}

impl<'g> IntoEdges for &'g GraphView {
    type Edges = Outgoing<'g>;

    #[inline]
    fn edges(self, node: i64) -> Self::Edges {
        Outgoing(
            self.traverse(self.try_edges(node, Direction::Outgoing))
                .enumerate(),
        )
    }
}

pub struct AllEdges<'g> {
    nodes: Traverse<'g, Nodes<'g>>,
    row: Option<Outgoing<'g>>,
}

impl Iterator for AllEdges<'_> {
    type Item = PetEdge;

    fn next(&mut self) -> Option<PetEdge> {
        loop {
            if let Some(edge) = self.row.as_mut().and_then(Iterator::next) {
                return Some(edge);
            }
            let node = self.nodes.next()?;
            self.row = Some(self.nodes.graph.edges(node));
        }
    }
}

impl<'g> IntoEdgeReferences for &'g GraphView {
    type EdgeRef = PetEdge;
    type EdgeReferences = AllEdges<'g>;

    fn edge_references(self) -> Self::EdgeReferences {
        AllEdges {
            nodes: self.node_identifiers(),
            row: None,
        }
    }
}
