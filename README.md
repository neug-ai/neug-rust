# NeuG for Rust

`neug` provides a synchronous, safe Rust API for the embedded NeuG database.
It links to the prebuilt NeuG Lite C SDK of the same version (C ABI 1) and
requires Rust 1.85 or newer.

The [Rust API guide](https://neug.io/docs/reference/rust_api/) covers SDK setup,
database configuration, transactions, named graph projections, and result types.

## Install

Run `cargo add neug` and `cargo build`. The default `download-lib` feature
downloads the matching Lite C SDK for the target, verifies its SHA-256 and
required files, and caches it in Cargo's build outputs. `cargo run` and
`cargo test` find the downloaded library automatically. The NeuG engine
comes from the prebuilt SDK.

### Use a local SDK

Download the archive and matching SHA-256 file from the
[NeuG release](https://github.com/alibaba/neug/releases) matching the crate version.
Verify the checksum and extract the archive. Set `NEUG_C_API_DIR` to the
extracted directory containing `manifest.json`, `include` and `lib`. A local
SDK takes precedence over the automatic download.

For a source checkout, see [Development](#development) to use a local Lite build.

| Rust target | SDK archive suffix | Runtime library |
| --- | --- | --- |
| `x86_64-unknown-linux-gnu` | `linux-x86_64` | `lib/libneug.so` |
| `aarch64-unknown-linux-gnu` | `linux-arm64` | `lib/libneug.so` |
| `aarch64-apple-darwin` | `osx-arm64` | `lib/libneug.dylib` |
| `x86_64-pc-windows-msvc` | `windows-x86_64` | `bin/neug.dll` |
| `aarch64-pc-windows-msvc` | `windows-arm64` | `bin/neug.dll` |

In a development shell, add the SDK's runtime directory to the platform's
library search path when using a local SDK. To disable network downloads
while keeping cache reuse, set `NEUG_DOWNLOAD_LIB=0` or `CARGO_NET_OFFLINE=true`.
For local-only builds, `default-features = false` also removes the download
dependencies. When distributing an application, deploy the matching library
with it and configure its runtime search path.

**Linux**

```sh
export NEUG_C_API_DIR="/absolute/path/to/extracted-sdk"
export LD_LIBRARY_PATH="$NEUG_C_API_DIR/lib${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
```

**macOS**

```sh
export NEUG_C_API_DIR="/absolute/path/to/extracted-sdk"
export DYLD_LIBRARY_PATH="$NEUG_C_API_DIR/lib${DYLD_LIBRARY_PATH:+:$DYLD_LIBRARY_PATH}"
```

**Windows PowerShell**

```powershell
$env:NEUG_C_API_DIR = "C:\sdk\extracted-sdk"
$env:PATH = "$env:NEUG_C_API_DIR\bin;$env:PATH"
```

### Native extensions

Cargo links the Lite runtime only. The full NeuG runtime stores external
libraries under `extension/v<NeuG version>/<name>/`. This directory is
unnecessary for Rust. Leave `*.neug_extension` files out of your application
package and select the matching Lite C SDK. Lite can use
features compiled into the runtime, but setting
`DatabaseConfig::auto_load_extension` cannot enable external libraries.
For example, `INSTALL parquet` and `LOAD parquet` return
`StatusCode::NOT_SUPPORTED` on Lite.

## Query a database

To use the published crate in an application, run `cargo add neug`.
In a repository checkout, run the
[transaction example](examples/basic.rs)
from the root.

```sh
cargo run --locked --example basic
```

```rust
use neug::{Database, Params, Result};

fn main() -> Result<()> {
    let mut db = Database::temporary()?;
    {
        let mut connection = db.connect()?;
        let mut params = Params::new();
        params.insert("answer", 42_i64);
        let result = connection.query_with("RETURN CAST($answer, 'INT64')", &params)?;
        assert_eq!(result.row(0)?.get::<i64>(0)?, 42);
    }
    db.close()
}
```

- `Database::open` opens a persistent database. Use `open_read_only` with
  an existing checkpoint. A read-write database allows one live connection.
- `Database::open_with_config` and `temporary_with_config` expose the planner,
  threads, storage buffers and durability settings. Use `init_logging`
  to configure process-wide NeuG logging before opening a database.
- `query_with_mode` selects an explicit read, insert, update or schema mode
  and accepts non-finite floating-point parameters. `schema_json` returns
  the schema visible to the connection or active transaction.
- Native handles are thread-confined. A query result owns its native data
  and can outlive the connection and database. Borrowed rows and values
  remain valid while that result lives.
- Use one database at a time for named projection operations.
  Opening another database can replace the catalog used by those operations.
- Use `Option<T>` when reading nullable cells. Signed and unsigned integers
  have separate readers. Use `ValueRef::to_owned` to keep a value after
  dropping the result.
- `QueryResult::from_bytes` decodes a NeuG `QueryResponse` protobuf.
  Results expose Bolt JSON and profiling metrics. `ValueRef::graph_json`
  borrows graph JSON from the result, and `format_date` returns a date string.
- `Connection::transaction` commits on success and attempts rollback on
  callback or commit failure. Call `Database::close` to observe checkpoint
  errors and check `is_closed` to determine whether close can be retried.
- `Connection::project_graph` defines a named Cypher projection. Query it
  with `USE NAMESPACE`.

## Traverse a projection

Graph reads are built into `neug`. Run `cargo add neug` to get started.
The graph API also works with `default-features = false` and a local Lite SDK.
Use `try_nodes`, `try_neighbors` and `try_edges` on the borrowed view to
traverse a named projection. For example, given a `roads` projection and
the internal ID of a starting place from Cypher `id(n)`, collect its neighbors.

```rust
use neug::{Result, graph::Direction::Outgoing};

let neighbors = conn.graph("roads").read(|graph| {
    graph
        .try_neighbors(start, Outgoing)?
        .collect::<Result<Vec<_>>>()
})?;
```

`conn.graph("roads")` borrows the connection. Add `.weight("cost")` for
weighted edges (the default is 1.0) and `.params(&params)` to bind predicate
parameters for this read. Only `.read(...)` opens a snapshot. Keep views
and cursors inside the synchronous callback and return owned results.
The connection is available again after the read returns.

## Use petgraph

Enable the optional `petgraph` feature to run petgraph 0.8 algorithms on
`&GraphView`. Add `petgraph` directly to your application to import the algorithms.

```sh
cargo add neug --features petgraph
cargo add petgraph@0.8.3
```

To run the example and tests from this repository with a local Lite build,
follow [Development](#development) and run these commands.

```sh
cargo run --locked --no-default-features --features petgraph --example petgraph
cargo test --locked --no-default-features --features petgraph -- --test-threads=1
```

The [projection example](examples/petgraph.rs) runs BFS and
Dijkstra in one synchronous read transaction. Use Cypher `id(n)` for the
start node. IDs can be sparse and include the label. The projection in
this example excludes negative costs because Dijkstra requires nonnegative weights.

```rust
use petgraph::{algo::dijkstra, visit::EdgeRef};

let distances = conn.graph("roads").weight("cost").read(|graph| {
    Ok(dijkstra(graph, start, None, |edge| *edge.weight()))
})?;
```

- BFS reads visible neighbor IDs directly from borrowed CSR spans. The
  petgraph visit map allocates bitmap pages lazily for the first ID prefix
  it visits and uses a hash set for other prefixes. No node scan or ID
  remapping is needed.
- With `neug_graph_open_row`, both neighbor and edge iterators can borrow
  an entire visible row in one call, including empty rows. The C API checks
  snapshot visibility before returning a span. When the row needs filtering,
  multiple relations or detached weights, iteration starts with the regular
  cursor. `neug_graph_nodes_next_range` batches consecutive visible IDs
  within one label. Both capabilities are detected from the SDK header at
  build time. The Rust API and callback lifetime stay the same.
- With `neug_graph_open_row`, neighbor iterators reuse complete rows by
  node ID and direction within one callback. Both directions share an
  8 MiB budget for the page table and lazily allocated pages. Each 16-byte
  entry holds a borrowed pointer, a count and a tag. Each page stores one
  layout per direction. When two rows compete for a slot, the longer row
  wins if its layout is compatible. Every miss goes through the native
  visibility check. Partial rows keep their cursor. Edge data stays in NeuG.
- When the loaded SDK exports both `neug_graph_open_neighbor_window` and
  `neug_graph_neighbors_next_window`, a neighbor iterator can read several
  disjoint runs from one native call. NeuG checks visibility and selects
  matching positions in the original CSR. Rust reads only those IDs, without
  materializing a filtered graph. This works for vertex and relationship
  predicates independently of the selected weight. The pair is detected once
  at runtime. If either symbol is unavailable, iteration uses the existing
  span API. Other SDK requirements, including the product version, still apply.
- With a header and library providing `neug_graph_edges_next_span`, the
  crate reads inline numeric weights directly from the same visible CSR
  runs. Detached properties are resolved individually. SDKs without weighted
  spans use the scalar edge cursor. Always run
  with the library matching the build headers. Each yielded edge owns its
  `f64` weight. Pass `None` for unit weights. No second graph is built.
- A petgraph iterator stops on a native error and the enclosing read
  returns that error. Check the read result before using algorithm output.

### Benchmark against native petgraph

Use the [local Lite build](#development). Both native baselines
(`Csr` and `DiGraph`) use the same input as NeuG. The NeuG algorithms visit
the projection directly through `&GraphView`.

```sh
cargo bench --locked --no-default-features --features petgraph --bench petgraph
```

On an Apple M4 Pro, the unfiltered synthetic graph with 30,000 vertices
and 299,848 directed edges gave the following warm traversal times.
NeuG used the default compact row directory within one open read.

| Operation | Csr (ms) | DiGraph (ms) | NeuG (ms) | NeuG / Csr | NeuG / DiGraph |
| --- | ---: | ---: | ---: | ---: | ---: |
| BFS | 0.573 | 1.246 | 1.321 | 2.30× | 1.06× |
| DFS | 0.875 | 1.817 | 1.633 | 1.87× | 0.90× |
| Dijkstra | 5.120 | 6.746 | 7.142 | 1.39× | 1.06× |
| PageRank (10 iterations) | 2.365 | 3.489 | 4.324 | 1.83× | 1.24× |

Times are medians of five process medians with six samples per backend.
The [full benchmark results](benches/README.md#local-results) cover seven
inputs, six algorithms and two scans. On filtered inputs the native graphs
are prefiltered, while NeuG traverses the projection directly.

## Development

The [CI workflow](.github/workflows/ci.yml) tests two pinned Lite SDKs,
one with contiguous spans and one with neighbor windows. Each job checks
which path the loaded library selects, tests direct traversal with the
default configuration and runs the petgraph tests and example separately.
The release workflow tests Cargo's automatic download after it uploads
the matching Lite SDK.

The [NeuG core repository](https://github.com/alibaba/neug) also tests its
Lite build against the Rust SDK main branch.

This checkout requires the graph cursors added in
[NeuG #1329](https://github.com/alibaba/neug/pull/1329). The 0.4.1 Lite SDK
predates them. For weighted spans, complete rows and node ranges, use a
build that includes [NeuG #1333](https://github.com/alibaba/neug/pull/1333).

To test against an existing Lite build, set `NEUG_BUILD_DIR` to its CMake
build directory, leave `NEUG_C_API_DIR` unset, and add the directory containing
its shared library to the runtime library search path.

```sh
cargo test --locked -- --test-threads=1
```

The crate includes private, pregenerated FFI declarations. To regenerate
them, check out NeuG core next to this repository and use bindgen-cli 0.72.1,
libclang, and rustfmt.

```sh
bindgen ../neug/include/neug/c/neug.h \
  --allowlist-function 'neug_.*' --allowlist-type 'neug_.*' \
  --allowlist-var 'NEUG_.*' --no-prepend-enum-name --with-derive-default \
  --rust-target 1.85 --rust-edition 2024 \
  --raw-line '// Copyright 2026 Alibaba Group Holding Limited.' \
  --raw-line '// SPDX-License-Identifier: Apache-2.0' \
  --output src/sys.rs \
  -- -x c --target=aarch64-apple-darwin -ffreestanding
```

## Release

The core release workflow invokes [the Rust release workflow](.github/workflows/release.yml)
after it uploads the matching Lite SDK. The workflow sets the crate version from
the core release tag, tests Cargo's automatic SDK download, and publishes the
verified crate to crates.io. A retry checks the published archive's SHA-256
against the locally verified crate before treating the version as published.
