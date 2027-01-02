// Copyright 2026 Alibaba Group Holding Limited.
// SPDX-License-Identifier: Apache-2.0

//! Cache complete neighbor spans within one read callback. The native
//! reader checks visibility on every miss. A cached pointer borrows the
//! same snapshot as the view, and a partial row always keeps its cursor.

use super::{Direction, Neighbors, sys::neug_neighbor_span as Span};

const ROW_BUDGET: usize = 8 * 1024 * 1024;

#[derive(Clone, Copy)]
struct Slot {
    data: *const u8,
    count: u32,
    tag: u32,
}

const VACANT: Slot = Slot {
    data: std::ptr::null(),
    count: 0,
    tag: 0,
};

#[derive(Clone, Copy, Default)]
struct Layout {
    prefix: u64,
    stride: u32,
    group: u32,
}

// Include both layouts inside the page, so a header does not push the
// allocation past a power-of-two size class. Either direction may own
// every slot. The headers do not reserve any slots for a direction.
const PAGE_BYTES: usize = 4096;
const ROWS: usize = (PAGE_BYTES - size_of::<[Layout; 2]>()) / size_of::<Slot>();
struct Page {
    layouts: [Layout; 2],
    slots: [Slot; ROWS],
}

// Account for the page table even when all pages are populated.
type Bucket = Option<Box<Page>>;
const PAGES: usize = ROW_BUDGET / (size_of::<Page>() + size_of::<Bucket>());
const SLOTS: usize = PAGES * ROWS;
const _: () = assert!(size_of::<Slot>() == 16 && size_of::<Page>() == PAGE_BYTES);

#[derive(Default)]
pub(super) struct Directory {
    pages: Box<[Bucket]>,
}

#[derive(Clone, Copy)]
struct Address {
    page: usize,
    slot: usize,
    direction: usize,
    group: u32,
    tag: u32,
}

// A slot's position and direction recover id % SLOTS. Split id / SLOTS
// between a per-direction page group and the slot tag. Bias both parts
// by one so zero marks an unused group or tag. The low tag bit encodes
// direction. This works for the full ID, including sparse label bits.
const LOW_BITS: u32 = u32::BITS - 2;
const _: () = assert!((u64::MAX / SLOTS as u64) >> LOW_BITS < u32::MAX as u64);

#[inline]
fn address(id: i64, direction: Direction) -> Address {
    let id = id as u64;
    let q = id / SLOTS as u64;
    // SLOTS = PAGES * ROWS. Compute the slot independently of q, so
    // locating the page need not wait for (id % SLOTS) / ROWS.
    // q * PAGES <= id / ROWS, even for the largest unsigned ID.
    let block = id / ROWS as u64;
    let slot = (id % ROWS as u64) as usize;
    let page = (block - q * PAGES as u64) as usize;
    // Grow the two directions from opposite ends of the same table.
    let (page, slot) = match direction {
        Direction::Outgoing => (page, slot),
        Direction::Incoming => (PAGES - 1 - page, ROWS - 1 - slot),
    };
    let low = (q as u32) & ((1 << LOW_BITS) - 1);
    Address {
        page,
        slot,
        direction: direction as usize,
        group: (q >> LOW_BITS) as u32 + 1,
        tag: ((low + 1) << 1) | direction as u32,
    }
}

impl Page {
    #[inline]
    fn insert(&mut self, key: Address, span: Span, count: u32, stride: u32) {
        let entry = &mut self.slots[key.slot];
        // On collision prefer the row with more edges to revalidate.
        if entry.tag != 0 && count <= entry.count {
            return;
        }
        let layout = &mut self.layouts[key.direction];
        if layout.group != 0 && layout.group != key.group {
            return;
        }
        // A different layout must never change how existing slots decode.
        // Empty rows need no neighbor layout and may precede the first edge.
        if count != 0 {
            if layout.stride == 0 {
                layout.prefix = span.id_prefix;
                layout.stride = stride;
            } else if layout.stride != stride || layout.prefix != span.id_prefix {
                return;
            }
        }
        layout.group = key.group;
        *entry = Slot {
            data: span.data,
            count,
            tag: key.tag,
        };
    }
}

