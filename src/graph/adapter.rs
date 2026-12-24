// Copyright 2026 Alibaba Group Holding Limited.
// SPDX-License-Identifier: Apache-2.0

use super::{Direction, Edges, GraphEdge, GraphView, Neighbors, Nodes};
use crate::Result;
use petgraph::{
    Directed,
    visit::{
        Data, EdgeRef, GraphBase, GraphProp, IntoEdgeReferences, IntoEdges, IntoNeighbors,
        IntoNeighborsDirected, IntoNodeIdentifiers, Visitable,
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

impl Visitable for GraphView {
    // Encoded multi-label IDs are sparse, even for small projections.
    type Map = HashSet<i64>;

    fn visit_map(&self) -> Self::Map {
        HashSet::new()
    }

    fn reset_map(&self, map: &mut Self::Map) {
        map.clear();
    }
}

// petgraph cannot return cursor errors. End the iterator and propagate the first
// error from read_graph, so the caller cannot receive a partial success.
impl GraphView {
    fn record<T>(&self, result: Result<T>) -> Option<T> {
        result
            .map_err(|e| {
                self.traversal_error.borrow_mut().get_or_insert(e);
            })
            .ok()
    }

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

    fn next(&mut self) -> Option<T> {
        self.graph.record(self.iter.as_mut()?.next()?)
    }
}

impl<'g> IntoNodeIdentifiers for &'g GraphView {
    type NodeIdentifiers = Traverse<'g, Nodes<'g>>;

    fn node_identifiers(self) -> Self::NodeIdentifiers {
        self.traverse(self.try_nodes())
    }
}

impl<'g> IntoNeighbors for &'g GraphView {
    type Neighbors = Traverse<'g, Neighbors<'g>>;

    fn neighbors(self, node: i64) -> Self::Neighbors {
        self.traverse(self.try_neighbors(node, Direction::Outgoing))
    }
}

impl IntoNeighborsDirected for &GraphView {
    type NeighborsDirected = Self::Neighbors;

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
    fn next(&mut self) -> Option<PetEdge> {
        self.0.next().map(|(index, edge)| PetEdge(edge, index))
    }
}

impl<'g> IntoEdges for &'g GraphView {
    type Edges = Outgoing<'g>;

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
