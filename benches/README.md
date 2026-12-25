# NeuG graph reads vs. native petgraph

`cargo bench` runs the same traversal on petgraph's native `Csr<(), f64>`,
`DiGraph<(), f64>` and NeuG's borrowed `&GraphView`. The two native graphs
are built from the input edge list. The NeuG path reads CSR spans directly
in one synchronous transaction. Algorithms allocate their own state, such
as the BFS queue, visit map and Dijkstra distance map.

## Run locally

Use a [local Lite build](../README.md#use-petgraph) with the graph-read API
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
  traversal separately, open a new `read_graph` callback per sample.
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

These measurements predate the compact row directory. They used the
earlier paged cache. Run the command above to measure the current build.

Apple M4 Pro, macOS 27.3 arm64, Rust 1.89.0, petgraph 0.8.3 and
NeuG Lite Release `326b8bd4` with reusable rows. Warm serial
reads. Each time is the median of five process medians with six samples
per backend per process. Ratios divide unrounded NeuG time by the
corresponding native time. A ratio below 1 means NeuG finished sooner.
These runs exclude concurrent writes and cold starts.

For the large input, a separate diagnostic timed a new `read_graph` per
sample on the same open database, including callback setup and teardown.
The median of three process medians with eleven samples each was 16.896 ms
for BFS and 19.388 ms for ten PageRank iterations. The first pass validates
rows. Subsequent passes in a callback can reuse complete rows, which helps
iterative workloads more than a single traversal. Filtered rows requiring
multiple spans still use the cursor.

### Small · 30,000 vertices · 299,848 edges

| Operation | Csr (ms) | DiGraph (ms) | NeuG (ms) | NeuG / Csr | NeuG / DiGraph |
| --- | ---: | ---: | ---: | ---: | ---: |
| BFS | 0.565 | 1.419 | 1.371 | 2.43× | 0.97× |
| DFS | 0.958 | 2.131 | 1.721 | 1.80× | 0.81× |
| Dijkstra | 5.363 | 6.951 | 7.590 | 1.42× | 1.09× |
| Kosaraju SCC | 2.010 | 6.107 | 3.311 | 1.65× | 0.54× |
| Immediate dominators | 17.449 | 19.606 | 20.095 | 1.15× | 1.02× |
| PageRank (10 iterations) | 2.401 | 3.493 | 3.883 | 1.62× | 1.11× |
| Neighbor scan | 0.255 | 0.173 | 0.227 | 0.89× | 1.31× |
| Weighted scan | 0.137 | 0.205 | 1.225 | 8.96× | 5.97× |

### Large · 120,000 vertices · 1,199,863 edges

| Operation | Csr (ms) | DiGraph (ms) | NeuG (ms) | NeuG / Csr | NeuG / DiGraph |
| --- | ---: | ---: | ---: | ---: | ---: |
| BFS | 3.426 | 14.254 | 12.491 | 3.65× | 0.88× |
| DFS | 4.541 | 13.294 | 10.530 | 2.32× | 0.79× |
| Dijkstra | 26.119 | 38.203 | 37.846 | 1.45× | 0.99× |
| Kosaraju SCC | 8.732 | 64.531 | 16.247 | 1.86× | 0.25× |
| Immediate dominators | 117.412 | 136.591 | 147.947 | 1.26× | 1.08× |
| PageRank (10 iterations) | 10.470 | 15.382 | 16.441 | 1.57× | 1.07× |
| Neighbor scan | 1.025 | 0.712 | 0.956 | 0.93× | 1.34× |
| Weighted scan | 0.535 | 0.819 | 4.884 | 9.13× | 5.96× |

### Higher degree · 30,000 vertices · 1,199,066 edges

| Operation | Csr (ms) | DiGraph (ms) | NeuG (ms) | NeuG / Csr | NeuG / DiGraph |
| --- | ---: | ---: | ---: | ---: | ---: |
| BFS | 2.014 | 10.931 | 6.363 | 3.16× | 0.58× |
| DFS | 2.237 | 6.668 | 4.404 | 1.97× | 0.66× |
| Dijkstra | 9.913 | 17.432 | 16.531 | 1.67× | 0.95× |
| Kosaraju SCC | 4.270 | 44.481 | 7.339 | 1.72× | 0.16× |
| Immediate dominators | 53.339 | 60.357 | 66.168 | 1.24× | 1.10× |
| PageRank (10 iterations) | 7.319 | 21.418 | 11.407 | 1.56× | 0.53× |
| Neighbor scan | 0.438 | 1.452 | 0.808 | 1.84× | 0.56× |
| Weighted scan | 0.407 | 1.710 | 3.117 | 7.65× | 1.82× |

### Vertex and edge filters · 12,000 vertices · 38,556 edges

| Operation | Csr (ms) | DiGraph (ms) | NeuG (ms) | NeuG / Csr | NeuG / DiGraph |
| --- | ---: | ---: | ---: | ---: | ---: |
| BFS | 0.198 | 0.337 | 3.454 | 17.42× | 10.24× |
| DFS | 0.195 | 0.312 | 2.817 | 14.47× | 9.03× |
| Dijkstra | 1.102 | 1.276 | 4.634 | 4.20× | 3.63× |
| Kosaraju SCC | 0.475 | 0.898 | 6.785 | 14.28× | 7.56× |
| Immediate dominators | 3.222 | 3.371 | 10.269 | 3.19× | 3.05× |
| PageRank (10 iterations) | 0.527 | 0.775 | 28.726 | 54.51× | 37.07× |
| Neighbor scan | 0.074 | 0.111 | 2.415 | 32.82× | 21.85× |
| Weighted scan | 0.088 | 0.109 | 2.638 | 29.85× | 24.11× |

### Vertex filter · 12,000 vertices · 64,862 edges

| Operation | Csr (ms) | DiGraph (ms) | NeuG (ms) | NeuG / Csr | NeuG / DiGraph |
| --- | ---: | ---: | ---: | ---: | ---: |
| BFS | 0.197 | 0.315 | 3.001 | 15.26× | 9.52× |
| DFS | 0.233 | 0.418 | 2.372 | 10.17× | 5.67× |
| Dijkstra | 1.645 | 1.801 | 4.521 | 2.75× | 2.51× |
| Kosaraju SCC | 0.601 | 1.254 | 6.455 | 10.75× | 5.15× |
| Immediate dominators | 4.175 | 4.579 | 10.574 | 2.53× | 2.31× |
| PageRank (10 iterations) | 0.636 | 1.043 | 26.979 | 42.41× | 25.86× |
| Neighbor scan | 0.073 | 0.098 | 2.214 | 30.47× | 22.63× |
| Weighted scan | 0.069 | 0.104 | 2.000 | 29.12× | 19.21× |

### Edge filter · 30,000 vertices · 179,804 edges

| Operation | Csr (ms) | DiGraph (ms) | NeuG (ms) | NeuG / Csr | NeuG / DiGraph |
| --- | ---: | ---: | ---: | ---: | ---: |
| BFS | 0.648 | 1.217 | 5.630 | 8.69× | 4.63× |
| DFS | 0.796 | 1.571 | 5.456 | 6.85× | 3.47× |
| Dijkstra | 3.611 | 4.503 | 8.860 | 2.45× | 1.97× |
| Kosaraju SCC | 1.747 | 3.955 | 11.037 | 6.32× | 2.79× |
| Immediate dominators | 12.561 | 14.329 | 24.824 | 1.98× | 1.73× |
| PageRank (10 iterations) | 2.533 | 4.647 | 48.779 | 19.26× | 10.50× |
| Neighbor scan | 0.208 | 0.448 | 4.205 | 20.23× | 9.38× |
| Weighted scan | 0.248 | 0.470 | 3.952 | 15.90× | 8.40× |

### OGBN-MAG subset · 218,871 vertices · 789,960 edges

| Operation | Csr (ms) | DiGraph (ms) | NeuG (ms) | NeuG / Csr | NeuG / DiGraph |
| --- | ---: | ---: | ---: | ---: | ---: |
| BFS | 2.618 | 7.950 | 8.761 | 3.35× | 1.10× |
| DFS | 2.867 | 7.662 | 7.451 | 2.60× | 0.97× |
| Dijkstra | 10.097 | 14.603 | 20.657 | 2.05× | 1.41× |
| Kosaraju SCC | 8.788 | 29.284 | 25.279 | 2.88× | 0.86× |
| Immediate dominators | 90.809 | 100.421 | 103.812 | 1.14× | 1.03× |
| PageRank (10 iterations) | 18.048 | 29.924 | 27.466 | 1.52× | 0.92× |
| Neighbor scan | 1.217 | 2.299 | 1.930 | 1.59× | 0.84× |
| Weighted scan | 1.614 | 2.439 | 7.810 | 4.84× | 3.20× |
