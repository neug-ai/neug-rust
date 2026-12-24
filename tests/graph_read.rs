// Copyright 2026 Alibaba Group Holding Limited.
// SPDX-License-Identifier: Apache-2.0

#![cfg(feature = "graph-read")]

use neug::{
    Connection, Database, Error, NodeProjection, Params, RelationshipProjection, Result,
    StatusCode,
    graph::Direction::{Incoming, Outgoing},
};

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
fn parameters_split_rows_and_filter_endpoints() -> Result<()> {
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
    assert!(conn.read_graph("short", None, |_| Ok(())).is_err());
    conn.read_graph_with("short", Some("cost"), &params, |g| {
        assert_eq!(
            sorted(g.try_nodes()?.collect::<Result<_>>()?),
            sorted(vec![a, b, c])
        );
        assert_eq!(
            g.try_neighbors(a, Outgoing)?.collect::<Result<Vec<_>>>()?,
            [b, b]
        );
        assert_eq!(
            g.try_neighbors(b, Incoming)?.collect::<Result<Vec<_>>>()?,
            [a, a]
        );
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
    conn.read_graph_with("short", None, &params, |g| {
        let edges = g.try_edges(a, Outgoing)?.collect::<Result<Vec<_>>>()?;
        assert_eq!(edges.len(), 1);
        assert_eq!(edges[0].weight, 1.0);
        Ok(())
    })
}

#[test]
fn multiple_labels_and_neighbor_prefixes() -> Result<()> {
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
        Ok(())
    })
}

#[test]
fn callback_cleanup_and_exclusive_connection() -> Result<()> {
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
    let result: Result<()> = conn.read_graph("roads", None, |_| {
        assert!(db.connect().is_err());
        Err(Error::InvalidInput("cancelled"))
    });
    assert!(matches!(result, Err(Error::InvalidInput("cancelled"))));
    let panic = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        conn.read_graph("roads", None, |_| -> Result<()> {
            panic!("stop traversal")
        })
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
fn fresh_read_after_growth_deletion_and_reopen() -> Result<()> {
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
    use petgraph::{
        algo::dijkstra,
        visit::{Bfs, EdgeRef, IntoEdgeReferences, IntoNeighborsDirected, IntoNodeIdentifiers},
    };
    let db = Database::temporary()?;
    let mut conn = db.connect()?;
    let [a, b, c, d] = roads(&mut conn)?;
    let distances = conn.read_graph("roads", Some("cost"), |g| {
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
        .read_graph("roads", None, |g| Ok(dijkstra(g, i64::MAX, None, |_| 1)))
        .unwrap_err();
    assert_eq!(err.status_code(), Some(StatusCode::INDEX));
    Ok(())
}
