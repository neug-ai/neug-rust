// Copyright 2026 Alibaba Group Holding Limited.
// SPDX-License-Identifier: Apache-2.0

//! Callback-scoped traversal of a named projection in one native read transaction.

use crate::{Connection, Error, Params, Result, ffi, sys};
use std::{
    ffi::c_void,
    marker::PhantomData,
    mem::MaybeUninit,
    panic::{self, AssertUnwindSafe},
};

#[cfg(feature = "petgraph")]
mod adapter;
#[cfg(neug_fast_rows)]
mod rows;

/// Options for a single read of a named projection. Created by [`Connection::graph`].
///
/// The builder borrows the connection. Only [`read`](Self::read) opens a snapshot.
#[must_use = "call .read(...) to traverse the projection"]
pub struct GraphReadBuilder<'a, 'db> {
    conn: &'a mut Connection<'db>,
    name: &'a str,
    weight: Option<&'a str>,
    params: Option<&'a Params>,
}

impl<'a> GraphReadBuilder<'a, '_> {
    /// Use a numeric property shared by all projected relationship types.
    /// Omitting this option gives each edge weight 1.0.
    pub fn weight(mut self, property: &'a str) -> Self {
        self.weight = Some(property);
        self
    }

    /// Supply the projection's predicate parameters for this read.
    pub fn params(mut self, params: &'a Params) -> Self {
        self.params = Some(params);
        self
    }

    /// Run the callback synchronously in one read transaction on an idle connection.
    /// The view and cursors expire on return. Errors from petgraph iterators are
    /// reported here, and panics resume after native cleanup.
    pub fn read<T>(self, run: impl FnOnce(&GraphView) -> Result<T>) -> Result<T> {
        match self.params {
            Some(params) => self
                .conn
                .read_graph_with(self.name, self.weight, params, run),
            None => self.conn.read_graph(self.name, self.weight, run),
        }
    }
}

/// A view borrowed during [`GraphReadBuilder::read`]. Node IDs match Cypher `id(n)`.
/// Neither the graph nor its cursors can leave the callback or cross threads.
pub struct GraphView {
    raw: *const sys::neug_graph_view,
    #[cfg(neug_fast_rows)]
    rows: std::cell::RefCell<rows::Directory>,
    #[cfg(feature = "petgraph")]
    traversal_error: std::cell::RefCell<Option<Error>>,
}

struct Read<F, T> {
    run: Option<F>,
    outcome: Option<std::thread::Result<Result<T>>>,
}

unsafe extern "C" fn invoke<F, T>(
    raw: *const sys::neug_graph_view,
    data: *mut c_void,
    _error: *mut *mut sys::neug_error,
) -> i32
where
    F: FnOnce(&GraphView) -> Result<T>,
{
    // SAFETY: read_graph_with lends this exact stack object exclusively to
    // the synchronous native callback. C never retains either pointer.
    let read = unsafe { &mut *data.cast::<Read<F, T>>() };
    let Some(run) = read.run.take() else {
        return sys::NEUG_ERROR_INTERNAL as i32;
    };
    // Unwinding through C is forbidden. Resume only after native cleanup.
    let outcome = panic::catch_unwind(AssertUnwindSafe(move || -> Result<T> {
        let view = GraphView {
            raw,
            #[cfg(neug_fast_rows)]
            rows: Default::default(),
            #[cfg(feature = "petgraph")]
            traversal_error: Default::default(),
        };
        let value = run(&view)?;
        #[cfg(feature = "petgraph")]
        if let Some(error) = view.traversal_error.into_inner() {
            return Err(error);
        }
        Ok(value)
    }));
    let status = match &outcome {
        Ok(Ok(_)) => sys::NEUG_OK as i32,
        // The original Rust error stays in outcome. C only needs an abort signal.
        Ok(Err(_)) => sys::NEUG_ERROR_QUERY as i32,
        Err(_) => sys::NEUG_ERROR_INTERNAL as i32,
    };
    read.outcome = Some(outcome);
    status
}

