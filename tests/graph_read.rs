// Copyright 2026 Alibaba Group Holding Limited.
// SPDX-License-Identifier: Apache-2.0

use neug::{
    Connection, Database, Error, NodeProjection, Params, RelationshipProjection, Result,
    StatusCode,
    graph::Direction::{Incoming, Outgoing},
};

// Independent embedded databases share the native procedure catalog.
// Keep their lifetimes disjoint even under the default parallel test runner.
static DATABASE: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn sorted(mut ids: Vec<i64>) -> Vec<i64> {
    ids.sort_unstable();
    ids
}

fn roads(conn: &mut Connection<'_>) -> Result<[i64; 4]> {
    conn.execute("CREATE NODE TABLE Place(id INT64, PRIMARY KEY(id))")?;
    conn.execute("CREATE REL TABLE ROAD(FROM Place TO Place, cost INT64)")?;
    conn.execute(
        "CREATE (a:Place {id:10}), (b:Place {id:20}), (c:Place {id:30}), (:Place {id:40}), \
         (a)-[:ROAD {cost:5}]->(b), (a)-[:ROAD {cost:12}]->(c), \
         (a)-[:ROAD {cost:2}]->(b), (b)-[:ROAD {cost:3}]->(c)",
    )?;
    conn.execute("CALL project_graph('roads', ['Place'], ['[Place,ROAD,Place]'])")?;
    let ids = conn.query("MATCH (p:Place) RETURN id(p) ORDER BY p.id")?;
    Ok([
        ids.row(0)?.get(0)?,
        ids.row(1)?.get(0)?,
        ids.row(2)?.get(0)?,
        ids.row(3)?.get(0)?,
    ])
}

#[test]
fn graph_options_apply_to_one_read() -> Result<()> {
    let _guard = DATABASE.lock().unwrap_or_else(|e| e.into_inner());
    let db = Database::temporary()?;
    let mut conn = db.connect()?;
    let [a, _, _, _] = roads(&mut conn)?;

    let error = conn.graph("roads").weight("").read(|_| Ok(())).unwrap_err();
    assert!(matches!(error, Error::InvalidInput(_)));
    let cost = conn.graph("roads").weight("cost").read(|g| {
        let mut sum = 0.0;
        for edge in g.try_edges(a, Outgoing)? {
            sum += edge?.weight;
        }
        Ok(sum)
    })?;
    assert_eq!(cost, 19.0);

    conn.execute("CREATE (:Place {id:50})")?;
    conn.graph("roads").read(|g| {
        assert_eq!(g.try_nodes()?.collect::<Result<Vec<_>>>()?.len(), 5);
        for edge in g.try_edges(a, Outgoing)? {
            assert_eq!(edge?.weight, 1.0);
        }
        Ok(())
    })
}

