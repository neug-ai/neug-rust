# petgraph algorithm benchmarks

Run the comparison from the Rust SDK checkout with the `csr-perf`
executable from the NeuG CSR development build. Use the native build of
that executable, which provides `prepare`, `pure-u32`, and `csr` modes.
The worker needs its CSR-enabled NeuG library at runtime. Cargo also needs
the matching [Lite C SDK](../README.md#use-a-local-sdk) for the Rust crate.

```sh
export NEUG_CSR_BENCHMARK=/path/to/csr-perf
cargo bench --locked --bench petgraph
```

The command generates both NeuG fixtures, checks graph sizes and algorithm
results across both backends, and prints both sets of timings side by side.
For a one-trial smoke run, use `cargo bench --locked --bench petgraph -- --test`.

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
| 30,000 | 300,000 | Full | BFS | 0.972 | 2.720 |
| 30,000 | 300,000 | Full | Dijkstra | 6.182 | 29.076 |
| 30,000 | 300,000 | Full | Kosaraju SCC | 4.737 | 7.026 |
| 120,000 | 1,200,000 | Full | BFS | 13.076 | 22.075 |
| 120,000 | 1,200,000 | Full | Dijkstra | 42.535 | 128.505 |
| 120,000 | 1,200,000 | Full | Kosaraju SCC | 77.263 | 39.827 |
| 12,000 | 38,558 | Filtered | BFS | 0.199 | 1.315 |
| 12,000 | 38,558 | Filtered | Dijkstra | 1.189 | 4.999 |
| 12,000 | 38,558 | Filtered | Kosaraju SCC | 0.577 | 4.022 |
