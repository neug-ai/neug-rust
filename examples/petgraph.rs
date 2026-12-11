// Copyright 2026 Alibaba Group Holding Limited.
// SPDX-License-Identifier: Apache-2.0

use std::collections::HashMap;

use neug::{Database, Error, Result};
use petgraph::{algo::dijkstra, graph::DiGraph};

fn main() -> Result<()> {
    let mut db = Database::temporary()?;
    let (graph, start) = {
        let mut conn = db.connect()?;
        conn.execute("CREATE NODE TABLE Place(id INT64, PRIMARY KEY(id))")?;
        conn.execute("CREATE REL TABLE ROAD(FROM Place TO Place, cost INT64)")?;
        conn.execute(
            "CREATE (:Place {id:10}), (:Place {id:20}), (:Place {id:30}), (:Place {id:40})",
        )?;
        conn.execute(
            "MATCH (a:Place {id:10}), (b:Place {id:20}), (c:Place {id:30}) \
             CREATE (a)-[:ROAD {cost:5}]->(b), (a)-[:ROAD {cost:12}]->(c), \
                    (b)-[:ROAD {cost:3}]->(c)",
        )?;

        let mut graph = DiGraph::<i64, i64>::new();
        let mut nodes = HashMap::new();
        // Load the vertices separately so that isolated places are retained.
        for row in conn
            .query("MATCH (p:Place) RETURN p.id ORDER BY p.id")?
            .rows()?
        {
            let id = row.get(0)?;
            nodes.insert(id, graph.add_node(id));
        }
        let roads = conn.query("MATCH (a:Place)-[r:ROAD]->(b:Place) RETURN a.id, b.id, r.cost")?;
        for row in roads.rows()? {
            let source: i64 = row.get(0)?;
            let target: i64 = row.get(1)?;
            let cost: i64 = row.get(2)?;
            if cost < 0 {
                return Err(Error::InvalidInput(
                    "Dijkstra requires nonnegative road costs",
                ));
            }
            graph.add_edge(nodes[&source], nodes[&target], cost);
        }
        (graph, nodes[&10])
    };
    db.close()?;

    let distances = dijkstra(&graph, start, None, |road| *road.weight());
    for place in graph.node_indices() {
        let id = graph[place];
        match distances.get(&place) {
            Some(cost) => println!("{} -> {id}: {cost}", graph[start]),
            None => println!("{} -> {id}: unreachable", graph[start]),
        }
    }
    Ok(())
}