#[test]
fn parameters_split_rows_and_filter_endpoints() -> Result<()> {
    let _guard = DATABASE.lock().unwrap_or_else(|e| e.into_inner());
    let db = Database::temporary()?;
    let mut conn = db.connect()?;
    let [a, b, c, d] = roads(&mut conn)?;
    let mut params = Params::new();
    params.insert("limit_id", 30);
    params.insert("budget", 5);
    conn.project_graph_with(
        "short",
        &[NodeProjection {
            label: "Place",
            predicate: "n.id <= $limit_id",
        }],
        &[RelationshipProjection {
            source: "Place",
            label: "ROAD",
            target: "Place",
            predicate: "r.cost <= $budget",
        }],
        &params,
    )?;
    assert!(conn.graph("short").read(|_| Ok(())).is_err());
    conn.read_graph_with("short", Some("cost"), &params, |g| {
        assert_eq!(
            sorted(g.try_nodes()?.collect::<Result<_>>()?),
            sorted(vec![a, b, c])
        );
        // The middle outgoing edge is filtered out. Independent cursors must
        // resume across that gap even if the same row is opened again.
        let mut ids = g.try_neighbors(a, Outgoing)?;
        assert_eq!(ids.next().transpose()?, Some(b));
        assert_eq!(
            g.try_neighbors(a, Outgoing)?.collect::<Result<Vec<_>>>()?,
            [b, b]
        );
        assert_eq!(
            g.try_neighbors(b, Incoming)?.collect::<Result<Vec<_>>>()?,
            [a, a]
        );
        assert_eq!(ids.next().transpose()?, Some(b));
        assert!(ids.next().is_none());
        assert!(ids.next().is_none());
        let mut out = g.try_edges(a, Outgoing)?.collect::<Result<Vec<_>>>()?;
        let mut incoming = g.try_edges(b, Incoming)?.collect::<Result<Vec<_>>>()?;
        out.sort_by(|a, b| a.weight.total_cmp(&b.weight));
        incoming.sort_by(|a, b| a.weight.total_cmp(&b.weight));
        assert_eq!(out, incoming);
        assert_eq!((out[0].source, out[0].target), (a, b));
        assert_eq!([out[0].weight, out[1].weight], [2.0, 5.0]);
        assert!(
            matches!(g.try_edges(d, Outgoing), Err(e) if e.status_code()==Some(StatusCode::INDEX))
        );
        Ok(())
    })?;
    params.insert("limit_id", 20);
    params.insert("budget", 12);
    conn.read_graph_with("short", None, &params, |g| {
        assert_eq!(
            sorted(g.try_nodes()?.collect::<Result<_>>()?),
            sorted(vec![a, b])
        );
        assert_eq!(
            g.try_neighbors(a, Outgoing)?.collect::<Result<Vec<_>>>()?,
            [b, b]
        );
        assert!(g.try_edges(b, Outgoing)?.next().is_none());
        Ok(())
    })?;
    params.insert("budget", 2);
    let edge = conn
        .graph("short")
        .weight("cost")
        .params(&params)
        .read(|g| g.try_edges(a, Outgoing)?.next().transpose())?;
    assert_eq!(edge.unwrap().weight, 2.0);
    conn.graph("short").params(&params).read(|g| {
        let edges = g.try_edges(a, Outgoing)?.collect::<Result<Vec<_>>>()?;
        assert_eq!(edges.len(), 1);
        assert_eq!(edges[0].weight, 1.0);
        Ok(())
    })
}

#[test]
fn multiple_labels_and_neighbor_prefixes() -> Result<()> {
    let _guard = DATABASE.lock().unwrap_or_else(|e| e.into_inner());
    let db = Database::temporary()?;
    let mut conn = db.connect()?;
    let [a, _, _, _] = roads(&mut conn)?;
    conn.execute("CREATE NODE TABLE City(id INT64, PRIMARY KEY(id))")?;
    conn.execute("CREATE REL TABLE IN_CITY(FROM Place TO City)")?;
    conn.execute("MATCH (a:Place {id:10}) CREATE (a)-[:IN_CITY]->(:City {id:10})")?;
    conn.execute("CALL project_graph('cities', ['Place','City'], ['[Place,IN_CITY,City]'])")?;
    let city: i64 = conn.query("MATCH (n:City) RETURN id(n)")?.row(0)?.get(0)?;
    assert_ne!(a, city);
    conn.read_graph("cities", None, |g| {
        assert_eq!(g.try_nodes()?.collect::<Result<Vec<_>>>()?.len(), 5);
        assert_eq!(
            g.try_neighbors(a, Outgoing)?.next().transpose()?,
            Some(city)
        );
        assert_eq!(
            g.try_neighbors(city, Incoming)?.next().transpose()?,
            Some(a)
        );
        let edge = g.try_edges(city, Incoming)?.next().unwrap()?;
        assert_eq!((edge.source, edge.target, edge.weight), (a, city, 1.0));
        #[cfg(feature = "petgraph")]
        {
            use petgraph::visit::{VisitMap, Visitable};
            let mut map = g.visit_map();
            let ids = [
                a,
                city,
                63,
                64,
                65535,
                65536,
                (1 << 20) + 4,
                i64::MIN,
                i64::MAX,
            ];
            for id in ids {
                assert!(!map.is_visited(&id));
                assert!(map.visit(id));
                assert!(!map.visit(id));
                assert!(map.is_visited(&id));
            }
            for id in ids {
                assert!(map.unvisit(id));
                assert!(!map.unvisit(id));
                assert!(map.visit(id));
            }
            g.reset_map(&mut map);
            for id in ids.into_iter().rev() {
                assert!(!map.is_visited(&id));
                assert!(map.visit(id));
            }
        }
        Ok(())
    })
}

