// Copyright 2026 Alibaba Group Holding Limited.
// SPDX-License-Identifier: Apache-2.0

//! Run BFS and Dijkstra directly on the same projected NeuG read.
use neug::{Database, Result};
use petgraph::{
    algo::dijkstra,
    visit::{Bfs, EdgeRef},
};

fn main() -> Result<()> {
    neug::init_logging(false)?;
    let db = Database::temporary()?;
    let mut conn = db.connect()?;
    conn.execute("CREATE NODE TABLE Place(id INT64, PRIMARY KEY(id))")?;
    conn.execute("CREATE REL TABLE ROAD(FROM Place TO Place, cost INT64)")?;
    conn.execute(
        "CREATE (a:Place {id:10}), (b:Place {id:20}), (c:Place {id:30}), (:Place {id:40}), \
         (a)-[:ROAD {cost:5}]->(b), (a)-[:ROAD {cost:12}]->(c), (b)-[:ROAD {cost:3}]->(c)",
    )?;
    conn.execute("CALL project_graph('roads', ['Place'], {'[Place,ROAD,Place]': 'r.cost >= 0'})")?;
    // Resolve the two endpoints using Cypher internal IDs. No adjacency export.
    let ids = conn.query("MATCH (p:Place) WHERE p.id IN [10, 30] RETURN id(p) ORDER BY p.id")?;
    let start: i64 = ids.row(0)?.get(0)?;
    let goal: i64 = ids.row(1)?.get(0)?;
    let (visited, distances) = conn.graph("roads").weight("cost").read(|graph| {
        let mut bfs = Bfs::new(graph, start);
        let mut visited = 0;
        while bfs.next(graph).is_some() {
            visited += 1;
        }
        Ok((visited, dijkstra(graph, start, None, |e| *e.weight())))
    })?;
    assert_eq!(visited, 3);
    assert_eq!(distances[&goal], 8.0);
    println!(
        "Reached {visited} places. Cheapest route from 10 to 30 costs {}.",
        distances[&goal]
    );
    Ok(())
}
