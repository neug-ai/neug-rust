// Copyright 2026 Alibaba Group Holding Limited.
// SPDX-License-Identifier: Apache-2.0

//! Run the same algorithms on two native petgraph layouts and a borrowed NeuG view.
#[path = "petgraph/fixture.rs"]
mod fixture;
#[path = "petgraph/kernels.rs"]
mod kernels;

use fixture::Fixture;
use kernels::*;
use neug::{
    Database,
    graph::{Direction, GraphView},
};
use petgraph::{
    algo::{dijkstra, dominators::simple_fast, kosaraju_scc},
    csr::Csr,
    graph::{DiGraph, NodeIndex},
    visit::EdgeRef,
};
use serde_json::json;
use std::{env, hint::black_box, time::Instant};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
type Native = Csr<(), f64>;
type Edge = (u32, u32, f64);

struct Bench {
    rounds: usize,
    json: bool,
}

fn timed<T>(f: &impl Fn() -> T, samples: &mut Vec<f64>) -> T {
    let start = Instant::now();
    let result = black_box(f());
    samples.push(start.elapsed().as_secs_f64() * 1000.0);
    result
}

fn median(mut samples: Vec<f64>) -> f64 {
    samples.sort_unstable_by(f64::total_cmp);
    let mid = samples.len() / 2;
    (samples[mid] + samples[(samples.len() - 1) / 2]) / 2.0
}

impl Bench {
    fn compare<A, B, C>(
        &self,
        name: &str,
        csr: impl Fn() -> A,
        graph: impl Fn() -> B,
        view: impl Fn() -> C,
        check: impl Fn(A, B, C),
    ) {
        check(csr(), graph(), view());
        let (mut x, mut y, mut z) = (Vec::new(), Vec::new(), Vec::new());
        // Balance each backend's position over six rounds. Compare and drop
        // the three results only after the last timer has stopped.
        let mut a = || timed(&csr, &mut x);
        let mut b = || timed(&graph, &mut y);
        let mut c = || timed(&view, &mut z);
        for i in 0..self.rounds {
            let (left, middle, right);
            match i % 6 {
                0 => (left, middle, right) = (a(), b(), c()),
                1 => (middle, right, left) = (b(), c(), a()),
                2 => (right, left, middle) = (c(), a(), b()),
                3 => (right, middle, left) = (c(), b(), a()),
                4 => (middle, left, right) = (b(), a(), c()),
                _ => (left, right, middle) = (a(), c(), b()),
            }
            check(left, middle, right);
        }
        if self.json {
            println!(
                "{}",
                json!({"kernel":name,"csr_ms":x,"digraph_ms":y,"view_ms":z})
            );
        } else {
            let (a, b, c) = (median(x), median(y), median(z));
            println!(
                "| {name} | {a:.3} | {b:.3} | {c:.3} | {:.2}x | {:.2}x |",
                c / a,
                c / b
            );
        }
    }

    fn run(&self, name: &str, fixture: Fixture, projection: &str) -> Result<()> {
        let dir = tempfile::tempdir()?;
        fixture.import(dir.path())?;
        let db = Database::open_read_only(dir.path().join("db"))?;
        let mut conn = db.connect()?;
        // Build both native graphs directly from the deterministic input.
        // The fixture has one label and local IDs equal to CSV row numbers.
        let step = if matches!(projection, "subset" | "vertices") {
            10
        } else {
            1
        };
        let filter_cost = matches!(projection, "subset" | "links");
        let n = (fixture.nodes / step) as usize;
        let edges: Vec<_> = fixture
            .edges
            .into_iter()
            .filter(|&(u, v, w)| u % step == 0 && v % step == 0 && (!filter_cost || w <= 4.0))
            .map(|(u, v, w)| (u / step, v / step, w))
            .collect();
        let csr = build(&edges, n);
        let rev = {
            let mut transposed: Vec<_> = edges.iter().map(|&(u, v, w)| (v, u, w)).collect();
            transposed.sort_unstable_by_key(|e| (e.0, e.1));
            build(&transposed, n)
        };
        let mut graph = DiGraph::with_capacity(n, edges.len());
        for _ in 0..n {
            graph.add_node(());
        }
        // DiGraph prepends edges. Reverse insertion preserves CSR order.
        for &(u, v, w) in edges.iter().rev() {
            graph.add_edge(u.into(), v.into(), w);
        }
        drop(edges);
        let src = fixture.start / step;
        let m = csr.edge_count();
        if self.json {
            println!(
                "{}",
                json!({"case":name,"nodes":n,"edges":m,"source":src,"rounds":self.rounds})
            );
        } else {
            println!(
                "\n### {name} · {n} nodes · {m} edges · samples per backend = {} (median ms)\n",
                self.rounds
            );
            println!("| Algorithm | Csr | DiGraph | NeuG | NeuG / Csr | NeuG / DiGraph |");
            println!("| --- | ---: | ---: | ---: | ---: | ---: |");
        }
        // Check the projection without exporting its adjacency lists. Use a
        // separate read so verification cannot populate the timed read's masks.
        conn.graph(projection).weight("cost").read(|g| {
            let mut nodes = g.try_nodes()?;
            for u in 0..n as u32 {
                let id = i64::from(u * step);
                assert_eq!(nodes.next().transpose()?, Some(id));
                let mut row = g.try_edges(id, Direction::Outgoing)?;
                for e in csr.edges(u) {
                    let edge = row.next().transpose()?.expect("missing edge");
                    assert_eq!(
                        (edge.source, edge.target, edge.weight),
                        (id, i64::from(e.target() * step), *e.weight())
                    );
                }
                assert!(row.next().transpose()?.is_none());
            }
            assert!(nodes.next().transpose()?.is_none());
            Ok(())
        })?;
        conn.graph(projection).weight("cost").read(|g| {
            self.algorithms(&csr, &rev, &graph, g, src, step);
            Ok(())
        })?;
        if self.json {
            println!("{}", json!({"verified":name}));
        }
        Ok(())
    }

