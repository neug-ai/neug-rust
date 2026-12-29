# NeuG graph reads vs. native petgraph

`cargo bench` runs the same traversal on petgraph's native `Csr<(), f64>`,
`DiGraph<(), f64>` and NeuG's borrowed `&GraphView`. The two native graphs
are built from the input edge list. The NeuG path reads CSR spans directly
in one synchronous transaction. Algorithms allocate their own state, such
as the BFS queue, visit map and Dijkstra distance map.

## Run locally

Use a [local Lite build](../README.md#development) with the graph cursors
from [NeuG #1329](https://github.com/alibaba/neug/pull/1329). For the row,
range and weighted span paths measured below, use
[NeuG #1333](https://github.com/alibaba/neug/pull/1333) or a build containing
those changes. A complete span from `neug_graph_open_row` is reusable within
the callback. Match the runtime library to the build headers.

```sh
unset NEUG_C_API_DIR
export NEUG_BUILD_DIR=/absolute/path/to/neug/build
# macOS
export DYLD_LIBRARY_PATH="$NEUG_BUILD_DIR/src${DYLD_LIBRARY_PATH:+:$DYLD_LIBRARY_PATH}"
# On Linux use LD_LIBRARY_PATH instead.
cargo bench --locked --no-default-features --features petgraph --bench petgraph
```

The default run prints Markdown tables for six synthetic cases. Append
`-- --test` for two small correctness checks or `-- --json` for JSON Lines
containing the graph sizes, source, timing arrays and a final verification
record for each case. Set `CSR_ROUNDS` to change the sample count. Multiples
of six balance all execution orders. To include the optional seventh case,
set `OGBN_MAG_DIR` to a directory with `author_writes_paper.csv` from
`ogbn_mag_small` (header followed by author ID and paper ID).

```sh
export OGBN_MAG_DIR="$HOME/.neug/datasets/ogbn_mag_small"
for i in 1 2 3 4 5; do
  CSR_ROUNDS=6 cargo bench --locked --no-default-features --features petgraph \
    --bench petgraph -- --json > "run-$i.jsonl"
done
```

## What is timed

- Timers cover algorithm execution on an open read and prebuilt native
  graphs. Fixture import, opening the database, building native graphs,
  result checks and output formatting are outside the timers. Each operation
  has one warmup. Later operations in the same read can reuse predicate
  masks and complete neighbor row descriptors. To measure the first
  traversal separately, call `conn.graph(name).read(...)` once per sample.
- BFS and DFS count visited nodes. Dijkstra computes all reachable distances.
  Kosaraju uses a second, transposed Csr because petgraph 0.8 supplies only
  outgoing neighbors on Csr. Immediate dominators use `simple_fast`. All
  three backends run the same sparse PageRank kernel including degree
  computation and ten iterations with sink redistribution.
- A separate read verifies each node and each outgoing edge and weight
  against the input-derived Csr. Every timed round checks traversal counts,
  distances, SCC membership, immediate dominators, rank scores and scan
  checksums. Any mismatch fails the run.
- Synthetic graphs start at vertex 0 and use ten generated outgoing edges
  per vertex, or forty for the higher-degree case. All inputs retain the
  lowest weight per ordered pair to satisfy Csr's unique-neighbor constraint.
  Vertex filtering keeps IDs divisible by ten, edge filtering keeps costs at
  most four. The vertex and combined filters use the 120,000-vertex input,
  and the edge-only filter uses the 30,000-vertex input.
- MAG uses separate author and paper ID spaces, unit weights in both
  directions and the highest-degree start vertex. Fixtures use a single
  label with predictable IDs for validation and indexing score vectors.

## Local results

Measured on 2026-12-25 with an Apple M4 Pro (macOS 27.3 arm64),
Rust 1.89.0, petgraph 0.8.3, [neug-rust `5c297c2`](https://github.com/neug-ai/neug-rust/commit/5c297c283960c3e37fbd84f6b951a0f746367219)
and [NeuG Lite `2a228ec9`](https://github.com/alibaba/neug/commit/2a228ec90cda613cb1cef5d9dfc47d05427c73df)
in Release mode. The default compact directory shares an 8 MiB budget
between incoming and outgoing neighbors for each read callback.

Each value is the median of five process medians. Each process ran all
six backend orders, giving six timed samples per backend and operation.
Ratios use the unrounded times. A ratio below 1 means NeuG finished
sooner. These measurements cover warm serial traversals and exclude
graph construction, opening a read, cold starts and concurrent writes.
Short traversals varied across processes. On the 30,000-vertex small
input, the five NeuG BFS medians ranged from 1.067 to 1.566 ms.

For filtered inputs, the native graphs already contain only the selected
vertices and edges. NeuG traverses the projection in place. Complete rows
can be reused within the callback, while partial rows need cursor traversal.
With both vertex and edge filters, ten PageRank iterations took 25.184 ms
on the NeuG view and 0.536 ms on the prefiltered Csr.

### Small · 30,000 vertices · 299,848 edges

| Operation | Csr (ms) | DiGraph (ms) | NeuG (ms) | NeuG / Csr | NeuG / DiGraph |
| --- | ---: | ---: | ---: | ---: | ---: |
| BFS | 0.573 | 1.246 | 1.321 | 2.30× | 1.06× |
| DFS | 0.875 | 1.817 | 1.633 | 1.87× | 0.90× |
| Dijkstra | 5.120 | 6.746 | 7.142 | 1.39× | 1.06× |
| Kosaraju SCC | 1.979 | 6.051 | 3.373 | 1.70× | 0.56× |
| Immediate dominators | 16.782 | 19.317 | 19.642 | 1.17× | 1.02× |
| PageRank (10 iterations) | 2.365 | 3.489 | 4.324 | 1.83× | 1.24× |
| Neighbor scan | 0.255 | 0.175 | 0.225 | 0.88× | 1.29× |
| Weighted scan | 0.137 | 0.208 | 1.143 | 8.32× | 5.49× |

### Large · 120,000 vertices · 1,199,863 edges

| Operation | Csr (ms) | DiGraph (ms) | NeuG (ms) | NeuG / Csr | NeuG / DiGraph |
| --- | ---: | ---: | ---: | ---: | ---: |
| BFS | 3.251 | 13.160 | 12.766 | 3.93× | 0.97× |
| DFS | 4.449 | 12.863 | 10.759 | 2.42× | 0.84× |
| Dijkstra | 26.152 | 37.332 | 37.720 | 1.44× | 1.01× |
| Kosaraju SCC | 8.619 | 58.234 | 16.605 | 1.93× | 0.29× |
| Immediate dominators | 109.887 | 131.683 | 140.823 | 1.28× | 1.07× |
| PageRank (10 iterations) | 10.474 | 15.292 | 17.916 | 1.71× | 1.17× |
| Neighbor scan | 1.027 | 0.710 | 0.918 | 0.89× | 1.29× |
| Weighted scan | 0.539 | 0.811 | 4.531 | 8.41× | 5.59× |

### Higher degree · 30,000 vertices · 1,199,066 edges

| Operation | Csr (ms) | DiGraph (ms) | NeuG (ms) | NeuG / Csr | NeuG / DiGraph |
| --- | ---: | ---: | ---: | ---: | ---: |
| BFS | 1.829 | 10.645 | 6.313 | 3.45× | 0.59× |
| DFS | 2.253 | 6.493 | 4.574 | 2.03× | 0.70× |
| Dijkstra | 9.843 | 17.300 | 16.316 | 1.66× | 0.94× |
| Kosaraju SCC | 4.233 | 41.005 | 7.336 | 1.73× | 0.18× |
| Immediate dominators | 52.354 | 60.614 | 64.489 | 1.23× | 1.06× |
| PageRank (10 iterations) | 7.238 | 21.538 | 11.287 | 1.56× | 0.52× |
| Neighbor scan | 0.437 | 1.448 | 0.691 | 1.58× | 0.48× |
| Weighted scan | 0.403 | 1.702 | 2.875 | 7.13× | 1.69× |

### Vertex and edge filters · 12,000 vertices · 38,556 edges

| Operation | Csr (ms) | DiGraph (ms) | NeuG (ms) | NeuG / Csr | NeuG / DiGraph |
| --- | ---: | ---: | ---: | ---: | ---: |
| BFS | 0.216 | 0.324 | 3.807 | 17.59× | 11.73× |
| DFS | 0.191 | 0.298 | 2.567 | 13.44× | 8.61× |
| Dijkstra | 1.092 | 1.195 | 3.851 | 3.53× | 3.22× |
| Kosaraju SCC | 0.484 | 0.834 | 6.496 | 13.43× | 7.79× |
| Immediate dominators | 3.112 | 3.335 | 9.211 | 2.96× | 2.76× |
| PageRank (10 iterations) | 0.536 | 0.814 | 25.184 | 46.96× | 30.94× |
| Neighbor scan | 0.074 | 0.110 | 2.212 | 30.00× | 20.04× |
| Weighted scan | 0.087 | 0.109 | 2.204 | 25.19× | 20.21× |

### Vertex filter · 12,000 vertices · 64,862 edges

| Operation | Csr (ms) | DiGraph (ms) | NeuG (ms) | NeuG / Csr | NeuG / DiGraph |
| --- | ---: | ---: | ---: | ---: | ---: |
| BFS | 0.187 | 0.281 | 2.131 | 11.42× | 7.59× |
| DFS | 0.232 | 0.394 | 2.278 | 9.82× | 5.77× |
| Dijkstra | 1.535 | 1.723 | 4.163 | 2.71× | 2.42× |
| Kosaraju SCC | 0.584 | 1.137 | 5.339 | 9.15× | 4.70× |
| Immediate dominators | 4.011 | 4.404 | 10.295 | 2.57× | 2.34× |
| PageRank (10 iterations) | 0.698 | 1.038 | 23.928 | 34.28× | 23.05× |
| Neighbor scan | 0.073 | 0.098 | 1.914 | 26.37× | 19.53× |
| Weighted scan | 0.069 | 0.104 | 1.954 | 28.18× | 18.88× |

### Edge filter · 30,000 vertices · 179,804 edges

| Operation | Csr (ms) | DiGraph (ms) | NeuG (ms) | NeuG / Csr | NeuG / DiGraph |
| --- | ---: | ---: | ---: | ---: | ---: |
| BFS | 0.630 | 1.232 | 5.147 | 8.17× | 4.18× |
| DFS | 0.843 | 1.639 | 5.015 | 5.95× | 3.06× |
| Dijkstra | 3.607 | 4.489 | 8.661 | 2.40× | 1.93× |
| Kosaraju SCC | 1.714 | 3.874 | 9.970 | 5.82× | 2.57× |
| Immediate dominators | 12.390 | 13.934 | 23.314 | 1.88× | 1.67× |
| PageRank (10 iterations) | 2.485 | 4.766 | 43.974 | 17.70× | 9.23× |
| Neighbor scan | 0.211 | 0.448 | 3.821 | 18.13× | 8.53× |
| Weighted scan | 0.249 | 0.466 | 3.855 | 15.45× | 8.27× |

### OGBN-MAG subset · 218,871 vertices · 789,960 edges

| Operation | Csr (ms) | DiGraph (ms) | NeuG (ms) | NeuG / Csr | NeuG / DiGraph |
| --- | ---: | ---: | ---: | ---: | ---: |
| BFS | 2.495 | 7.909 | 8.657 | 3.47× | 1.09× |
| DFS | 2.828 | 7.500 | 7.519 | 2.66× | 1.00× |
| Dijkstra | 9.222 | 13.947 | 20.253 | 2.20× | 1.45× |
| Kosaraju SCC | 8.604 | 28.983 | 25.987 | 3.02× | 0.90× |
| Immediate dominators | 88.699 | 99.385 | 102.053 | 1.15× | 1.03× |
| PageRank (10 iterations) | 17.927 | 30.230 | 32.160 | 1.79× | 1.06× |
| Neighbor scan | 1.213 | 2.294 | 2.379 | 1.96× | 1.04× |
| Weighted scan | 1.612 | 2.414 | 6.865 | 4.26× | 2.84× |
