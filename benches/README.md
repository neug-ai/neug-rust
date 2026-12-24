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
those changes. Match the runtime library to the build headers.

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
  has one warmup. Later operations in the same read can reuse predicate masks.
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

Apple M4 Pro, macOS 27.3 arm64, Rust 1.89.0, petgraph 0.8.3 and
[NeuG `307c619a`](https://github.com/alibaba/neug/commit/307c619a585f02d1e52b98f621d068937c61b770)
Lite Release. Warm serial reads. Each time is the median of five process
medians with six samples per backend per process. Ratios divide unrounded
NeuG time by the corresponding native time. A ratio below 1 means NeuG
finished sooner. The measurements exclude concurrent writes and cold starts.

### Small · 30,000 vertices · 299,848 edges

| Operation | Csr (ms) | DiGraph (ms) | NeuG (ms) | NeuG / Csr | NeuG / DiGraph |
| --- | ---: | ---: | ---: | ---: | ---: |
| BFS | 0.593 | 1.735 | 2.953 | 4.98× | 1.70× |
| DFS | 0.987 | 2.186 | 2.610 | 2.64× | 1.19× |
| Dijkstra | 5.314 | 7.231 | 8.416 | 1.58× | 1.16× |
| Kosaraju SCC | 2.010 | 7.125 | 5.558 | 2.76× | 0.78× |
| Immediate dominators | 17.093 | 19.634 | 22.015 | 1.29× | 1.12× |
| PageRank (10 iterations) | 2.381 | 3.511 | 15.669 | 6.58× | 4.46× |
| Neighbor scan | 0.260 | 0.178 | 1.285 | 4.95× | 7.23× |
| Weighted scan | 0.134 | 0.207 | 1.209 | 9.04× | 5.84× |

### Large · 120,000 vertices · 1,199,863 edges

| Operation | Csr (ms) | DiGraph (ms) | NeuG (ms) | NeuG / Csr | NeuG / DiGraph |
| --- | ---: | ---: | ---: | ---: | ---: |
| BFS | 3.350 | 14.015 | 21.175 | 6.32× | 1.51× |
| DFS | 4.620 | 13.230 | 13.852 | 3.00× | 1.05× |
| Dijkstra | 26.701 | 39.433 | 44.284 | 1.66× | 1.12× |
| Kosaraju SCC | 8.733 | 61.653 | 24.901 | 2.85× | 0.40× |
| Immediate dominators | 115.590 | 137.676 | 157.798 | 1.37× | 1.15× |
| PageRank (10 iterations) | 10.499 | 15.258 | 63.274 | 6.03× | 4.15× |
| Neighbor scan | 1.026 | 0.720 | 4.974 | 4.85× | 6.91× |
| Weighted scan | 0.533 | 0.817 | 4.807 | 9.03× | 5.88× |

### Higher degree · 30,000 vertices · 1,199,066 edges

| Operation | Csr (ms) | DiGraph (ms) | NeuG (ms) | NeuG / Csr | NeuG / DiGraph |
| --- | ---: | ---: | ---: | ---: | ---: |
| BFS | 2.035 | 11.071 | 10.194 | 5.01× | 0.92× |
| DFS | 2.283 | 6.638 | 7.163 | 3.14× | 1.08× |
| Dijkstra | 9.833 | 17.285 | 17.383 | 1.77× | 1.01× |
| Kosaraju SCC | 4.331 | 43.064 | 13.701 | 3.16× | 0.32× |
| Immediate dominators | 54.293 | 61.998 | 79.469 | 1.46× | 1.28× |
| PageRank (10 iterations) | 7.259 | 21.492 | 38.647 | 5.32× | 1.80× |
| Neighbor scan | 0.436 | 1.452 | 3.223 | 7.39× | 2.22× |
| Weighted scan | 0.397 | 1.705 | 3.065 | 7.72× | 1.80× |

### Vertex and edge filters · 12,000 vertices · 38,556 edges

| Operation | Csr (ms) | DiGraph (ms) | NeuG (ms) | NeuG / Csr | NeuG / DiGraph |
| --- | ---: | ---: | ---: | ---: | ---: |
| BFS | 0.202 | 0.311 | 3.007 | 14.86× | 9.67× |
| DFS | 0.194 | 0.310 | 2.637 | 13.61× | 8.49× |
| Dijkstra | 1.092 | 1.218 | 4.357 | 3.99× | 3.58× |
| Kosaraju SCC | 0.481 | 0.858 | 6.415 | 13.33× | 7.48× |
| Immediate dominators | 3.176 | 3.366 | 9.518 | 3.00× | 2.83× |
| PageRank (10 iterations) | 0.543 | 0.794 | 27.589 | 50.83× | 34.73× |
| Neighbor scan | 0.073 | 0.110 | 2.515 | 34.26× | 22.86× |
| Weighted scan | 0.089 | 0.111 | 2.334 | 26.13× | 21.10× |

### Vertex filter · 12,000 vertices · 64,862 edges

| Operation | Csr (ms) | DiGraph (ms) | NeuG (ms) | NeuG / Csr | NeuG / DiGraph |
| --- | ---: | ---: | ---: | ---: | ---: |
| BFS | 0.204 | 0.317 | 2.941 | 14.42× | 9.26× |
| DFS | 0.233 | 0.429 | 2.475 | 10.64× | 5.76× |
| Dijkstra | 1.569 | 1.695 | 4.496 | 2.87× | 2.65× |
| Kosaraju SCC | 0.579 | 1.243 | 5.999 | 10.36× | 4.83× |
| Immediate dominators | 4.140 | 4.470 | 10.606 | 2.56× | 2.37× |
| PageRank (10 iterations) | 0.667 | 1.120 | 26.046 | 39.07× | 23.26× |
| Neighbor scan | 0.073 | 0.098 | 2.353 | 32.07× | 23.93× |
| Weighted scan | 0.069 | 0.104 | 2.015 | 29.12× | 19.31× |

### Edge filter · 30,000 vertices · 179,804 edges

| Operation | Csr (ms) | DiGraph (ms) | NeuG (ms) | NeuG / Csr | NeuG / DiGraph |
| --- | ---: | ---: | ---: | ---: | ---: |
| BFS | 0.649 | 1.303 | 5.854 | 9.03× | 4.49× |
| DFS | 0.834 | 1.479 | 5.383 | 6.45× | 3.64× |
| Dijkstra | 3.607 | 4.415 | 9.135 | 2.53× | 2.07× |
| Kosaraju SCC | 1.693 | 3.761 | 10.768 | 6.36× | 2.86× |
| Immediate dominators | 12.393 | 14.019 | 24.544 | 1.98× | 1.75× |
| PageRank (10 iterations) | 2.502 | 4.619 | 47.997 | 19.18× | 10.39× |
| Neighbor scan | 0.211 | 0.447 | 4.437 | 20.99× | 9.93× |
| Weighted scan | 0.250 | 0.470 | 3.914 | 15.64× | 8.33× |

### OGBN-MAG subset · 218,871 vertices · 789,960 edges

| Operation | Csr (ms) | DiGraph (ms) | NeuG (ms) | NeuG / Csr | NeuG / DiGraph |
| --- | ---: | ---: | ---: | ---: | ---: |
| BFS | 2.556 | 7.530 | 12.162 | 4.76× | 1.62× |
| DFS | 2.924 | 8.049 | 14.968 | 5.12× | 1.86× |
| Dijkstra | 9.507 | 13.946 | 26.035 | 2.74× | 1.87× |
| Kosaraju SCC | 8.864 | 31.112 | 42.029 | 4.74× | 1.35× |
| Immediate dominators | 88.567 | 98.525 | 113.816 | 1.29× | 1.16× |
| PageRank (10 iterations) | 17.949 | 30.456 | 102.978 | 5.74× | 3.38× |
| Neighbor scan | 1.230 | 2.303 | 8.604 | 7.00× | 3.74× |
| Weighted scan | 1.639 | 2.428 | 8.056 | 4.92× | 3.32× |
