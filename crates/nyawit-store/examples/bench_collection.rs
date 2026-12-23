//! Benchmark membuka collection besar: 10.000 dan 50.000 request.
//!
//! Menghasilkan collection `OpenCollection` YAML sintetis (100 request per
//! folder) di direktori sementara, lalu mengukur tiga jalur baca yang
//! dipakai aplikasi:
//!
//! - `read_shallow`: buka lazy — manifest, environment, stub root, dan
//!   stub folder tingkat pertama saja.
//! - `index_metadata`: indeks pencarian — metadata ringan semua request
//!   tanpa parse penuh.
//! - `read`: baca penuh — seluruh pohon request ter-parse.
//!
//! Setiap tahap melaporkan waktu dan RSS proses (dari
//! `/proc/self/status` di Linux) sebelum dan sesudah, supaya baseline
//! memori dan biaya tiap tahap terlihat terpisah. Hasil acuan dan cara
//! membaca angkanya ada di `docs/BENCHMARK.md`.
//!
//! Jalankan:
//!   cargo run --release -p nyawit-store --example `bench_collection`
//!   cargo run --release -p nyawit-store --example `bench_collection` -- 10000 50000

use std::path::{Path, PathBuf};
use std::time::Instant;

use nyawit_store::collection_folder;

const PER_FOLDER: usize = 100;

fn rss_kib() -> Option<u64> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    status
        .lines()
        .find(|line| line.starts_with("VmRSS:"))
        .and_then(|line| line.split_whitespace().nth(1))
        .and_then(|value| value.parse().ok())
}

fn mib(kib: Option<u64>) -> String {
    match kib {
        Some(kib) => format!("{:.1} MiB", kib as f64 / 1024.0),
        None => "n/a".to_owned(),
    }
}

/// Collection sintetis: `count` request GET tersebar `PER_FOLDER` per
/// folder, bentuk YAML sama seperti yang ditulis Bruno/Nyawit API.
fn generate(root: &Path, count: usize) -> std::io::Result<()> {
    std::fs::create_dir_all(root.join("environments"))?;
    std::fs::write(
        root.join("opencollection.yml"),
        "opencollection: 1.0.0\ninfo:\n  name: Benchmark\nbundled: false\nextensions:\n  bruno:\n    ignore:\n    - node_modules\n    - .git\n",
    )?;
    std::fs::write(
        root.join("environments/dev.yml"),
        "name: dev\nvariables:\n  - name: base_url\n    value: https://api.example.test\n",
    )?;
    for index in 0..count {
        let folder = root.join(format!("folder-{:04}", index / PER_FOLDER));
        if index % PER_FOLDER == 0 {
            std::fs::create_dir_all(&folder)?;
            std::fs::write(
                folder.join("folder.yml"),
                format!(
                    "info:\n  name: folder-{:04}\n  type: folder\n  seq: {}\n",
                    index / PER_FOLDER,
                    index / PER_FOLDER + 1
                ),
            )?;
        }
        std::fs::write(
            folder.join(format!("request-{index:05}.yml")),
            format!(
                "info:\n  name: Request {index}\n  type: http\n  seq: {}\nhttp:\n  method: GET\n  url: '{{{{base_url}}}}/items/{index}'\n  headers:\n    - name: Accept\n      value: application/json\n  auth: inherit\nsettings:\n  encodeUrl: true\n  timeout: 0\n  followRedirects: true\n  maxRedirects: 5\n",
                index % PER_FOLDER + 1
            ),
        )?;
    }
    Ok(())
}

fn bench(count: usize) {
    let root: PathBuf =
        std::env::temp_dir().join(format!("nyawit-bench-{count}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let started = Instant::now();
    generate(&root, count).expect("generate benchmark collection");
    println!(
        "\n== {count} request ({} folder) ==\ngenerate: {:?} (tidak dihitung)",
        count.div_ceil(PER_FOLDER),
        started.elapsed()
    );
    println!("RSS baseline proses: {}", mib(rss_kib()));

    let before = rss_kib();
    let started = Instant::now();
    let shallow = collection_folder::read_shallow(&root).expect("read_shallow");
    let shallow_time = started.elapsed();
    let shallow_groups = shallow.unloaded_groups.len();
    drop(shallow);
    println!(
        "read_shallow (buka lazy): {shallow_time:?}, {shallow_groups} folder stub, RSS {} -> {}",
        mib(before),
        mib(rss_kib())
    );

    let before = rss_kib();
    let started = Instant::now();
    let index = collection_folder::index_metadata(&root);
    let index_time = started.elapsed();
    assert_eq!(index.len(), count, "index harus memuat semua request");
    println!(
        "index_metadata (indeks cari): {index_time:?}, {} entri, RSS {} -> {}",
        index.len(),
        mib(before),
        mib(rss_kib())
    );
    drop(index);

    let before = rss_kib();
    let started = Instant::now();
    let outcome = collection_folder::read(&root).expect("read penuh");
    let read_time = started.elapsed();
    let loaded: usize = outcome
        .collections
        .iter()
        .map(|collection| collection.all_requests().len())
        .sum();
    assert_eq!(loaded, count, "baca penuh harus memuat semua request");
    println!(
        "read (baca penuh): {read_time:?}, {loaded} request, RSS {} -> {}",
        mib(before),
        mib(rss_kib())
    );
    drop(outcome);
    println!("RSS sesudah semua dilepas: {}", mib(rss_kib()));

    let _ = std::fs::remove_dir_all(&root);
}

fn main() {
    let counts: Vec<usize> = std::env::args()
        .skip(1)
        .filter_map(|arg| arg.parse().ok())
        .collect();
    let counts = if counts.is_empty() {
        vec![10_000, 50_000]
    } else {
        counts
    };
    for count in counts {
        bench(count);
    }
}
