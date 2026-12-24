// Copyright 2026 Alibaba Group Holding Limited.
// SPDX-License-Identifier: Apache-2.0

//! Lazy index of complete neighbor spans within a single read callback.
//! The payload stays in NeuG. Never retain a cursor or a partial run.

use super::{Direction, sys::neug_neighbor_span as Span};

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
    #[inline]
    pub(super) fn get(&self, id: i64, direction: Direction) -> Option<Span> {
        let (key, page, slot) = address(id);
        let regions = &self.regions[direction as usize];
        let index = regions.binary_search_by_key(&key, |r| r.key).ok()?;
        let page = regions[index].pages[page].as_ref()?;
        let slot = page.slots[slot];
        (slot.count != usize::MAX).then_some(Span {
            data: slot.data,
            count: slot.count,
            stride: page.stride,
            id_prefix: page.prefix,
        })
    }

    pub(super) fn insert(&mut self, id: i64, direction: Direction, span: Span) {
        let (key, page, slot) = address(id);
        let regions = &mut self.regions[direction as usize];
        let index = match regions.binary_search_by_key(&key, |r| r.key) {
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
        if page.is_none() && self.bytes + size_of::<Page>() > LIMIT {
            return;
        }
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
        rows.insert(1, Outgoing, Span::default());
        rows.insert(high, Outgoing, span);
        rows.insert(2, Outgoing, span);
        assert_eq!(rows.get(1, Outgoing).unwrap().count, 0);
        assert_eq!(rows.get(high, Outgoing).unwrap().data, span.data);
        assert_eq!(rows.get(2, Outgoing).unwrap().id_prefix, span.id_prefix);
        assert!(rows.get(2, Incoming).is_none());
        assert!(rows.get(3, Outgoing).is_none());
        rows.bytes = LIMIT;
        rows.insert(3, Outgoing, span);
        rows.insert(SLOTS as i64, Outgoing, span);
        rows.insert(2, Incoming, span);
        assert!(rows.get(3, Outgoing).is_some());
        assert!(rows.get(SLOTS as i64, Outgoing).is_none());
        assert!(rows.get(2, Incoming).is_none());
        assert_eq!(rows.bytes, LIMIT);
    }
}