#[test]
fn node_ranges_skip_deletions_and_row_iterators_stay_exhausted() -> Result<()> {
    let _guard = DATABASE.lock().unwrap_or_else(|e| e.into_inner());
    let db = Database::temporary()?;
    let mut conn = db.connect()?;
    let [a, b, c, isolated] = roads(&mut conn)?;
    conn.execute("CREATE (:Place {id:50})")?;
    conn.execute("CREATE (:Place {id:60})")?;
    conn.execute("MATCH (p:Place {id:50}) DELETE p")?;
    let last: i64 = conn
        .query("MATCH (p:Place {id:60}) RETURN id(p)")?
        .row(0)?
        .get(0)?;
    conn.read_graph("roads", Some("cost"), |g| {
        let mut nodes = g.try_nodes()?;
        let expected = sorted(vec![a, b, c, isolated, last]);
        assert_eq!(nodes.next().transpose()?, Some(expected[0]));
        assert_eq!(nodes.by_ref().collect::<Result<Vec<_>>>()?, expected[1..]);
        assert!(nodes.next().is_none());
        let mut edges = g.try_edges(a, Outgoing)?;
        let mut ids = g.try_neighbors(a, Outgoing)?;
        for _ in 0..3 {
            let edge = edges.next().unwrap()?;
            assert_eq!(ids.next().transpose()?, Some(edge.target));
        }
        for _ in 0..2 {
            assert!(edges.next().is_none());
            assert!(ids.next().is_none());
        }
        assert!(g.try_edges(last, Incoming)?.next().is_none());
        assert!(g.try_neighbors(last, Outgoing)?.next().is_none());
        Ok(())
    })
}

#[test]
fn numeric_weights_and_detached_properties() -> Result<()> {
    let _guard = DATABASE.lock().unwrap_or_else(|e| e.into_inner());
    let db = Database::temporary()?;
    let mut conn = db.connect()?;
    conn.execute("CREATE NODE TABLE N(id INT64, PRIMARY KEY(id))")?;
    conn.execute("CREATE (:N {id:1}), (:N {id:2})")?;
    let ids = conn.query("MATCH (n:N) RETURN id(n) ORDER BY n.id")?;
    let a: i64 = ids.row(0)?.get(0)?;
    let b: i64 = ids.row(1)?.get(0)?;
    let mut relations = Vec::new();
    let mut all_weights = Vec::new();
    for (i, (ty, value)) in [
        ("INT32", "-7"),
        ("UINT32", "4000000000"),
        ("INT64", "-8000000000"),
        ("UINT64", "5000000000"),
        ("FLOAT", "1.25"),
        ("DOUBLE", "-2.75"),
        ("DOUBLE, extra INT64", "3.5"),
    ]
    .into_iter()
    .enumerate()
    {
        let label = format!("R{i}");
        relations.push(format!("'[N,{label},N]'"));
        all_weights.extend([value.parse::<f64>().unwrap(), 1.0]);
        conn.execute(&format!("CREATE REL TABLE {label}(FROM N TO N, cost {ty})"))?;
        conn.execute(&format!(
            "MATCH (a:N {{id:1}}),(b:N {{id:2}}) CREATE (a)-[:{label} {{cost:{value}}}]->(b), (a)-[:{label} {{cost:1}}]->(b)"
        ))?;
        conn.execute(&format!(
            "CALL project_graph('p{i}', ['N'], ['[N,{label},N]'])"
        ))?;
        conn.read_graph(&format!("p{i}"), Some("cost"), |g| {
            let mut expected = [value.parse::<f64>().unwrap(), 1.0];
            expected.sort_by(f64::total_cmp);
            for (root, direction) in [(a, Outgoing), (b, Incoming)] {
                let mut weights = Vec::new();
                for edge in g.try_edges(root, direction)? {
                    let edge = edge?;
                    assert_eq!((edge.source, edge.target), (a, b));
                    weights.push(edge.weight);
                }
                weights.sort_by(f64::total_cmp);
                assert_eq!(weights, expected);
            }
            Ok(())
        })?;
    }
    conn.execute(&format!(
        "CALL project_graph('mixed', ['N'], [{}])",
        relations.join(",")
    ))?;
    conn.read_graph("mixed", Some("cost"), |g| {
        let mut weights = Vec::new();
        let mut kinds = std::collections::HashSet::new();
        for edge in g.try_edges(a, Outgoing)? {
            let edge = edge?;
            kinds.insert(edge.relationship_type);
            weights.push(edge.weight);
        }
        assert_eq!(kinds.len(), relations.len());
        all_weights.sort_by(f64::total_cmp);
        weights.sort_by(f64::total_cmp);
        assert_eq!(weights, all_weights);
        Ok(())
    })
}

