// Copyright 2026 Alibaba Group Holding Limited.
// SPDX-License-Identifier: Apache-2.0

//! Matched petgraph Csr and projected NeuG reads. See benches/README.md.
#[path = "projected_csr/fixture.rs"]
mod fixture;
#[path = "projected_csr/kernels.rs"]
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
    visit::EdgeRef,
};
use serde_json::json;
use std::{env, hint::black_box, time::Instant};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
type Native = Csr<(), f64>;
type Edge = (u32, u32, f64);

fn timed<T>(f: impl FnOnce() -> T) -> (f64, T) {
    let t = Instant::now();
    let value = black_box(f());
    (t.elapsed().as_secs_f64() * 1000.0, value)
}

fn pair<T, U>(
    name: &str,
    runs: usize,
    mut a: impl FnMut() -> T,
    mut b: impl FnMut() -> U,
    check: impl Fn(T, U),
) {
    check(a(), b());
    let mut csr = Vec::new();
    let mut view = Vec::new();
    for i in 0..runs {
        let (left, right);
        if i % 2 == 0 {
            left = timed(&mut a);
            right = timed(&mut b);
        } else {
            right = timed(&mut b);
            left = timed(&mut a);
        }
        csr.push(left.0);
        view.push(right.0);
        check(left.1, right.1);
    }
    println!("{}", json!({"kernel":name,"csr_ms":csr,"view_ms":view}));
}

fn build(edges: &[Edge], count: usize) -> Native {
    let mut g = Native::from_sorted_edges(edges).unwrap();
    while g.node_count() < count {
        g.add_node(());
    }
    assert_eq!(g.node_count(), count);
    assert_eq!(g.edge_count(), edges.len());
    g
}

fn export(g: &GraphView, step: u32, capacity: usize) -> neug::Result<Vec<Edge>> {
    let mut rows = Vec::with_capacity(capacity);
    for node in g.try_nodes()? {
        for edge in g.try_edges(node?, Direction::Outgoing)? {
            let e = edge?;
            rows.push((e.source as u32 / step, e.target as u32 / step, e.weight));
        }
    }
    if !rows.is_sorted_by_key(|e| (e.0, e.1)) {
        rows.sort_unstable_by_key(|e| (e.0, e.1));
    }
    Ok(rows)
}

fn algorithms(csr: &Native, rev: &Native, g: &GraphView, source: u32, step: u32, runs: usize) {
    let native = |u: u32| u as usize;
    let id = |v: i64| v as usize / step as usize;
    let target = |u: u32| i64::from(u * step);
    let src = target(source);
    let n = csr.node_count();
    let reached = bfs(csr, source).len();
    let components = kosaraju_scc(&Both(csr, rev)).len();
    println!(
        "{}",
        json!({"reached":reached,"components":components,"source":source})
    );
    let check_visit = |mut a: Vec<u32>, b: Vec<i64>| {
        let mut b = b.into_iter().map(|v| id(v) as u32).collect::<Vec<_>>();
        a.sort_unstable();
        b.sort_unstable();
        assert_eq!(a.len(), reached);
        assert!(a == b, "visited nodes differ");
    };
    pair(
        "BFS",
        runs,
        || bfs(csr, source),
        || bfs(g, src),
        check_visit,
    );
    pair(
        "DFS",
        runs,
        || dfs(csr, source),
        || dfs(g, src),
        check_visit,
    );
    pair(
        "Dijkstra",
        runs,
        || dijkstra(csr, source, None, |e| *e.weight()),
        || dijkstra(g, src, None, |e| *e.weight()),
        |a, b| {
            assert_eq!(a.len(), b.len());
            for (u, cost) in a {
                assert_eq!(b[&target(u)], cost);
            }
        },
    );
    pair(
        "Kosaraju",
        runs,
        || kosaraju_scc(&Both(csr, rev)),
        || kosaraju_scc(g),
        |mut a, b| {
            let mut b = b
                .into_iter()
                .map(|c| c.into_iter().map(|v| id(v) as u32).collect::<Vec<_>>())
                .collect::<Vec<_>>();
            for sets in [&mut a, &mut b] {
                for c in sets.iter_mut() {
                    c.sort_unstable();
                }
                sets.sort_unstable();
            }
            assert!(a == b, "SCC memberships differ");
        },
    );
    pair(
        "Dominators",
        runs,
        || simple_fast(csr, source),
        || simple_fast(g, src),
        |a, b| {
            for u in 0..n as u32 {
                assert_eq!(
                    a.immediate_dominator(u).map(target),
                    b.immediate_dominator(target(u))
                );
            }
        },
    );
    pair(
        "PageRank10",
        runs,
        || rank(csr, n, native),
        || rank(g, n, id),
        |a, b| {
            assert!((a.iter().sum::<f64>() - 1.0).abs() < 1e-8);
            assert!(a.iter().zip(b).all(|(u, v)| (u - v).abs() < 1e-12));
        },
    );
    pair(
        "DenseBFS",
        runs,
        || dense_bfs(csr, source, n, native),
        || dense_bfs(g, src, n, id),
        check_visit,
    );
    pair(
        "Neighbors",
        runs,
        || scan(csr, native),
        || scan(g, id),
        |a, b| assert_eq!(a, b),
    );
    pair(
        "Weighted",
        runs,
        || weighted(csr, native),
        || weighted(g, id),
        |a, b| assert_eq!(a, b),
    );
}

