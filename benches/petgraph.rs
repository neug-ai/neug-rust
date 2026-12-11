// Copyright 2026 Alibaba Group Holding Limited.
// SPDX-License-Identifier: Apache-2.0

use std::hint::black_box;

use criterion::{Criterion, criterion_group, criterion_main};
use petgraph::{
    algo::{dijkstra, kosaraju_scc},
    graph::{DiGraph, NodeIndex},
    visit::Bfs,
};

const EDGES_PER_NODE: usize = 10;

fn mix(mut x: u64) -> u64 {
    x = (x ^ (x >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94d049bb133111eb);
    x ^ (x >> 31)
}

fn fixture(nodes: usize, filtered: bool) -> DiGraph<(), f64> {
    // Use the same deterministic graph and filter as the NeuG CSR comparison.
    let step = if filtered { 10 } else { 1 };
    let mut graph = DiGraph::with_capacity(nodes / step, nodes * EDGES_PER_NODE / step);
    for _ in 0..nodes / step {
        graph.add_node(());
    }
    for source in (0..nodes).step_by(step) {
        for slot in 0..EDGES_PER_NODE {
            let random = mix((source * EDGES_PER_NODE + slot) as u64);
            let target = match slot {
                0 => (source + 1) % nodes,
                1 => (source + 10) % nodes,
                2..=5 => (random % (nodes / 10) as u64) as usize * 10 + source % 10,
                _ => (random % nodes as u64) as usize,
            };
            let cost = if slot <= 1 { 1 } else { (random >> 32) % 8 + 1 };
            if target % step == 0 && (!filtered || cost <= 4) {
                graph.add_edge(
                    NodeIndex::new(source / step),
                    NodeIndex::new(target / step),
                    cost as f64,
                );
            }
        }
    }
    graph
}

fn algorithms(criterion: &mut Criterion) {
    for (name, nodes, filtered, expected_edges) in [
        ("30000-full", 30_000, false, 300_000),
        ("120000-full", 120_000, false, 1_200_000),
        ("120000-filtered", 120_000, true, 38_558),
    ] {
        let graph = fixture(nodes, filtered);
        assert_eq!(graph.edge_count(), expected_edges);
        let start = NodeIndex::new(0);
        let mut group = criterion.benchmark_group(format!("petgraph/{name}"));
        group.bench_function("bfs", |b| {
            b.iter(|| {
                let mut bfs = Bfs::new(&graph, start);
                while let Some(node) = bfs.next(&graph) {
                    black_box(node);
                }
            });
        });
        group.bench_function("dijkstra", |b| {
            b.iter(|| dijkstra(&graph, start, None, |edge| *edge.weight()));
        });
        group.bench_function("kosaraju_scc", |b| b.iter(|| kosaraju_scc(&graph)));
        group.finish();
    }
}

criterion_group!(benches, algorithms);
criterion_main!(benches);