impl<'db> Connection<'db> {
    /// Configure a read of a named projection. The name, weight and parameters
    /// are checked when [`GraphReadBuilder::read`] runs.
    ///
    /// ```no_run
    /// # use neug::{Connection, Result, graph::Direction::Outgoing};
    /// # fn costs(conn: &mut Connection<'_>, start: i64) -> Result<()> {
    /// let total = conn.graph("roads").weight("cost").read(|graph| {
    ///     let mut sum = 0.0;
    ///     for edge in graph.try_edges(start, Outgoing)? {
    ///         sum += edge?.weight;
    ///     }
    ///     Ok(sum)
    /// })?;
    /// # Ok(())
    /// # }
    /// ```
    ///
    /// ```compile_fail
    /// # use neug::{Connection, Result};
    /// fn escape(conn: &mut Connection<'_>) -> Result<neug::graph::Nodes<'static>> {
    ///     conn.graph("roads").read(|graph| graph.try_nodes())
    /// }
    /// ```
    ///
    /// ```compile_fail
    /// # use neug::{Connection, Result};
    /// fn nested(conn: &mut Connection<'_>) -> Result<()> {
    ///     conn.graph("roads").read(|_| conn.execute("CREATE (:Place {id: 1})"))
    /// }
    /// ```
    pub fn graph<'a>(&'a mut self, name: &'a str) -> GraphReadBuilder<'a, 'db> {
        GraphReadBuilder {
            conn: self,
            name,
            weight: None,
            params: None,
        }
    }

    /// Borrow a named projection on an idle connection. Use `None` for unit
    /// weights or select a numeric property shared by all projected relations.
    /// A returned error aborts the read. Panics resume after native cleanup.
    /// See [`Connection::graph`] for the builder form.
    pub fn read_graph<T>(
        &mut self,
        name: &str,
        weight: Option<&str>,
        run: impl FnOnce(&GraphView) -> Result<T>,
    ) -> Result<T> {
        self.read_graph_with(name, weight, &Params::new(), run)
    }

    /// Supply the current values for parameters in the projection predicates.
    /// Errors from infallible petgraph iterators are returned by this method.
    pub fn read_graph_with<F, T>(
        &mut self,
        name: &str,
        weight: Option<&str>,
        params: &Params,
        run: F,
    ) -> Result<T>
    where
        F: FnOnce(&GraphView) -> Result<T>,
    {
        self.require_idle()?;
        let conn = self.handle()?;
        crate::projection::validate_namespace(name)?;
        if weight == Some("") {
            return Err(Error::InvalidInput("weight property must be nonempty"));
        }
        let json = params.to_json(false)?;
        let mut read = Read::<F, T> {
            run: Some(run),
            outcome: None,
        };
        // SAFETY: the connection is exclusively borrowed until the synchronous
        // call returns. The inputs and Read<F, T> outlive that call.
        let status = ffi::status(|error| unsafe {
            sys::neug_connection_read_graph(
                conn.as_ptr(),
                ffi::input(name.as_bytes()),
                ffi::input(&json),
                ffi::input(weight.unwrap_or_default().as_bytes()),
                Some(invoke::<F, T>),
                (&mut read as *mut Read<F, T>).cast(),
                error,
            )
        });
        match read.outcome {
            Some(Err(payload)) => panic::resume_unwind(payload),
            Some(Ok(Err(error))) => Err(error),
            Some(Ok(Ok(value))) => status.map(|()| value),
            None => status.and(Err(Error::InvalidResult("missing graph callback"))),
        }
    }
}

/// Which adjacency list to traverse.
#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub enum Direction {
    Outgoing,
    Incoming,
}

/// A visible relationship in its original direction. Parallel edges are distinct.
#[derive(Debug, Copy, Clone, PartialEq)]
pub struct GraphEdge {
    pub source: i64,
    pub target: i64,
    pub relationship_type: u32,
    pub weight: f64,
}

/// A cursor over visible node IDs, including isolated nodes.
pub struct Nodes<'g> {
    cursor: Option<sys::neug_node_cursor>,
    #[cfg(neug_node_ranges)]
    next_id: i64,
    #[cfg(neug_node_ranges)]
    remaining: usize,
    graph: PhantomData<&'g GraphView>,
}

// Native cursor bytes can include C++ padding. Only C reads the opaque state.
struct Row<'g> {
    cursor: MaybeUninit<sys::neug_edge_cursor>,
    graph: PhantomData<&'g GraphView>,
}

/// A cursor over visible edges and their numeric weights.
#[cfg(not(neug_edge_spans))]
pub struct Edges<'g>(Option<Row<'g>>);

/// A cursor over borrowed runs of visible edges and their numeric weights.
#[cfg(neug_edge_spans)]
pub struct Edges<'g> {
    row: Option<Row<'g>>,
    span: sys::neug_edge_span,
    index: usize,
    root: i64,
    direction: Direction,
}

/// A cursor over borrowed runs of visible CSR neighbors, skipping edge weights.
pub struct Neighbors<'g> {
    row: Option<Row<'g>>,
    span: sys::neug_neighbor_span,
}