// Single-query comparison on an already open DB. The CSR side pays for
// extraction, construction and dropping the graph every time. Use only
// neighbor spans for unweighted work. Both sides know the fixture sizes.
fn single_query(
    conn: &mut neug::Connection<'_>,
    projection: &str,
    csr: &Native,
    source: u32,
    step: u32,
    runs: usize,
) {
    let conn = std::cell::RefCell::new(conn);
    let src = i64::from(source * step);
    let n = csr.node_count();
    let sweep = env::var_os("CSR_PREFIX_SWEEP").is_some();
    let limits = if env::var("CSR_PREFIX_SWEEP").as_deref() == Ok("detail") {
        // Additional samples around the crossover with bitmap visits.
        vec![64000, 68000, 72000, 76000, 80000, 84000]
    } else if sweep {
        vec![
            100, 1200, 6000, 12000, 24000, 36000, 42000, 48000, 54000, 60000, 90000, n,
        ]
    } else {
        vec![100, n]
    };
    let materialize = || {
        conn.borrow_mut()
            .read_graph(projection, None, |g| {
                let mut pairs = Vec::with_capacity(csr.edge_count());
                for u in g.try_nodes()? {
                    let u = u?;
                    for v in g.try_neighbors(u, Direction::Outgoing)? {
                        pairs.push((u as u32 / step, v? as u32 / step));
                    }
                }
                if !pairs.is_sorted() {
                    pairs.sort_unstable();
                }
                let mut graph = Csr::<(), ()>::from_sorted_edges(&pairs).unwrap();
                while graph.node_count() < n {
                    graph.add_node(());
                }
                Ok(graph)
            })
            .unwrap()
    };
    for limit in limits {
        let name = if sweep {
            format!("prefix-{limit}")
        } else if limit == n {
            String::from("OnceBFS")
        } else {
            String::from("Once100")
        };
        pair(
            &name,
            runs,
            || {
                let graph = materialize();
                let mut search = petgraph::visit::Bfs::new(&graph, source);
                std::iter::from_fn(|| search.next(&graph))
                    .take(limit)
                    .collect::<Vec<_>>()
            },
            || {
                conn.borrow_mut()
                    .read_graph(projection, None, |g| {
                        let mut search = petgraph::visit::Bfs::new(g, src);
                        Ok(std::iter::from_fn(|| search.next(g))
                            .take(limit)
                            .collect::<Vec<_>>())
                    })
                    .unwrap()
            },
            |a, b| {
                assert!(
                    a.into_iter().map(|v| i64::from(v * step)).eq(b),
                    "different BFS order"
                )
            },
        );
    }
    if sweep {
        return;
    }
    if env::var_os("CSR_FILTER_BENCH").is_some() {
        pair(
            "OncePageRank10",
            runs,
            || rank(&materialize(), n, |u| u as usize),
            || {
                conn.borrow_mut()
                    .read_graph(projection, None, |g| {
                        Ok(rank(g, n, |u| u as usize / step as usize))
                    })
                    .unwrap()
            },
            |a, b| {
                assert_eq!(a.len(), b.len());
                assert!(a.iter().zip(b).all(|(u, v)| (u - v).abs() < 1e-12));
            },
        );
    }
    pair(
        "OnceDijkstra",
        runs,
        || {
            let graph = conn
                .borrow_mut()
                .read_graph(projection, Some("cost"), |g| {
                    Ok(build(&export(g, step, csr.edge_count())?, n))
                })
                .unwrap();
            dijkstra(&graph, source, None, |e| *e.weight())
        },
        || {
            conn.borrow_mut()
                .read_graph(projection, Some("cost"), |g| {
                    Ok(dijkstra(g, src, None, |e| *e.weight()))
                })
                .unwrap()
        },
        |a, b| {
            assert_eq!(a.len(), b.len());
            for (u, cost) in a {
                assert_eq!(b[&i64::from(u * step)], cost);
            }
        },
    );
}