impl Directory {
    #[inline(always)]
    pub(super) fn get_or_open<'g>(
        &mut self,
        id: i64,
        direction: Direction,
        open: impl FnOnce() -> crate::Result<Neighbors<'g>>,
    ) -> crate::Result<Neighbors<'g>> {
        let key = address(id, direction);
        if let Some(page) = self.pages.get(key.page).and_then(Option::as_deref) {
            let entry = &page.slots[key.slot];
            let layout = &page.layouts[key.direction];
            if entry.tag == key.tag && layout.group == key.group {
                return Ok(Neighbors {
                    row: None,
                    span: Span {
                        data: entry.data,
                        count: entry.count as usize,
                        stride: layout.stride as usize,
                        id_prefix: layout.prefix,
                    },
                });
            }
        }
        self.open_miss(key, open)
    }

    // Keep the cursor, the selection mask and cache population off the
    // complete-row hit path. A miss is common for filtered projections.
    #[inline(never)]
    fn open_miss<'g>(
        &mut self,
        key: Address,
        open: impl FnOnce() -> crate::Result<Neighbors<'g>>,
    ) -> crate::Result<Neighbors<'g>> {
        let result = open()?;
        let span = result.span;
        if result.row.is_some() {
            return Ok(result);
        }
        let (Ok(count), Ok(stride)) = (u32::try_from(span.count), u32::try_from(span.stride))
        else {
            return Ok(result);
        };
        if count != 0 && stride == 0 {
            return Ok(result);
        }
        let page = match self.pages.get_mut(key.page).and_then(Option::as_deref_mut) {
            Some(page) => page,
            None => self.allocate(key.page),
        };
        page.insert(key, span, count, stride);
        Ok(result)
    }

    #[cold]
    fn allocate(&mut self, index: usize) -> &mut Page {
        if self.pages.is_empty() {
            self.pages = std::iter::repeat_with(|| None).take(PAGES).collect();
        }
        self.pages[index].insert(Box::new(Page {
            layouts: [Layout::default(); 2],
            slots: [VACANT; ROWS],
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Direction::{Incoming, Outgoing};

    fn complete<'g>(span: Span) -> impl FnOnce() -> crate::Result<Neighbors<'g>> {
        move || Ok(Neighbors { row: None, span })
    }

    fn miss<'g>() -> crate::Result<Neighbors<'g>> {
        Err(crate::Error::InvalidState("miss"))
    }

    #[test]
    fn empty_rows_are_scoped_to_the_view_and_direction() {
        let mut rows = Directory::default();
        let id = i64::MIN + 3;
        rows.get_or_open(id, Outgoing, complete(Span::default()))
            .unwrap();
        assert_eq!(rows.get_or_open(id, Outgoing, miss).unwrap().span.count, 0);
        assert!(rows.get_or_open(id, Incoming, miss).is_err());
        assert!(
            Directory::default()
                .get_or_open(id, Outgoing, miss)
                .is_err()
        );
    }

    #[test]
    fn layouts_and_keys_round_trip() {
        assert_eq!(size_of::<Slot>(), 16);
        assert_eq!(size_of::<Layout>(), 16);
        assert_eq!(size_of::<Page>(), PAGE_BYTES);
        let slots = SLOTS as u64;
        for id in [
            0,
            1,
            slots - 1,
            slots,
            (slots << LOW_BITS) - 1,
            slots << LOW_BITS,
            1 << 56,
            1 << 63,
            u64::MAX,
        ] {
            for dir in [Outgoing, Incoming] {
                let k = address(id as i64, dir);
                let i = (k.page * ROWS + k.slot) as u64;
                let rem = if k.tag & 1 == 0 { i } else { slots - 1 - i };
                let q = (u64::from(k.group - 1) << LOW_BITS) | u64::from((k.tag >> 1) - 1);
                assert_eq!(k.tag & 1, dir as u32);
                assert_eq!(q * slots + rem, id);
            }
        }
    }

    #[test]
    fn page_address_matches_flat_index_in_both_directions() {
        let slots = SLOTS as u64;
        let last = u64::MAX / slots;
        for q in [0, 1, (1 << LOW_BITS) - 1, 1 << LOW_BITS, last] {
            for page in 0..PAGES {
                for offset in [0, ROWS - 1] {
                    let flat = page * ROWS + offset;
                    let Some(id) = (q * slots).checked_add(flat as u64) else {
                        continue;
                    };
                    let out = address(id as i64, Outgoing);
                    let inc = address(id as i64, Incoming);
                    assert_eq!(out.page * ROWS + out.slot, flat);
                    assert_eq!(inc.page * ROWS + inc.slot, SLOTS - 1 - flat);
                }
            }
        }
    }

    #[test]
    fn conflicts_preserve_the_more_expensive_compatible_row() {
        let mut rows = Directory::default();
        let data = [3u32, 7, 9];
        let span = Span {
            data: data.as_ptr().cast(),
            count: 3,
            stride: 4,
            id_prefix: 1 << 56,
        };
        let short = Span { count: 1, ..span };
        let a = 1;
        let b = a + SLOTS as i64;
        rows.get_or_open(a, Outgoing, complete(short)).unwrap();
        rows.get_or_open(b, Outgoing, complete(span)).unwrap();
        assert!(rows.get_or_open(a, Outgoing, miss).is_err());
        rows.get_or_open(a, Outgoing, complete(short)).unwrap();
        // Same slot and tag as b, different shared high bits.
        let high = b + ((SLOTS as i64) << LOW_BITS);
        assert!(rows.get_or_open(high, Outgoing, miss).is_err());
        // A longer row still cannot change the shared group.
        let long_data = [1u32, 2, 3, 4];
        let long = Span {
            data: long_data.as_ptr().cast(),
            count: long_data.len(),
            ..span
        };
        rows.get_or_open(high, Outgoing, complete(long)).unwrap();
        assert!(rows.get_or_open(high, Outgoing, miss).is_err());
        // Opposite direction, same physical slot and length. Ties keep b.
        let opposite = SLOTS as i64 - 1 - a;
        rows.get_or_open(opposite, Incoming, complete(span))
            .unwrap();
        assert!(rows.get_or_open(opposite, Incoming, miss).is_err());
        let hit = rows.get_or_open(b, Outgoing, miss).unwrap();
        assert_eq!(
            hit.collect::<crate::Result<Vec<_>>>().unwrap(),
            data.map(|v| (1i64 << 56) | i64::from(v))
        );
    }

    #[test]
    fn layout_mismatch_bypasses_without_poisoning_other_entries() {
        let data = [4u32, 9];
        let span = Span {
            data: data.as_ptr().cast(),
            count: 1,
            stride: 4,
            id_prefix: 0,
        };
        let mut rows = Directory::default();
        rows.get_or_open(0, Outgoing, complete(Span::default()))
            .unwrap();
        rows.get_or_open(1, Outgoing, complete(span)).unwrap();
        for other in [
            Span { stride: 8, ..span },
            Span {
                id_prefix: 1 << 56,
                ..span
            },
        ] {
            let r = rows.get_or_open(2, Outgoing, complete(other)).unwrap();
            assert_eq!(
                (r.span.stride, r.span.id_prefix),
                (other.stride, other.id_prefix)
            );
            assert!(rows.get_or_open(2, Outgoing, miss).is_err());
        }
        let incoming = SLOTS as i64 - 3;
        rows.get_or_open(
            incoming,
            Incoming,
            complete(Span {
                id_prefix: 1 << 56,
                ..span
            }),
        )
        .unwrap();
        assert_eq!(
            rows.get_or_open(incoming, Incoming, miss)
                .unwrap()
                .span
                .id_prefix,
            1 << 56
        );
        assert_eq!(
            rows.get_or_open(1, Outgoing, miss).unwrap().span.id_prefix,
            0
        );
        assert_eq!(rows.get_or_open(0, Outgoing, miss).unwrap().span.count, 0);
    }

    #[test]
    fn unrepresentable_or_partial_spans_never_allocate() {
        let mut rows = Directory::default();
        let partial = || {
            Ok(Neighbors {
                row: Some(
                    crate::graph::Row {
                        cursor: std::mem::MaybeUninit::uninit(),
                        graph: std::marker::PhantomData,
                    }
                    .into(),
                ),
                span: Span::default(),
            })
        };
        assert!(
            rows.get_or_open(1, Outgoing, partial)
                .unwrap()
                .row
                .is_some()
        );
        let over = u32::MAX as usize + 1;
        for span in [
            Span {
                count: 1,
                stride: 0,
                ..Span::default()
            },
            Span {
                count: over,
                stride: 4,
                ..Span::default()
            },
            Span {
                count: 1,
                stride: over,
                ..Span::default()
            },
        ] {
            let row = rows.get_or_open(1, Outgoing, complete(span)).unwrap();
            assert_eq!((row.span.count, row.span.stride), (span.count, span.stride));
        }
        assert!(rows.get_or_open(1, Outgoing, miss).is_err());
        assert!(rows.pages.is_empty());
    }

    #[test]
    fn either_direction_can_fill_the_table_on_demand() {
        let data = [7u32];
        let span = Span {
            data: data.as_ptr().cast(),
            count: 1,
            stride: 4,
            id_prefix: 0,
        };
        for dir in [Outgoing, Incoming] {
            let mut rows = Directory::default();
            rows.get_or_open(0, dir, complete(span)).unwrap();
            assert_eq!(rows.pages.iter().flatten().count(), 1);
            for id in 1..SLOTS as i64 {
                rows.get_or_open(id, dir, complete(span)).unwrap();
            }
            for id in 0..SLOTS as i64 {
                rows.get_or_open(id, dir, miss).unwrap();
            }
            assert_eq!(rows.pages.iter().flatten().count(), PAGES);
            assert!(size_of_val(rows.pages.as_ref()) + PAGES * size_of::<Page>() <= ROW_BUDGET);
        }
    }
}
