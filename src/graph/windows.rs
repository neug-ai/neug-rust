// Copyright 2026 Alibaba Group Holding Limited.
// SPDX-License-Identifier: Apache-2.0

use super::{Direction, GraphView, MaybeUninit, Neighbors, PhantomData, Result, Row, ffi, sys};
use std::{ffi::CStr, sync::OnceLock};

// Matches neug_neighbor_window in the public C header.
#[repr(C)]
#[derive(Default)]
struct Window {
    first: sys::neug_neighbor_span,
    tail_mask: u64,
    state: u8,
}

const MORE: u8 = 0;
const COMPLETE_ROW: u8 = 2;

type Open = unsafe extern "C" fn(
    *const sys::neug_graph_view,
    i64,
    u8,
    *mut Window,
    *mut sys::neug_edge_cursor,
    *mut *mut sys::neug_error,
) -> sys::neug_status;
type Next = unsafe extern "C" fn(
    *mut sys::neug_edge_cursor,
    *mut Window,
    *mut *mut sys::neug_error,
) -> sys::neug_status;

struct Api {
    open: Open,
    next: Next,
}

// Resolve both optional functions once. Even a binary built with a recent
// header can run with a span-only SDK of the same ABI. Never pass a view
// from the linked library to a second copy loaded by another component.
fn api() -> Option<&'static Api> {
    static API: OnceLock<Option<Api>> = OnceLock::new();
    API.get_or_init(|| {
        let open = symbol(c"neug_graph_open_neighbor_window")?;
        let next = symbol(c"neug_graph_neighbors_next_window")?;
        // SAFETY: these C ABI 1 exports have the signatures above and live
        // in the same directly linked module as the required span function.
        Some(unsafe {
            Api {
                open: std::mem::transmute::<*const (), Open>(open),
                next: std::mem::transmute::<*const (), Next>(next),
            }
        })
    })
    .as_ref()
}

#[cfg(unix)]
fn symbol(name: &CStr) -> Option<*const ()> {
    // SAFETY: the name is NUL terminated. dladdr initializes Dl_info on
    // success. A local or ambiguous symbol can safely use the span fallback.
    unsafe {
        let p = libc::dlsym(libc::RTLD_DEFAULT, name.as_ptr());
        let mut linked = MaybeUninit::uninit();
        let mut candidate = MaybeUninit::uninit();
        let anchor = sys::neug_graph_neighbors_next_span as *const ();
        if p.is_null()
            || libc::dladdr(anchor.cast(), linked.as_mut_ptr()) == 0
            || libc::dladdr(p, candidate.as_mut_ptr()) == 0
            || linked.assume_init().dli_fbase != candidate.assume_init().dli_fbase
        {
            return None;
        }
        Some(p.cast())
    }
}

#[cfg(windows)]
fn symbol(name: &CStr) -> Option<*const ()> {
    use windows_sys::Win32::System::LibraryLoader::{
        GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
        GetModuleHandleExW, GetProcAddress,
    };
    let mut module = std::ptr::null_mut();
    let flags =
        GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT;
    let anchor = sys::neug_graph_neighbors_next_span as *const ();
    // SAFETY: FROM_ADDRESS takes an address in the linked DLL. Borrow its
    // handle without changing the reference count or loading another DLL.
    unsafe {
        if GetModuleHandleExW(flags, anchor.cast(), &mut module) == 0 {
            return None;
        }
        GetProcAddress(module, name.as_ptr().cast()).map(|f| f as *const ())
    }
}

// The first run consumes at least one slot of each nonempty window.
// The remaining mask has at most 63 bits. Keep both in one word.
const FINISHED: u64 = 1 << 63;

impl Window {
    fn pending(&self) -> u64 {
        debug_assert_eq!(self.tail_mask & FINISHED, 0);
        self.tail_mask | if self.state != MORE { FINISHED } else { 0 }
    }
}

pub(super) struct NeighborRow<'g> {
    inner: Row<'g>,
    tail: u64,
}

impl<'g> From<Row<'g>> for NeighborRow<'g> {
    fn from(inner: Row<'g>) -> Self {
        Self { inner, tail: 0 }
    }
}