impl GraphView {
    /// Iterate projected node IDs across all labels.
    #[inline]
    pub fn try_nodes(&self) -> Result<Nodes<'_>> {
        // SAFETY: the view is live for the entire borrow.
        let cursor =
            ffi::output(|out, error| unsafe { sys::neug_graph_nodes(self.raw, out, error) })?;
        Ok(Nodes {
            cursor: Some(cursor),
            #[cfg(neug_node_ranges)]
            next_id: 0,
            #[cfg(neug_node_ranges)]
            remaining: 0,
            graph: PhantomData,
        })
    }

    #[inline]
    fn row(
        &self,
        node: i64,
        direction: Direction,
    ) -> Result<(Option<Row<'_>>, sys::neug_edge_span)> {
        let direction = match direction {
            Direction::Outgoing => sys::NEUG_OUTGOING,
            Direction::Incoming => sys::NEUG_INCOMING,
        };
        let mut cursor = MaybeUninit::uninit();
        #[cfg(neug_fast_rows)]
        {
            let mut complete = 0;
            // SAFETY: on success C returns either a complete borrowed span
            // (including empty rows) or an initialized cursor, never both.
            let span = ffi::output(|out, error| unsafe {
                sys::neug_graph_open_row(
                    self.raw,
                    node,
                    direction as u8,
                    out,
                    cursor.as_mut_ptr(),
                    &mut complete,
                    error,
                )
            })?;
            if complete != 0 {
                return Ok((None, span));
            }
        }
        #[cfg(not(neug_fast_rows))]
        // SAFETY: C initializes the opaque cursor and validates node membership.
        ffi::status(|error| unsafe {
            sys::neug_graph_edges(self.raw, node, direction as u8, cursor.as_mut_ptr(), error)
        })?;
        Ok((
            Some(Row {
                cursor,
                graph: PhantomData,
            }),
            Default::default(),
        ))
    }

    /// Read edges with their numeric weights. A NULL weight is an error.
    #[inline]
    pub fn try_edges(&self, node: i64, direction: Direction) -> Result<Edges<'_>> {
        #[cfg(not(neug_edge_spans))]
        let edges = Edges(self.row(node, direction)?.0);
        #[cfg(neug_edge_spans)]
        let (row, span) = self.row(node, direction)?;
        #[cfg(neug_edge_spans)]
        let edges = Edges {
            row,
            span,
            index: 0,
            root: node,
            direction,
        };
        Ok(edges)
    }

    /// Read adjacent IDs directly from native CSR spans, including duplicates.
    /// On supporting SDKs, repeated reads reuse complete row descriptors in
    /// this callback. Both directions share an 8 MiB budget for the page
    /// table and descriptors. Cache misses still check native visibility.
    #[inline(always)]
    pub fn try_neighbors(&self, node: i64, direction: Direction) -> Result<Neighbors<'_>> {
        let open = || {
            let (row, span) = self.row(node, direction)?;
            Ok(Neighbors {
                row,
                span: span.neighbors,
            })
        };
        #[cfg(neug_fast_rows)]
        return self.rows.borrow_mut().get_or_open(node, direction, open);
        #[cfg(not(neug_fast_rows))]
        open()
    }
}

impl Iterator for Nodes<'_> {
    type Item = Result<i64>;

    #[cfg(neug_node_ranges)]
    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        if self.remaining == 0 {
            let cursor = self.cursor.as_mut()?;
            // SAFETY: the cursor borrows the live view. The range contains
            // only consecutive, visible IDs within one vertex label.
            let next = ffi::status(|error| unsafe {
                sys::neug_graph_nodes_next_range(
                    cursor,
                    &mut self.next_id,
                    &mut self.remaining,
                    error,
                )
            });
            if next.is_err() || self.remaining == 0 {
                self.cursor = None;
                self.remaining = 0;
                return next.err().map(Err);
            }
        }
        let id = self.next_id;
        self.next_id = id.wrapping_add(1);
        self.remaining -= 1;
        Some(Ok(id))
    }

    #[cfg(not(neug_node_ranges))]
    fn next(&mut self) -> Option<Self::Item> {
        let cursor = self.cursor.as_mut()?;
        let mut present = 0;
        // SAFETY: cursor borrows the live view and is advanced exclusively.
        let result = ffi::output(|out, error| unsafe {
            sys::neug_graph_nodes_next(cursor, out, &mut present, error)
        });
        if present == 0 || result.is_err() {
            self.cursor = None;
        }
        result.map(|id| (present != 0).then_some(id)).transpose()
    }
}

