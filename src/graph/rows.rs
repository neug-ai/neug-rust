// Copyright 2026 Alibaba Group Holding Limited.
// SPDX-License-Identifier: Apache-2.0

//! Lazy index of complete neighbor spans within a single read callback.
//! The payload stays in NeuG. Never retain a cursor or a partial run.

use super::{Direction, Neighbors, sys::neug_neighbor_span as Span};

// Index sparse IDs by high bits, allocating only touched descriptor pages.
// Include the page table in the 8 MiB per-read budget.
const SLOTS: usize = 1 << 7;
const PAGES: usize = 1 << 10;
type PageTable = [Option<Box<Page>>; PAGES];

#[derive(Clone, Copy)]
struct Slot {
    data: *const u8,
    count: usize,
}
struct Page {
    stride: usize,
    prefix: u64,
    slots: [Slot; SLOTS],
}
const VACANT: Slot = Slot {
    data: std::ptr::null(),
    count: usize::MAX,
};
const LIMIT: usize = 8 * 1024 * 1024;

struct Region {
    key: i64,
    pages: Box<PageTable>,
}

#[derive(Default)]
pub(super) struct Directory {
    regions: [Vec<Region>; 2],
    bytes: usize,
}

#[inline]
fn address(id: i64) -> (i64, usize, usize) {
    (
        id >> (SLOTS * PAGES).trailing_zeros(),
        id as usize / SLOTS % PAGES,
        id as usize % SLOTS,
    )
}

impl Directory {
    // Resolve a slot once. Only a successful complete row can allocate a
    // page, and a full directory can still fill slots in existing pages.
    #[inline]
    pub(super) fn get_or_open<'g>(
        &mut self,
        id: i64,
        direction: Direction,
        open: impl FnOnce() -> crate::Result<Neighbors<'g>>,
    ) -> crate::Result<Neighbors<'g>> {
        let (key, page, slot) = address(id);
        let regions = &mut self.regions[direction as usize];
        let region = regions.binary_search_by_key(&key, |r| r.key);
        let existing = region.ok().and_then(|i| regions[i].pages[page].as_ref());
        if let Some(page) = existing {
            let slot = page.slots[slot];
            if slot.count != usize::MAX {
                return Ok(Neighbors {
                    row: None,
                    span: Span {
                        data: slot.data,
                        count: slot.count,
                        stride: page.stride,
                        id_prefix: page.prefix,
                    },
                });
            }
        }

        let can_store = existing.is_some() || self.bytes + size_of::<Page>() <= LIMIT;
        let neighbors = open()?;
        if can_store && neighbors.row.is_none() {
            self.insert(direction, region, (key, page, slot), neighbors.span);
        }
        Ok(neighbors)
    }

    fn insert(
        &mut self,
        direction: Direction,
        region: Result<usize, usize>,
        (key, page, slot): (i64, usize, usize),
        span: Span,
    ) {
        let regions = &mut self.regions[direction as usize];
        let index = match region {
            Ok(i) => i,
            Err(i) => {
                let bytes = size_of::<PageTable>();
                if self.bytes + bytes + size_of::<Page>() > LIMIT {
                    return;
                }
                self.bytes += bytes;
                regions.insert(
                    i,
                    Region {
                        key,
                        pages: Box::new(std::array::from_fn(|_| None)),
                    },
                );
                i
            }
        };
        let page = &mut regions[index].pages[page];
        let page = page.get_or_insert_with(|| {
            self.bytes += size_of::<Page>();
            Box::new(Page {
                stride: 0,
                prefix: 0,
                slots: [VACANT; SLOTS],
            })
        });
        // Nonempty rows can share a layout. Never reinterpret a mismatched span.
        if span.count != 0 {
            if page.stride == 0 {
                page.stride = span.stride;
                page.prefix = span.id_prefix;
            }
            if (page.stride, page.prefix) != (span.stride, span.id_prefix) {
                return;
            }
        }
        page.slots[slot] = Slot {
            data: span.data,
            count: span.count,
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Direction::{Incoming, Outgoing};

    #[test]
    fn only_complete_rows_consume_cache_space() {
        let mut rows = Directory::default();
        let failed = rows.get_or_open(1, Outgoing, || Err(crate::Error::InvalidState("failed")));
        assert!(failed.is_err());
        assert_eq!(rows.bytes, 0);
        // Simulate a cursor miss without advancing an opaque native cursor.
        let partial = rows
            .get_or_open(1, Outgoing, || {
                Ok(Neighbors {
                    row: Some(super::super::Row {
                        cursor: std::mem::MaybeUninit::uninit(),
                        graph: std::marker::PhantomData,
                    }),
                    span: Span::default(),
                })
            })
            .unwrap();
        assert!(partial.row.is_some());
        assert_eq!(rows.bytes, 0);
        let empty = rows
            .get_or_open(1, Outgoing, || {
                Ok(Neighbors {
                    row: None,
                    span: Span::default(),
                })
            })
            .unwrap();
        assert!(empty.row.is_none());
        assert!(rows.bytes > 0);
    }

    #[test]
    fn sparse_keys_and_full_budget_do_not_alias_rows() {
        let mut rows = Directory::default();
        let data = [7u32, 8];
        let span = Span {
            data: data.as_ptr().cast(),
            count: data.len(),
            stride: size_of::<u32>(),
            id_prefix: 1 << 56,
        };
        let high = i64::MIN | 1;
        let open = |span| move || Ok(Neighbors { row: None, span });
        let hit = || panic!("cached row was reopened");
        rows.get_or_open(1, Outgoing, open(Span::default()))
            .unwrap();
        rows.get_or_open(high, Outgoing, open(span)).unwrap();
        rows.get_or_open(2, Outgoing, open(span)).unwrap();
        assert_eq!(rows.get_or_open(1, Outgoing, hit).unwrap().span.count, 0);
        assert_eq!(
            rows.get_or_open(high, Outgoing, hit).unwrap().span.data,
            span.data
        );
        assert_eq!(
            rows.get_or_open(2, Outgoing, hit).unwrap().span.id_prefix,
            span.id_prefix
        );
        rows.bytes = LIMIT;
        rows.get_or_open(3, Outgoing, open(span)).unwrap();
        rows.get_or_open(3, Outgoing, hit).unwrap();
        for (id, dir) in [(SLOTS as i64, Outgoing), (2, Incoming)] {
            rows.get_or_open(id, dir, open(span)).unwrap();
            let row = rows.get_or_open(id, dir, open(Span::default())).unwrap();
            assert_eq!(row.span.count, 0);
        }
        assert_eq!(rows.bytes, LIMIT);
    }
}