    fn algorithms(
        &self,
        csr: &Native,
        rev: &Native,
        graph: &DiGraph<(), f64>,
        g: &GraphView,
        src: u32,
        step: u32,
    ) {
        let n = csr.node_count();
        let id = |u: i64| u as usize / step as usize;
        let native = |u: u32| u as usize;
        let node = |u: u32| NodeIndex::new(u as usize);
        let target = |u: u32| i64::from(u * step);
        self.compare(
            "BFS",
            || bfs(csr, src),
            || bfs(graph, node(src)),
            || bfs(g, target(src)),
            check_equal,
        );
        self.compare(
            "DFS",
            || dfs(csr, src),
            || dfs(graph, node(src)),
            || dfs(g, target(src)),
            check_equal,
        );
        self.compare(
            "Dijkstra",
            || dijkstra(csr, src, None, |e| *e.weight()),
            || dijkstra(graph, node(src), None, |e| *e.weight()),
            || dijkstra(g, target(src), None, |e| *e.weight()),
            |a, b, c| {
                check_equal(a.len(), b.len(), c.len());
                for (u, cost) in a {
                    assert_eq!(cost, b[&node(u)]);
                    assert_eq!(cost, c[&target(u)]);
                }
            },
        );
        self.compare(
            "Kosaraju",
            || kosaraju_scc(&Both(csr, rev)),
            || kosaraju_scc(graph),
            || kosaraju_scc(g),
            |a, b, c| {
                let expected = components(a, native);
                assert!(expected == components(b, NodeIndex::index));
                assert!(expected == components(c, id));
            },
        );
        self.compare(
            "Dominators",
            || simple_fast(csr, src),
            || simple_fast(graph, node(src)),
            || simple_fast(g, target(src)),
            |a, b, c| {
                for u in 0..n as u32 {
                    let expected = a.immediate_dominator(u);
                    assert_eq!(expected.map(node), b.immediate_dominator(node(u)));
                    assert_eq!(expected.map(target), c.immediate_dominator(target(u)));
                }
            },
        );
        self.compare(
            "PageRank10",
            || rank(csr, n, native),
            || rank(graph, n, NodeIndex::index),
            || rank(g, n, id),
            |a, b, c| {
                assert!((a.iter().sum::<f64>() - 1.0).abs() < 1e-8);
                for other in [b, c] {
                    assert_eq!(a.len(), other.len());
                    assert!(a.iter().zip(other).all(|(u, v)| (u - v).abs() < 1e-12));
                }
            },
        );
        self.compare(
            "Neighbors",
            || scan(csr, native),
            || scan(graph, NodeIndex::index),
            || scan(g, id),
            check_equal,
        );
        self.compare(
            "Weighted",
            || weighted(csr, native),
            || weighted(graph, NodeIndex::index),
            || weighted(g, id),
            check_equal,
        );
    }
}

fn check_equal<T: PartialEq + std::fmt::Debug>(a: T, b: T, c: T) {
    assert_eq!(a, b);
    assert_eq!(a, c);
}

fn components<T>(sets: Vec<Vec<T>>, index: impl Fn(T) -> usize) -> Vec<Vec<usize>> {
    let mut result: Vec<_> = sets
        .into_iter()
        .map(|s| {
            let mut nodes = s.into_iter().map(&index).collect::<Vec<_>>();
            nodes.sort_unstable();
            nodes
        })
        .collect();
    result.sort_unstable();
    result
}

fn build(edges: &[Edge], n: usize) -> Native {
    let mut graph = Native::from_sorted_edges(edges).unwrap();
    while graph.node_count() < n {
        graph.add_node(());
    }
    assert_eq!(graph.node_count(), n);
    assert_eq!(graph.edge_count(), edges.len());
    graph
}

fn main() -> Result<()> {
    let args = env::args().skip(1).collect::<Vec<_>>();
    if args.iter().any(|a| a == "--help") {
        println!("cargo bench --features petgraph --bench petgraph [-- --test | --json]");
        return Ok(());
    }
    let smoke = !args.iter().any(|a| a == "--bench") || args.iter().any(|a| a == "--test");
    let rounds = if smoke {
        1
    } else {
        env::var("CSR_ROUNDS")
            .unwrap_or_else(|_| "6".into())
            .parse()?
    };
    if rounds == 0 {
        return Err("CSR_ROUNDS must be positive".into());
    }
    let bench = Bench {
        rounds,
        json: args.iter().any(|a| a == "--json"),
    };
    neug::init_logging(false)?;
    if smoke {
        bench.run("smoke", Fixture::synthetic(1000, 10), "whole")?;
        return bench.run("smoke_filtered", Fixture::synthetic(1000, 10), "subset");
    }
    for (case, n, d, projection) in [
        ("small", 30000, 10, "whole"),
        ("large", 120000, 10, "whole"),
        ("dense", 30000, 40, "whole"),
        ("filtered", 120000, 10, "subset"),
        ("node_only", 120000, 10, "vertices"),
        ("edge_only", 30000, 10, "links"),
    ] {
        bench.run(case, Fixture::synthetic(n, d), projection)?;
    }
    if let Some(path) = env::var_os("OGBN_MAG_DIR") {
        bench.run("mag", Fixture::mag(path.as_ref())?, "whole")?;
    }
    Ok(())
}