#[inline]
pub(super) fn open(graph: &GraphView, node: i64, direction: Direction) -> Result<Neighbors<'_>> {
    let Some(api) = api() else {
        let (row, span) = graph.row(node, direction)?;
        return Ok(Neighbors {
            row: row.map(Into::into),
            span: span.neighbors,
        });
    };
    let direction = match direction {
        Direction::Outgoing => sys::NEUG_OUTGOING,
        Direction::Incoming => sys::NEUG_INCOMING,
    };
    let mut cursor = MaybeUninit::uninit();
    // SAFETY: only MORE permits reading the initialized cursor.
    // Only COMPLETE_ROW may enter the existing complete-row directory.
    let first = ffi::output(|out, error| unsafe {
        (api.open)(
            graph.raw,
            node,
            direction as u8,
            out,
            cursor.as_mut_ptr(),
            error,
        )
    })?;
    let row = (first.state != COMPLETE_ROW).then_some(NeighborRow {
        inner: Row {
            cursor,
            graph: PhantomData,
        },
        tail: first.pending(),
    });
    Ok(Neighbors {
        row,
        span: first.first,
    })
}

impl NeighborRow<'_> {
    #[inline(always)]
    pub(super) fn next_span(
        &mut self,
        mut span: sys::neug_neighbor_span,
    ) -> Option<Result<sys::neug_neighbor_span>> {
        let mask = self.tail & !FINISHED;
        if mask == 0 {
            return self.refill();
        }
        // The old span points one stride past its last record. Jump over
        // rejected records without creating a slice that includes them.
        let gap = mask.trailing_zeros();
        let bits = mask >> gap;
        let run = bits.trailing_ones();
        span.data = span.data.wrapping_add(gap as usize * span.stride);
        span.count = run as usize;
        self.tail = (self.tail & FINISHED) | (bits >> run);
        Some(Ok(span))
    }

    #[inline(never)]
    fn refill(&mut self) -> Option<Result<sys::neug_neighbor_span>> {
        if self.tail & FINISHED != 0 {
            return None;
        }
        let Some(api) = api() else {
            // SAFETY: api() is process-stable. The span fallback opened this
            // cursor in graph.row and the callback is still active.
            let next = ffi::output(|out, error| unsafe {
                sys::neug_graph_neighbors_next_span(self.inner.cursor.as_mut_ptr(), out, error)
            });
            return match next {
                Ok(span) if span.count != 0 => Some(Ok(span)),
                other => other.err().map(Err),
            };
        };
        // SAFETY: only an unfinished window has a live native cursor.
        let next = ffi::output(|out, error| unsafe {
            (api.next)(self.inner.cursor.as_mut_ptr(), out, error)
        });
        match next {
            Ok(b) if b.first.count != 0 => {
                self.tail = b.pending();
                Some(Ok(b.first))
            }
            other => other.err().map(Err),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn window_layout_and_sdk_capability() {
        assert_eq!(std::mem::size_of::<Window>(), 48);
        assert_eq!(std::mem::offset_of!(Window, tail_mask), 32);
        assert_eq!(std::mem::offset_of!(Window, state), 40);
        // CI runs these tests against both generations of the pinned SDK.
        if let Ok(expected) = std::env::var("NEUG_TEST_NEIGHBOR_WINDOWS") {
            assert_eq!(api().is_some(), expected.parse::<bool>().unwrap());
        }
    }

    #[test]
    fn final_window_keeps_the_last_slot_and_never_refills() {
        let ids = [42u32; 64];
        let mut span = sys::neug_neighbor_span {
            data: ids.as_ptr().cast(),
            count: 1,
            stride: 4,
            id_prefix: 0,
        };
        let last = Window {
            first: span,
            tail_mask: (1 << 62) | 0b110,
            state: 1,
        };
        let mut row = NeighborRow {
            inner: Row {
                cursor: MaybeUninit::uninit(),
                graph: PhantomData,
            },
            tail: last.pending(),
        };
        for (offset, count) in [(2, 2), (63, 1)] {
            span.data = span.data.wrapping_add(span.count * span.stride);
            span.count = 0;
            span = row.next_span(span).unwrap().unwrap();
            assert_eq!(span.data, ids[offset..].as_ptr().cast());
            assert_eq!(span.count, count);
        }
        assert!(row.next_span(span).is_none());
    }
}
