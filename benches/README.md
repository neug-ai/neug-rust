# petgraph algorithm benchmarks

From the Rust SDK checkout, run the Criterion benchmark with Rust 1.85 or
later and the matching [Lite C SDK](../README.md#use-a-local-sdk).

```sh
cargo bench --locked --bench petgraph
cargo bench --locked --bench petgraph -- dijkstra
```

Criterion measures breadth-first traversal from node 0, Dijkstra shortest
paths from node 0, and Kosaraju strongly connected components. The harness
builds each directed graph before timing. The full graphs have ten outgoing
edges per vertex. The filtered case keeps every tenth vertex of the 120,000
vertex graph and only edges between those vertices with cost at most four.
All three cases reuse the deterministic graph generator from the historical
CSR benchmark.

## Example Criterion run

The following point estimates are from `cargo bench --locked --bench petgraph
-- --quick` on December 11, 2026, using Apple M4 Pro, macOS 15.7.9, and
Rust 1.85.0. Times are in milliseconds.

| Workload | BFS | Dijkstra | Kosaraju SCC |
| --- | ---: | ---: | ---: |
| 30,000 vertices (full) | 0.828 | 5.655 | 4.819 |
| 120,000 vertices (full) | 9.464 | 38.101 | 66.952 |
| 12,000 vertices (filtered) | 0.080 | 1.125 | 0.533 |

## Historical measurements

The table shows the archived NeuG CSR benchmark from November 22, 2026
(`overall-summary.txt` and `raw-overall.json`). It ran on an Apple M4 Pro with
macOS 15.7.9, Rust 1.89.0, and petgraph 0.8.3. Each number is the median across
seven process runs, each with three timed trials. Times are in milliseconds.

| Vertices | Edges | Workload | Algorithm | petgraph `DiGraph` | NeuG CSR prototype |
| ---: | ---: | --- | --- | ---: | ---: |
| 30,000 | 300,000 | Full | BFS | 0.912 | 7.374 |
| 30,000 | 300,000 | Full | Dijkstra | 5.772 | 33.301 |
| 30,000 | 300,000 | Full | Kosaraju SCC | 4.700 | 21.394 |
| 120,000 | 1,200,000 | Full | BFS | 9.567 | 39.671 |
| 120,000 | 1,200,000 | Full | Dijkstra | 38.325 | 149.715 |
| 120,000 | 1,200,000 | Full | Kosaraju SCC | 60.569 | 98.755 |
| 12,000 | 38,558 | Filtered | BFS | 0.159 | 2.707 |
| 12,000 | 38,558 | Filtered | Dijkstra | 1.123 | 6.409 |
| 12,000 | 38,558 | Filtered | Kosaraju SCC | 0.631 | 7.770 |

The historical harness timed result checksums along with the algorithms.
The current Criterion target measures the petgraph algorithms on `DiGraph`.
Treat the archived CSR numbers as context for the earlier prototype and
compare Criterion runs made with the same harness and toolchain.