#[cfg(not(neug_edge_spans))]
impl Iterator for Edges<'_> {
    type Item = Result<GraphEdge>;

    fn next(&mut self) -> Option<Self::Item> {
        let row = self.0.as_mut()?;
        let mut present = 0;
        // SAFETY: only C accesses the opaque cursor initialized by graph_edges.
        let result = ffi::output(|out, error| unsafe {
            sys::neug_graph_edges_next(row.cursor.as_mut_ptr(), out, &mut present, error)
        });
        if present == 0 || result.is_err() {
            self.0 = None;
        }
        result
            .map(|edge| {
                (present != 0).then_some(GraphEdge {
                    source: edge.source,
                    target: edge.target,
                    relationship_type: edge.relationship_type,
                    weight: edge.weight,
                })
            })
            .transpose()
    }
}

#[cfg(neug_edge_spans)]
impl Iterator for Edges<'_> {
    type Item = Result<GraphEdge>;

    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        if self.index == self.span.neighbors.count {
            let row = self.row.as_mut()?;
            // SAFETY: the cursor and span are borrowed from the same live view.
            let next = ffi::status(|error| unsafe {
                sys::neug_graph_edges_next_span(row.cursor.as_mut_ptr(), &mut self.span, error)
            });
            if next.is_err() || self.span.neighbors.count == 0 {
                self.index = self.span.neighbors.count;
                self.row = None;
                return next.err().map(Err);
            }
            self.index = 0;
        }
        let span = &self.span;
        let offset = self.index * span.neighbors.stride;
        // SAFETY: C guarantees a readable u32 and, for a non-null weights
        // pointer, exactly the tagged native value at each visible stride.
        // Do not form references to the underlying row or its padding.
        let (neighbor, weight) = unsafe {
            let local = span
                .neighbors
                .data
                .add(offset)
                .cast::<u32>()
                .read_unaligned();
            let weight = if span.weights.is_null() {
                span.constant_weight
            } else {
                let ptr = span.weights.add(offset);
                match span.weight_type as u32 {
                    sys::NEUG_TYPE_INT32 => ptr.cast::<i32>().read_unaligned() as f64,
                    sys::NEUG_TYPE_UINT32 => ptr.cast::<u32>().read_unaligned() as f64,
                    sys::NEUG_TYPE_INT64 => ptr.cast::<i64>().read_unaligned() as f64,
                    sys::NEUG_TYPE_UINT64 => ptr.cast::<u64>().read_unaligned() as f64,
                    sys::NEUG_TYPE_FLOAT => ptr.cast::<f32>().read_unaligned() as f64,
                    sys::NEUG_TYPE_DOUBLE => ptr.cast::<f64>().read_unaligned(),
                    _ => {
                        self.index = span.neighbors.count;
                        self.row = None;
                        return Some(Err(Error::InvalidResult("unexpected edge weight type")));
                    }
                }
            };
            ((span.neighbors.id_prefix | u64::from(local)) as i64, weight)
        };
        self.index += 1;
        let (source, target) = match self.direction {
            Direction::Outgoing => (self.root, neighbor),
            Direction::Incoming => (neighbor, self.root),
        };
        Some(Ok(GraphEdge {
            source,
            target,
            relationship_type: span.relationship_type,
            weight,
        }))
    }
}

impl Row<'_> {
    // Keep the current span local to the inlined loop. Only the native
    // cursor is needed to fetch another run.
    #[inline(never)]
    fn refill(&mut self) -> Option<Result<sys::neug_neighbor_span>> {
        // SAFETY: this cursor is exclusively borrowed from the live graph.
        let next = ffi::output(|out, error| unsafe {
            sys::neug_graph_neighbors_next_span(self.cursor.as_mut_ptr(), out, error)
        });
        match next {
            Ok(span) if span.count != 0 => Some(Ok(span)),
            other => other.err().map(Err),
        }
    }
}

impl Iterator for Neighbors<'_> {
    type Item = Result<i64>;

    #[inline(always)]
    fn next(&mut self) -> Option<Self::Item> {
        if self.span.count == 0 {
            let mut row = self.row.take()?;
            self.span = match row.refill()? {
                Ok(span) => span,
                Err(error) => return Some(Err(error)),
            };
            self.row = Some(row);
        }
        // SAFETY: a nonempty span guarantees four readable bytes here. Only
        // advance the local descriptor, never read padding or the final pointer.
        let local = unsafe { self.span.data.cast::<u32>().read_unaligned() };
        self.span.data = self.span.data.wrapping_add(self.span.stride);
        self.span.count -= 1;
        Some(Ok((self.span.id_prefix | u64::from(local)) as i64))
    }
}
