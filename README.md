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

The published v0.4.0 Lite SDK predates C API functions required by this
checkout. For Linux x86-64, use the [CI SDK snapshot](https://github.com/neug-ai/neug-nodejs/tree/ci-sdk)
from a later core commit. For other targets or unreleased versions, use a
compatible Lite build as described under Development.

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

## Use petgraph

The [petgraph example](examples/petgraph.rs) queries places and weighted roads
from NeuG, loads them into a directed petgraph graph, and uses Dijkstra to find
the cheapest routes from one place. It includes an isolated place so the output
also shows an unreachable destination.

```sh
cargo run --locked --example petgraph
```

The [benchmark guide](benches/README.md) shows how to run the NeuG CSR and
native petgraph comparison with `cargo bench --locked --bench petgraph`.

## Development

Pull requests and pushes to `main` check formatting and types. They also run
the integration tests, examples, and `cargo package` against the
[pinned Linux x86-64 Lite SDK](.github/ci-sdk.json). Run Rust SDK CI from
Actions to repeat those checks manually. The core release workflow also tests
Cargo's automatic download after it uploads the matching Lite SDK.

The [NeuG core repository](https://github.com/alibaba/neug) also tests its
Lite build against a pinned Rust SDK commit.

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

Releases are coordinated by [alibaba/neug](https://github.com/alibaba/neug).
For the next NeuG version, update `Cargo.toml` and `Cargo.lock` to match the
core repository's `NEUG_VERSION`. Update `.github/ci-sdk.json` to pin the
matching prebuilt Lite SDK from core CI. After merging the Rust version PR,
record its commit SHA in `.github/rust-sdk-revision` in the core release PR.

The NeuG release workflow publishes the Lite C SDK first, tests the crate
using the same automatic download as users, publishes `neug` to crates.io,
and verifies the published crate.