#[test]
fn callback_cleanup_and_exclusive_connection() -> Result<()> {
    let _guard = DATABASE.lock().unwrap_or_else(|e| e.into_inner());
    let db = Database::temporary()?;
    let mut conn = db.connect()?;
    roads(&mut conn)?;
    assert!(
        conn.read_graph("missing", None, |_| -> Result<()> {
            panic!("unexpected callback")
        })
        .is_err()
    );
    let error = conn
        .read_graph("roads", Some("missing"), |_| -> Result<()> {
            panic!("unexpected callback")
        })
        .unwrap_err();
    assert_eq!(error.status_code(), Some(StatusCode::TYPE));
    let result: Result<()> = conn.graph("roads").read(|_| {
        assert!(db.connect().is_err());
        Err(Error::InvalidInput("cancelled"))
    });
    assert!(matches!(result, Err(Error::InvalidInput("cancelled"))));
    let panic = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        conn.graph("roads")
            .read(|_| -> Result<()> { panic!("stop traversal") })
    }))
    .unwrap_err();
    assert_eq!(panic.downcast_ref::<&str>(), Some(&"stop traversal"));
    conn.execute("CREATE (:Place {id:50})")?;
    conn.read_graph("roads", None, |g| {
        assert_eq!(g.try_nodes()?.collect::<Result<Vec<_>>>()?.len(), 5);
        Ok(())
    })
}

#[test]
fn graph_read_requires_an_idle_live_connection() -> Result<()> {
    let _guard = DATABASE.lock().unwrap_or_else(|e| e.into_inner());
    let db = Database::temporary()?;
    let mut conn = db.connect()?;
    roads(&mut conn)?;
    // Simulate a caller leaking a transaction guard. Only close can clean it up.
    std::mem::forget(conn.begin(neug::TransactionMode::ReadOnly)?);
    assert!(matches!(
        conn.read_graph("roads", None, |_| Ok(())),
        Err(Error::InvalidState(_))
    ));
    conn.close()?;
    assert!(matches!(
        conn.read_graph("roads", None, |_| Ok(())),
        Err(Error::InvalidState(_))
    ));
    Ok(())
}

#[test]
fn repeated_neighbor_rows_are_scoped_to_the_read_and_direction() -> Result<()> {
    let _guard = DATABASE.lock().unwrap_or_else(|e| e.into_inner());
    let db = Database::temporary()?;
    let mut conn = db.connect()?;
    let [a, b, c, d] = roads(&mut conn)?;
    conn.read_graph("roads", Some("cost"), |g| {
        let mut first = g.try_neighbors(b, Incoming)?;
        assert_eq!(first.next().transpose()?, Some(a));
        for _ in 0..2 {
            assert_eq!(
                g.try_neighbors(b, Outgoing)?.collect::<Result<Vec<_>>>()?,
                [c]
            );
            assert_eq!(
                g.try_neighbors(b, Incoming)?.collect::<Result<Vec<_>>>()?,
                [a, a]
            );
            assert!(g.try_neighbors(d, Outgoing)?.next().is_none());
            assert!(g.try_neighbors(i64::MAX, Outgoing).is_err());
        }
        assert_eq!(first.collect::<Result<Vec<_>>>()?, [a]);
        Ok(())
    })?;
    conn.execute("MATCH (x:Place {id:40}), (y:Place {id:10}) CREATE (x)-[:ROAD {cost:1}]->(y)")?;
    conn.read_graph("roads", None, |g| {
        assert_eq!(
            g.try_neighbors(d, Outgoing)?.collect::<Result<Vec<_>>>()?,
            [a]
        );
        Ok(())
    })
}

