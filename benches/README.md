# petgraph algorithm benchmarks

From the Rust SDK checkout, run the Criterion benchmark with Rust 1.85 or
later and the matching [Lite C SDK](../README.md#use-a-local-sdk).

```sh
cargo bench --locked --bench petgraph
cargo bench --locked --bench petgraph -- dijkstra
```

The Criterion target measures the native petgraph cases below.

## NeuG CSR vs. native petgraph

Both backends run petgraph's BFS, Dijkstra, and Kosaraju SCC on the same
synthetic directed graphs. Native petgraph uses `DiGraph`. NeuG uses the CSR
adapter from a development build. BFS and Dijkstra start at vertex 0.

The full graphs have ten outgoing edges per vertex. The filtered graph
keeps every tenth vertex of the 120,000-vertex graph and edges between
those vertices with cost at most four.

The comparison ran on an Apple M4 Pro with macOS 15.7.9 (arm64), Rust 1.89.0,
and petgraph 0.8.3. Each value is the median of seven process runs, each
reporting the median of three trials. Times are in milliseconds and include
result checksums. Graph setup is outside the timed trials.

| Vertices | Edges | Workload | Algorithm | Native petgraph `DiGraph` | NeuG CSR adapter |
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