fn run(name: &str, fixture: Fixture, projection: &str, runs: usize) -> Result<()> {
    let dir = tempfile::tempdir()?;
    let (import_ms, import) = timed(|| fixture.import(dir.path()));
    import?;
    let (open_ms, db) = timed(|| Database::open_read_only(dir.path().join("db")));
    let db = db?;
    let mut conn = db.connect()?;
    // The fast ordinal map below is valid only for one ordered, dense label.
    let rows = conn.query("MATCH (n:N) RETURN id(n), n.id")?;
    for row in rows.rows()? {
        assert_eq!(
            row.get::<i64>(0)?,
            row.get::<i64>(1)?,
            "unexpected internal ID layout"
        );
    }
    drop(rows);
    let step = if matches!(projection, "subset" | "vertices") {
        10
    } else {
        1
    };
    let filter_cost = matches!(projection, "subset" | "links");
    let n = (fixture.nodes / step) as usize;
    let edges: Vec<Edge> = fixture
        .edges
        .iter()
        .filter(|&&(u, v, w)| u % step == 0 && v % step == 0 && (!filter_cost || w <= 4.0))
        .map(|&(u, v, w)| (u / step, v / step, w))
        .collect();
    let csr = build(&edges, n);
    let reverse = || {
        let mut rev: Vec<_> = edges.iter().map(|&(u, v, w)| (v, u, w)).collect();
        rev.sort_unstable_by_key(|e| (e.0, e.1));
        build(&rev, n)
    };
    let rev = reverse();
    conn.read_graph(projection, Some("cost"), |g| {
        let ids = g.try_nodes()?.collect::<neug::Result<Vec<_>>>()?;
        assert!(ids.into_iter().eq((0..n).map(|u| u as i64 * step as i64)));
        assert!(
            export(g, step, edges.len())? == edges,
            "projection does not match input"
        );
        Ok(())
    })?;
    let (mut setup, mut copy, mut construct, mut transpose) = (vec![], vec![], vec![], vec![]);
    for i in 0..=runs {
        let (s, read) = timed(|| conn.read_graph(projection, Some("cost"), |_| Ok(())));
        read?;
        let (c, materialized) = timed(|| {
            conn.read_graph(projection, Some("cost"), |g| {
                Ok(build(&export(g, step, edges.len())?, n))
            })
        });
        drop(materialized?);
        let (b, _) = timed(|| build(&edges, n));
        let (r, _) = timed(reverse);
        if i != 0 {
            setup.push(s);
            copy.push(c);
            construct.push(b);
            transpose.push(r);
        }
    }
    println!(
        "{}",
        json!({"case":name,"nodes":n,"edges":edges.len(),"removed":fixture.removed,
        "fixture_ms":import_ms,"open_ms":open_ms,"read_ms":setup,"materialize_ms":copy,
        "sorted_build_ms":construct,"reverse_ms":transpose})
    );
    if env::var_os("CSR_PREFIX_SWEEP").is_none() {
        conn.read_graph(projection, Some("cost"), |g| {
            algorithms(&csr, &rev, g, fixture.start / step, step, runs);
            Ok(())
        })?;
    }
    single_query(
        &mut conn,
        projection,
        &csr,
        fixture.start / step,
        step,
        runs,
    );
    println!("{}", json!({"verified":name}));
    Ok(())
}

fn main() -> Result<()> {
    neug::init_logging(false)?;
    if !env::args().any(|arg| arg == "--bench") || env::args().any(|arg| arg == "--test") {
        return run("smoke", Fixture::synthetic(1000, 10), "whole", 1);
    }
    let runs: usize = env::var("CSR_ROUNDS")
        .unwrap_or_else(|_| "6".into())
        .parse()?;
    assert!(runs > 0);
    if env::var_os("CSR_PREFIX_SWEEP").is_some() {
        return run("large", Fixture::synthetic(120000, 10), "whole", runs);
    }
    if env::var_os("CSR_FILTER_BENCH").is_some() {
        for (name, n, projection) in [
            ("filtered", 120000, "subset"),
            ("node_only", 120000, "vertices"),
            ("edge_only", 30000, "links"),
            ("control", 30000, "whole"),
        ] {
            run(name, Fixture::synthetic(n, 10), projection, runs)?;
        }
        return Ok(());
    }
    for (name, n, d, projection) in [
        ("small", 30000, 10, "whole"),
        ("large", 120000, 10, "whole"),
        ("dense", 30000, 40, "whole"),
        ("filtered", 120000, 10, "subset"),
    ] {
        run(name, Fixture::synthetic(n, d), projection, runs)?;
    }
    if let Some(path) = env::var_os("OGBN_MAG_DIR") {
        run("mag", Fixture::mag(path.as_ref())?, "whole", runs)?;
    }
    Ok(())
}