#[test]
fn fresh_read_after_growth_deletion_and_reopen() -> Result<()> {
    let _guard = DATABASE.lock().unwrap_or_else(|e| e.into_inner());
    let dir = tempfile::tempdir().unwrap();
    let mut db = Database::open(dir.path())?;
    {
        let mut conn = db.connect()?;
        let [a, b, c, _] = roads(&mut conn)?;
        let neighbors = |conn: &mut Connection<'_>| {
            conn.read_graph("roads", None, |g| {
                g.try_neighbors(a, Outgoing)?.collect::<Result<Vec<_>>>()
            })
        };
        assert_eq!(sorted(neighbors(&mut conn)?), sorted(vec![b, c, b]));
        let many = vec!["(a)-[:ROAD {cost:1}]->(b)"; 97].join(",");
        conn.execute(&format!(
            "MATCH (a:Place {{id:10}}),(b:Place {{id:20}}) CREATE {many}"
        ))?;
        assert_eq!(neighbors(&mut conn)?.len(), 100);
        conn.execute("MATCH (:Place)-[r:ROAD]->(:Place) WHERE r.cost=12 DELETE r")?;
        assert_eq!(neighbors(&mut conn)?, vec![b; 99]);
    }
    db.close()?;
    let db = Database::open_read_only(dir.path())?;
    let mut conn = db.connect()?;
    let a: i64 = conn
        .query("MATCH (n:Place {id:10}) RETURN id(n)")?
        .row(0)?
        .get(0)?;
    conn.read_graph("roads", None, |g| {
        assert_eq!(
            g.try_neighbors(a, Outgoing)?
                .collect::<Result<Vec<_>>>()?
                .len(),
            99
        );
        Ok(())
    })
}

#[cfg(feature = "petgraph")]
#[test]
fn petgraph_algorithms_and_errors() -> Result<()> {
    let _guard = DATABASE.lock().unwrap_or_else(|e| e.into_inner());
    use petgraph::{
        algo::dijkstra,
        visit::{Bfs, EdgeRef, IntoEdgeReferences, IntoNeighborsDirected, IntoNodeIdentifiers},
    };
    let db = Database::temporary()?;
    let mut conn = db.connect()?;
    let [a, b, c, d] = roads(&mut conn)?;
    let distances = conn.graph("roads").weight("cost").read(|g| {
        assert_eq!(g.node_identifiers().count(), 4);
        let ids = g
            .edge_references()
            .map(|e| e.id())
            .collect::<std::collections::HashSet<_>>();
        assert_eq!(ids.len(), 4);
        assert_eq!(
            g.neighbors_directed(b, petgraph::Incoming)
                .collect::<Vec<_>>(),
            [a, a]
        );
        let mut bfs = Bfs::new(g, a);
        let order = std::iter::from_fn(|| bfs.next(g)).collect::<Vec<_>>();
        assert_eq!(order[0], a);
        assert_eq!(sorted(order), sorted(vec![a, b, c]));
        Ok(dijkstra(g, a, None, |e| *e.weight()))
    })?;
    assert_eq!(distances[&c], 5.0);
    assert!(!distances.contains_key(&d));
    // An infallible petgraph iterator must not turn a native error into success.
    let err = conn
        .graph("roads")
        .read(|g| Ok(dijkstra(g, i64::MAX, None, |_| 1)))
        .unwrap_err();
    assert_eq!(err.status_code(), Some(StatusCode::INDEX));
    Ok(())
}

