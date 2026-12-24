# petgraph algorithm benchmarks

## Projected reads vs. petgraph Csr

Use a local NeuG Lite build with the public graph read API (tested with
`alibaba/neug@c5205bbd`). See [local SDK setup](../README.md#use-a-local-sdk)
for the runtime library path. This benchmark runs entirely in Rust against
the public C API and does not require the older `csr-perf` executable.

```sh
export NEUG_BUILD_DIR=/path/to/neug/build
# Optional fifth case, containing author_writes_paper.csv
export OGBN_MAG_DIR="$HOME/.neug/datasets/ogbn_mag_small"
cargo bench --locked --no-default-features --features petgraph --bench projected_csr -- --test
for i in 1 2 3 4 5; do
  CSR_ROUNDS=6 cargo bench --locked --no-default-features --features petgraph --bench projected_csr > "run-$i.jsonl"
  CSR_ROUNDS=6 CSR_PREFIX_SWEEP=1 cargo bench --locked --no-default-features --features petgraph --bench projected_csr > "prefix-$i.jsonl"
done
```

Omit `OGBN_MAG_DIR` to run just the synthetic cases. MAG uses the author–paper
relations in both directions with unit weights, separate author and paper IDs
and a maximum-degree start node. The synthetic cases use a deterministic mix
of cycles, local and global edges and start at node zero. Both backends take
the minimum cost per ordered pair before import because Csr requires unique
neighbors. The filtered case keeps every tenth node and edges of cost ≤ 4.

Each JSON line reports setup, graph statistics, a pair of timing arrays in
milliseconds or successful verification. Each pair has one untimed warmup,
then alternates execution order. Graph contents and algorithm outputs are
checked outside timing. Use the median of the per-process medians per backend.

- **Algorithms** reuse a built `Csr<(), f64>` or one active `GraphView`.
  Kosaraju uses an additional transposed Csr for incoming edges. PageRank
  uses the same sparse push kernel on both sides for ten iterations including
  degree initialization. The other five algorithms use petgraph directly.
- **Diagnostics** include BFS with identical dense marks and queue, a neighbor
  checksum and a weighted edge checksum. Normal petgraph traversal uses each
  backend's own visit map and node ID type.
- **Single calls** (`Once*` and `prefix-*`) start with an open read-only DB.
  The Csr path reads the full projection, builds and drops a fresh forward
  Csr on each call. BFS uses unweighted neighbor spans. Dijkstra reads costs.
  Direct traversal opens and closes one graph read. Both paths know the graph
  sizes and use a single label with checked, predictable ID layout. Arbitrary
  labels and parallel edges may require extra mapping or deduplication.
- **Setup** includes separate measurements of an empty weighted read,
  building from sorted triples, constructing the transpose from triples,
  and exporting a weighted forward Csr including the read and construction.
  These timings overlap and should not be added together.

### Sample results before the visit map and weighted span changes

Apple M4 Pro, macOS 27.3 arm64, Rust 1.89.0, petgraph 0.8.3, NeuG Lite
Release, five processes with six timed pairs each. Times in ms for 120,000
nodes and 1,199,863 directed edges, all reachable, warm serial reads.

| Workload | Csr | GraphView | GraphView / Csr |
| --- | ---: | ---: | ---: |
| BFS | 3.05 | 38.81 | 12.71× |
| DFS | 4.44 | 37.57 | 8.46× |
| Dijkstra | 27.17 | 86.45 | 3.18× |
| Kosaraju SCC | 8.78 | 78.76 | 8.97× |
| Immediate dominators | 114.17 | 220.40 | 1.93× |
| Sparse PageRank, 10 iterations | 10.47 | 154.01 | 14.71× |
| Single call, BFS first 100 | 14.11 | 0.129 | 0.009× |
| Single call, full BFS | 16.98 | 39.71 | 2.34× |
| Single call, Dijkstra | 58.29 | 85.21 | 1.46× |

In the separate BFS prefix sweep, single-call times were close at 42,000
expanded nodes (15.83 vs 15.94 ms). The crossover depends on graph shape,
projection predicates, access order, machine and whether a Csr can be reused.

### Bitmap visits and weighted spans

Repeat the same protocol with the graph-read SDK at `c5205bbd` to exercise
bitmap visits with scalar weight reads. Rebuild against `069b576f` for both
optimizations. Match the runtime library to each set of headers. For extra
BFS samples between 60,000 and 90,000 expanded nodes, run the prefix command
with `CSR_PREFIX_SWEEP=detail` instead of `1`.

On the same machine and 120,000-node input, the new rounds measured the
following medians (ms). The Csr column is the control from the final run.

| Workload | Before | Bitmap only | Bitmap + spans | Csr |
| --- | ---: | ---: | ---: | ---: |
| BFS | 38.81 | 26.92 | 27.37 | 3.25 |
| DFS | 37.57 | 20.68 | 20.85 | 4.41 |
| Dijkstra | 86.45 | 68.76 | 47.18 | 26.92 |
| Kosaraju SCC | 78.76 | 39.25 | 39.74 | 8.70 |
| Immediate dominators | 220.40 | 183.25 | 180.97 | 116.79 |
| Sparse PageRank, 10 iterations | 154.01 | 154.15 | 154.07 | 10.63 |
| Weighted checksum | 28.05 | 28.34 | 12.54 | 0.40 |
| Single call, full BFS | 39.71 | 27.22 | 28.12 | 17.44 |
| Single call, Dijkstra | 85.21 | 69.62 | 49.46 | 41.77 |

The weighted span path also sped up exporting the forward weighted Csr,
from 31.40 to 14.52 ms. These fixtures use a single inline INT64 property.
Detached column reads still resolve one weight at a time. Sparse PageRank
uses neither a visit map nor edge weights and showed little change.

For a single BFS starting at node 0, expanding 72,000 nodes took 16.06 ms
with a fresh Csr and 16.11 ms directly, with 15 wins per backend over 30
pairs. At 68,000 nodes the direct path won 21 pairs and at 76,000 it won
eight. This crossover is specific to this synthetic input and machine.

### Repeated scans of filtered projections

Set `CSR_FILTER_BENCH=1` and leave `CSR_PREFIX_SWEEP` unset to isolate
predicate caching. Run with the same Rust executable against both compatible
graph-read SDKs, changing only the runtime library search path.

```sh
CSR_FILTER_BENCH=1 CSR_ROUNDS=6 cargo bench --locked --no-default-features --features petgraph --bench projected_csr
```

The combined and vertex-only cases use the same 120,000-node input. The
edge-only and unfiltered control use the 30,000-node input with degree ten.
The vertex predicate retains every tenth node and the edge predicate retains
costs up to four. Every projection is checked against the expected IDs and
weighted edges before timing.

`OncePageRank10` starts a fresh graph read for every sample, including the
first evaluation of all predicates. Its native comparator exports an unweighted
Csr before running the identical sparse kernel. `PageRank10` reuses the read
from the other algorithm trials, so repeated scans can hit the cache. The same
distinction applies to `OnceBFS` vs `BFS` and `OnceDijkstra` vs `Dijkstra`.

### Complete rows and node ranges

Compare `fe5789b` with NeuG `86424639` against the updated Rust crate with
NeuG `0818601d`. Build each executable with its matching SDK. The algorithm
and fixture code is identical. Alternate version order across five processes
per version, using six timed pairs per workload as above. These are medians
in ms for 120,000 nodes and 1,199,863 directed edges on the M4 Pro. The
native control was measured with each version, including the cost of export
and construction only in the single-call rows.

| Workload | Earlier view | Earlier Csr | Updated view | Updated Csr | Updated view / Csr |
| --- | ---: | ---: | ---: | ---: | ---: |
| BFS | 31.81 | 3.62 | 21.24 | 3.49 | 6.08× |
| DFS | 23.92 | 4.76 | 15.33 | 4.62 | 3.32× |
| Dijkstra | 61.24 | 30.83 | 47.31 | 30.43 | 1.55× |
| Kosaraju SCC | 47.10 | 9.48 | 28.22 | 9.58 | 2.95× |
| Immediate dominators | 218.59 | 153.54 | 186.33 | 148.46 | 1.26× |
| Sparse PageRank, 10 iterations | 172.42 | 11.32 | 71.01 | 11.57 | 6.13× |

All six algorithms took less time on the unfiltered view in all five pairs
of processes. The single-call BFS took 0.097 ms for the first 100 nodes
and 23.23 ms for the full traversal, versus 6.80 ms and 10.74 ms for building
and traversing a new Csr. Export also benefits from the new row API.

The complete-row path still checks edge and endpoint visibility. Rows with
edge or adjacent-node predicates use the cursor. In the combined filtered
case (12,000 nodes and 38,556 edges), median BFS rose from 5.12 to 5.44 ms
and Dijkstra from 5.94 to 7.60 ms in this run. A second five-process run
using `CSR_FILTER_BENCH=1` on the same projection measured BFS at 4.40 vs
3.79 ms and Dijkstra at 5.64 vs 5.59 ms. Across both runs, filtered
PageRank was slower in eight of ten process pairs (median 35.15 vs 37.72
ms). The gains on unfiltered graphs do not generalize to filtered rows.

### Shared vertex predicates on filtered projections

[NeuG #1333](https://github.com/alibaba/neug/pull/1333) subsequently
unified the vertex predicate cache used by node scans, row roots and
neighbors. The following measurements keep the Rust executable at
`83f0f41` and compare two compatible C libraries. Run the filter benchmark
above with six timed pairs per process. The experiment rotated all six
orders of the two versions below and a third baseline (Rust `fe5789b`
with NeuG `86424639`). Times are medians of six process medians in ms
on the same M4 Pro, using the combined projection.

| Workload | NeuG `0818601d` | NeuG `490895bb` |
| --- | ---: | ---: |
| BFS | 4.17 | 3.50 |
| DFS | 3.55 | 3.07 |
| Dijkstra | 5.41 | 4.66 |
| Kosaraju SCC | 8.08 | 6.91 |
| Immediate dominators | 11.74 | 10.15 |
| Sparse PageRank, 10 iterations | 33.54 | 28.26 |
| Single call, full BFS | 5.36 | 5.02 |
| Single call, Dijkstra | 6.49 | 6.57 |

The cache belongs to a single read. Short requests can pay for mask pages
without enough reuse to recover their cost. The timing differences are
specific to this workload and machine.

## Earlier DiGraph benchmark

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
