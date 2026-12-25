// Copyright 2026 Alibaba Group Holding Limited.
// SPDX-License-Identifier: Apache-2.0

use std::{env, error::Error, io, path::Path, process::Command};

type Result<T> = std::result::Result<T, Box<dyn Error>>;
type Times = [f64; 3];

const METRICS: [(&str, &str); 3] = [
    ("bfs_ms", "BFS"),
    ("dijkstra_ms", "Dijkstra"),
    ("scc_ms", "Kosaraju SCC"),
];

struct Workload {
    view: &'static str,
    vertices: usize,
    edges: usize,
}

struct Sample {
    times: Times,
    checks: [(u64, u64); 3],
}

fn run(command: &mut Command) -> Result<String> {
    let output = command.env("GLOG_minloglevel", "3").output()?;
    if !output.status.success() {
        return Err(io::Error::other(format!(
            "{command:?} exited with {}\n{}{}",
            output.status,
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr),
        ))
        .into());
    }
    Ok(String::from_utf8(output.stdout)?)
}

fn field<'a>(output: &'a str, name: &str) -> Result<&'a str> {
    output
        .split_whitespace()
        .filter_map(|part| part.split_once('='))
        .find_map(|(key, value)| (key == name).then_some(value))
        .ok_or_else(|| io::Error::other(format!("Missing {name} in CSR benchmark output")).into())
}

fn parse_sample(output: &str) -> Result<Sample> {
    let mut sample = Sample {
        times: [0.0; 3],
        checks: [(0, 0); 3],
    };
    for (index, (metric, _)) in METRICS.iter().enumerate() {
        let time: f64 = field(output, metric)?.parse()?;
        if !time.is_finite() || time < 0.0 {
            return Err(io::Error::other(format!("Invalid timing for {metric}: {time}")).into());
        }
        sample.times[index] = time;
        let check = field(output, &format!("check_{metric}"))?;
        let (count, checksum) = check
            .split_once(':')
            .ok_or_else(|| io::Error::other(format!("Invalid checksum for {metric}: {check}")))?;
        sample.checks[index] = (count.parse()?, checksum.parse()?);
    }
    Ok(sample)
}

fn compare(
    worker: &Path,
    fixture: &Path,
    size: usize,
    workload: &Workload,
    repetitions: usize,
    trials: &str,
) -> Result<()> {
    let size = size.to_string();
    let mut baseline = Vec::with_capacity(repetitions);
    let mut csr = Vec::with_capacity(repetitions);
    let mut reference = None;
    let mut petgraph = Command::new(worker);
    petgraph.args(["pure-u32", &size, workload.view, trials]);
    let mut neug = Command::new(worker);
    neug.arg("csr").arg(fixture).args([workload.view, trials]);
    for repetition in 0..repetitions {
        // Alternate the first backend to avoid assigning all warm-up effects to one backend.
        let (native_output, csr_output) = if repetition % 2 == 0 {
            (run(&mut petgraph)?, run(&mut neug)?)
        } else {
            let csr_output = run(&mut neug)?;
            (run(&mut petgraph)?, csr_output)
        };
        let nodes: usize = field(&native_output, "nodes")?.parse()?;
        let edges: usize = field(&native_output, "edges")?.parse()?;
        if (nodes, edges) != (workload.vertices, workload.edges) {
            return Err(io::Error::other(format!(
                "Wrong {size} {} graph: got {nodes} vertices and {edges} edges",
                workload.view,
            ))
            .into());
        }
        let native = parse_sample(&native_output)?;
        let engine = parse_sample(&csr_output)?;
        if native.checks != engine.checks
            || native.checks != *reference.get_or_insert(native.checks)
        {
            return Err(io::Error::other(format!(
                "Algorithm results differ for {size} {}: petgraph {:?}, CSR {:?}",
                workload.view, native.checks, engine.checks,
            ))
            .into());
        }
        baseline.push(native.times);
        csr.push(engine.times);
    }

    for (index, (_, algorithm)) in METRICS.iter().enumerate() {
        baseline.sort_by(|a, b| a[index].total_cmp(&b[index]));
        csr.sort_by(|a, b| a[index].total_cmp(&b[index]));
        let middle = repetitions / 2;
        println!(
            "| {} | {} | {} | {algorithm} | {:.3} | {:.3} |",
            workload.vertices,
            workload.edges,
            workload.view,
            baseline[middle][index],
            csr[middle][index],
        );
    }
    Ok(())
}

fn main() -> Result<()> {
    let args: Vec<_> = env::args().skip(1).collect();
    if args.iter().any(|arg| arg == "--help") {
        println!("Run both graph backends with cargo bench --bench petgraph.");
        println!("Set NEUG_CSR_BENCHMARK to the native csr-perf executable.");
        return Ok(());
    }
    // Cargo invokes a harness-free benchmark with --bench for measurement.
    let smoke = args.iter().any(|arg| arg == "--test");
    if !smoke && !args.iter().any(|arg| arg == "--bench") {
        return Ok(());
    }
    let worker = env::var_os("NEUG_CSR_BENCHMARK").ok_or_else(|| {
        io::Error::other(
            "Set NEUG_CSR_BENCHMARK to the native csr-perf executable. See benches/README.md.",
        )
    })?;
    let worker = Path::new(&worker).canonicalize()?;
    let datasets = tempfile::tempdir()?;
    let (repetitions, trials) = if smoke { (1, "1") } else { (7, "3") };

    println!("| Vertices | Edges | Workload | Algorithm | Native petgraph (ms) | NeuG CSR (ms) |");
    println!("| ---: | ---: | --- | --- | ---: | ---: |");
    for (size, cases) in [
        (
            30_000,
            &[Workload {
                view: "full",
                vertices: 30_000,
                edges: 300_000,
            }][..],
        ),
        (
            120_000,
            &[
                Workload {
                    view: "full",
                    vertices: 120_000,
                    edges: 1_200_000,
                },
                Workload {
                    view: "filtered",
                    vertices: 12_000,
                    edges: 38_558,
                },
            ],
        ),
    ] {
        let fixture = datasets.path().join(size.to_string());
        let manifest = run(Command::new(&worker)
            .arg("prepare")
            .arg(size.to_string())
            .arg(&fixture))?;
        for workload in cases {
            let vertices: usize = field(&manifest, &format!("{}_nodes", workload.view))?.parse()?;
            let edges: usize = field(&manifest, &format!("{}_edges", workload.view))?.parse()?;
            if (vertices, edges) != (workload.vertices, workload.edges) {
                return Err(io::Error::other(format!(
                    "Unexpected NeuG graph size for {size} {}",
                    workload.view
                ))
                .into());
            }
            compare(&worker, &fixture, size, workload, repetitions, trials)?;
        }
    }
    Ok(())
}