#[test]
fn fragmented_interleaved_and_early_exit() -> Result<()> {
    let _guard = DATABASE.lock().unwrap_or_else(|e| e.into_inner());
    let db = Database::temporary()?;
    let mut conn = db.connect()?;
    conn.execute("CREATE NODE TABLE V(id INT64, PRIMARY KEY(id))")?;
    conn.execute("CREATE REL TABLE L(FROM V TO V, cost INT64)")?;
    conn.execute("CREATE (:V {id:0}), (:V {id:1}), (:V {id:2}), (:V {id:3})")?;
    for i in 0..196 {
        let v = if (i % 5 == 1 || i % 64 == 63) && i != 64 {
            3
        } else {
            1 + i % 2
        };
        conn.execute(&format!("MATCH (u:V {{id:0}}),(v:V {{id:{v}}}) CREATE (u)-[:L {{cost:{i}}}]->(v),(v)-[:L {{cost:{i}}}]->(u)"))?;
    }
    conn.execute("CALL project_graph('both',{'V':'n.id < 3'},{'[V,L,V]':'r.cost >= 0'})")?;
    conn.execute("CALL project_graph('vertex',{'V':'n.id < 3'},['[V,L,V]'])")?;
    conn.execute("CALL project_graph('empty', ['V'],{'[V,L,V]':'r.cost < 0'})")?;
    conn.execute("CALL project_graph('allpass', ['V'],{'[V,L,V]':'r.cost >= 0'})")?;
    conn.execute("CALL project_graph('tail', ['V'],{'[V,L,V]':'r.cost >= 130'})")?;
    let root: i64 = conn
        .query("MATCH (u:V {id:0}) RETURN id(u)")?
        .row(0)?
        .get(0)?;
    for deleted in [false, true] {
        if deleted {
            conn.execute("MATCH ()-[e:L]->() WHERE e.cost = 65 DELETE e")?;
        }
        for p in ["both", "vertex", "empty", "allpass", "tail"] {
            conn.graph(p).weight("cost").read(|g| {
                for dir in [Incoming, Outgoing] {
                    let mut first = g.try_neighbors(root, dir)?;
                    let saved = first.next().transpose()?;
                    let expected: Vec<_> = g
                        .try_edges(root, dir)?
                        .map(|e| e.map(|e| if dir == Incoming { e.source } else { e.target }))
                        .collect::<Result<_>>()?;
                    assert_eq!(saved, expected.first().copied());
                    let len = match p {
                        "empty" => 0,
                        "tail" => 66,
                        "allpass" => 196 - deleted as usize,
                        _ => (0..196)
                            .filter(|i| i % 5 != 1 && i % 64 != 63 && (!deleted || *i != 65))
                            .count(),
                    };
                    assert_eq!(expected.len(), len);
                    for _ in 0..5 {
                        let mut a = g.try_neighbors(root, dir)?;
                        for e in &expected {
                            assert_eq!(a.next().transpose()?, Some(*e));
                        }
                        assert!(a.next().is_none() && a.next().is_none());
                        assert_eq!(
                            g.try_neighbors(root, dir)?
                                .take(2)
                                .collect::<Result<Vec<_>>>()?,
                            expected[..len.min(2)]
                        );
                    }
                    assert_eq!(first.collect::<Result<Vec<_>>>()?, expected[len.min(1)..]);
                }
                Ok(())
            })?;
        }
    }
    Ok(())
}

#[test]
fn node_ranges_restart_after_unknowns_and_holes() -> Result<()> {
    let _guard = DATABASE.lock().unwrap_or_else(|e| e.into_inner());
    let db = Database::temporary()?;
    let mut conn = db.connect()?;
    conn.execute("CREATE NODE TABLE V(id INT64, keep BOOL, PRIMARY KEY(id))")?;
    conn.execute("CREATE REL TABLE L(FROM V TO V, cost INT64)")?;
    for i in 0..193 {
        let keep = i < 64 || (i >= 128 && (i % 4 == 0 || i == 191));
        conn.execute(&format!("CREATE (:V {{id:{i},keep:{keep}}})"))?;
    }
    conn.execute("CALL project_graph('pick',{'V':'n.keep'},['[V,L,V]'])")?;
    for deleted in [false, true] {
        if deleted {
            conn.execute("MATCH (n:V) WHERE n.id=20 OR n.id=128 DELETE n")?;
        }
        let expected = (0..193)
            .filter(|i| {
                (*i < 64 || (*i >= 128 && (*i % 4 == 0 || *i == 191)))
                    && (!deleted || (*i != 20 && *i != 128))
            })
            .collect::<Vec<i64>>();
        conn.graph("pick").read(|g| {
            let mut partial = g.try_nodes()?;
            for id in &expected[..11] {
                assert_eq!(partial.next().transpose()?, Some(*id));
            }
            for _ in 0..5 {
                let mut all = g.try_nodes()?;
                assert_eq!(all.by_ref().collect::<Result<Vec<_>>>()?, expected);
                assert!(all.next().is_none());
            }
            assert_eq!(partial.collect::<Result<Vec<_>>>()?, expected[11..]);
            Ok(())
        })?;
    }
    Ok(())
}

