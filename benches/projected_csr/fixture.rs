// Copyright 2026 Alibaba Group Holding Limited.
// SPDX-License-Identifier: Apache-2.0

use super::{Edge, Result};
use neug::{Database, NodeProjection, RelationshipProjection};
use std::{
    collections::BTreeMap,
    fs::File,
    io::{BufRead, BufReader, BufWriter, Write},
    path::Path,
};

pub struct Fixture {
    pub nodes: u32,
    pub edges: Vec<Edge>,
    pub removed: usize,
    pub start: u32,
}

fn mix(mut x: u64) -> u64 {
    x = (x ^ (x >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94d049bb133111eb);
    x ^ (x >> 31)
}

impl Fixture {
    fn new(nodes: u32, mut edges: Vec<Edge>, start: u32) -> Self {
        // Csr requires a unique, increasing list of targets. Give both
        // backends the same minimum-cost edge for each ordered pair.
        let total = edges.len();
        edges.sort_unstable_by(|a, b| {
            (a.0, a.1)
                .cmp(&(b.0, b.1))
                .then_with(|| a.2.total_cmp(&b.2))
        });
        edges.dedup_by_key(|e| (e.0, e.1));
        Self {
            nodes,
            removed: total - edges.len(),
            edges,
            start,
        }
    }

    pub fn synthetic(nodes: u32, degree: u32) -> Self {
        let mut edges = Vec::new();
        for u in 0..nodes {
            for k in 0..degree {
                let r = mix(u64::from(u * degree + k));
                let v = match k {
                    0 => (u + 1) % nodes,
                    1 => (u + 10) % nodes,
                    2..=5 => (r % u64::from(nodes / 10)) as u32 * 10 + u % 10,
                    _ => (r % u64::from(nodes)) as u32,
                };
                let weight = if k < 2 { 1 } else { (r >> 32) % 8 + 1 };
                edges.push((u, v, weight as f64));
            }
        }
        Self::new(nodes, edges, 0)
    }

    pub fn mag(path: &Path) -> Result<Self> {
        let mut ids = BTreeMap::new();
        let mut degree = Vec::new();
        let mut edges = Vec::new();
        for line in BufReader::new(File::open(path.join("author_writes_paper.csv"))?)
            .lines()
            .skip(1)
        {
            let line = line?;
            let (a, b) = line.split_once(',').ok_or("invalid MAG edge")?;
            let mut index = |paper: bool, id: u32| {
                *ids.entry((paper, id)).or_insert_with(|| {
                    degree.push(0u32);
                    degree.len() as u32 - 1
                })
            };
            let (u, v) = (index(false, a.parse()?), index(true, b.parse()?));
            degree[u as usize] += 1;
            degree[v as usize] += 1;
            edges.extend([(u, v, 1.0), (v, u, 1.0)]);
        }
        let start = degree
            .iter()
            .enumerate()
            .max_by_key(|(_, d)| **d)
            .unwrap()
            .0;
        Ok(Self::new(ids.len() as u32, edges, start as u32))
    }

    pub fn import(&self, dir: &Path) -> Result<()> {
        let nodes = dir.join("nodes.csv");
        let rels = dir.join("rels.csv");
        {
            let mut n = BufWriter::new(File::create(&nodes)?);
            writeln!(n, "id,keep")?;
            for u in 0..self.nodes {
                writeln!(n, "{u},{}", u % 10 == 0)?;
            }
            n.flush()?;
            let mut r = BufWriter::new(File::create(&rels)?);
            writeln!(r, "src,dst,cost")?;
            for &(u, v, w) in &self.edges {
                writeln!(r, "{u},{v},{w}")?;
            }
            r.flush()?;
        }
        let mut db = Database::open(dir.join("db"))?;
        {
            let mut c = db.connect()?;
            c.execute("CREATE NODE TABLE N(id INT64, keep BOOL, PRIMARY KEY(id))")?;
            c.execute("CREATE REL TABLE LINK(FROM N TO N, cost INT64)")?;
            for (label, file) in [("N", nodes), ("LINK", rels)] {
                let path = file
                    .to_str()
                    .ok_or("non UTF-8 path")?
                    .replace('\\', "/")
                    .replace('\'', "\\'");
                c.execute(&format!(
                    "COPY {label} FROM '{path}' (header=true, delim=',')"
                ))?;
            }
            let mut projections = vec![("whole", "", ""), ("subset", "n.keep", "r.cost <= 4")];
            if std::env::var_os("CSR_FILTER_BENCH").is_some() {
                projections.extend([("vertices", "n.keep", ""), ("links", "", "r.cost <= 4")]);
            }
            for (name, node, edge) in projections {
                c.project_graph(
                    name,
                    &[NodeProjection {
                        label: "N",
                        predicate: node,
                    }],
                    &[RelationshipProjection {
                        source: "N",
                        label: "LINK",
                        target: "N",
                        predicate: edge,
                    }],
                )?;
            }
        }
        db.close()?;
        Ok(())
    }
}