#[test]
fn windows_filter_non_weight_properties_with_changing_parameters() -> Result<()> {
    let _guard = DATABASE.lock().unwrap_or_else(|e| e.into_inner());
    let db = Database::temporary()?;
    let mut conn = db.connect()?;
    conn.execute("CREATE NODE TABLE Stop(id INT64, active BOOL, PRIMARY KEY(id))")?;
    conn.execute("CREATE REL TABLE Way(FROM Stop TO Stop, cost DOUBLE, season INT64, open BOOL)")?;
    conn.execute("CREATE (:Stop {id:0, active:true}), (:Stop {id:1, active:true}), (:Stop {id:2, active:false}), (:Stop {id:3, active:true})")?;
    let ids = conn.query("MATCH (v:Stop) RETURN id(v) ORDER BY v.id")?;
    let key = (0..4)
        .map(|i| ids.row(i)?.get::<i64>(0))
        .collect::<Result<Vec<_>>>()?;
    for i in 0..145 {
        let dst = i % 3 + 1;
        conn.execute(&format!("MATCH (s:Stop {{id:0}}),(d:Stop {{id:{dst}}}) CREATE (s)-[:Way {{cost:{i}.5, season:{}, open:{}}}]->(d)",i%7,i%5!=0))?;
    }
    let mut params = Params::new();
    params.insert("after", 1);
    conn.project_graph_with(
        "available",
        &[NodeProjection {
            label: "Stop",
            predicate: "n.active",
        }],
        &[RelationshipProjection {
            source: "Stop",
            label: "Way",
            target: "Stop",
            predicate: "r.open AND r.season >= $after",
        }],
        &params,
    )?;
    for after in [1, 6, 0, 9, 3] {
        params.insert("after", after);
        let want: Vec<_> = (0..145)
            .filter(|i| i % 3 != 1 && i % 5 != 0 && i % 7 >= after)
            .collect();
        for weighted in [true, false] {
            let req = conn.graph("available").params(&params);
            let req = if weighted { req.weight("cost") } else { req };
            req.read(|g| {
                for _ in 0..5 {
                    let actual = g
                        .try_neighbors(key[0], Outgoing)?
                        .collect::<Result<Vec<_>>>()?;
                    assert_eq!(
                        actual,
                        want.iter()
                            .map(|i| key[(i % 3 + 1) as usize])
                            .collect::<Vec<_>>()
                    );
                    let edges = g.try_edges(key[0], Outgoing)?.collect::<Result<Vec<_>>>()?;
                    assert_eq!(edges.len(), want.len());
                    for (e, i) in edges.iter().zip(&want) {
                        assert_eq!((e.source, e.target), (key[0], key[(i % 3 + 1) as usize]));
                        assert_eq!(e.weight, if weighted { f64::from(*i) + 0.5 } else { 1.0 });
                    }
                    assert!(g.try_neighbors(key[2], Incoming).is_err());
                    for v in [1, 3] {
                        let count = want.iter().filter(|&&i| i % 3 + 1 == v).count();
                        let incoming = g
                            .try_neighbors(key[v as usize], Incoming)?
                            .collect::<Result<Vec<_>>>()?;
                        assert_eq!(incoming, vec![key[0]; count]);
                    }
                }
                Ok(())
            })?;
        }
    }
    Ok(())
}
