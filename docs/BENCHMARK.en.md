# Large-collection benchmark (10,000 and 50,000 requests)

This document records the baseline for opening a large collection, so
performance and memory regressions show up in later changes. It is a
baseline, not a performance budget — a formal budget is deferred by
decision of the project owner.

## How to run it

```sh
cargo run --release -p nyawit-store --example bench_collection
# or specific sizes:
cargo run --release -p nyawit-store --example bench_collection -- 10000 50000
```

The benchmark generates a synthetic OpenCollection YAML collection in a
temporary directory (100 GET requests per folder, one environment),
then measures the three read paths the app uses:

- `read_shallow` — lazy open: the manifest, environments, root request
  stubs, and first-level folder stubs. This is the cost of opening the
  collection in the sidebar; folder contents are read level by level
  as folders are opened.
- `index_metadata` — the search index: light metadata (name, method,
  URL) for every request, without a full parse.
- `read` — full read: the whole request tree parsed, as in
  import/export and the runner.

Each stage reports wall time and process RSS (`/proc/self/status`,
Linux) before and after the stage, so the process memory baseline and
each stage's cost stay separate. File generation time is not counted.
The request count from each stage is verified against what was
generated; the benchmark fails hard if they differ.

## Reference results

Measured 2026-12-23 on the shared development VM (x86_64, 4 visible
vCPUs, CPU shared with many other plan workers — the times are
therefore slower than on an idle machine; use them for relative
comparison between stages and sizes, not as a speed promise).
`--release` build.

Process RSS baseline before any stage: 2.4 MiB. The VM was heavily
loaded during measurement (the benchmark's own release build took 37
minutes because the CPU was shared with many plan workers), so the
times below are far slower than on an idle machine — what matters is
the comparison between stages and sizes, and the RSS.

| Requests | Stage | Time | RSS before → after |
| ---: | --- | ---: | --- |
| 10,000 | `read_shallow` (lazy open, 100 folder stubs) | 79 ms | 2.4 → 3.2 MiB |
| 10,000 | `index_metadata` (search index, 10,000 entries) | 2.13 s | 3.2 → 6.5 MiB |
| 10,000 | `read` (full read, 10,000 requests) | 5.18 s | 5.3 → 54.8 MiB |
| 50,000 | `read_shallow` (lazy open, 500 folder stubs) | 493 ms | 54.8 → 54.8 MiB |
| 50,000 | `index_metadata` (search index, 50,000 entries) | 12.69 s | 54.8 → 61.2 MiB |
| 50,000 | `read` (full read, 50,000 requests) | 43.10 s | 61.2 → 262.3 MiB |

RSS after all results are released stays at the last stage's peak
(54.8 MiB after 10,000, 262.3 MiB after 50,000): the process allocator
holds on to pages it has used, so the next size's baseline starts from
the previous peak. Each stage's request count was verified equal to
what was generated (10,000 and 50,000); the benchmark fails hard if
not.

## Reading the numbers

- Lazy open (`read_shallow`) does not read folder contents, so its
  cost barely grows from 10,000 to 50,000 requests — only the number
  of first-level folder stubs grows.
- The search index reads each file's light metadata; its cost is
  linear in the request count and far below a full read.
- A full read parses all the YAML; it is the most expensive path in
  time and memory, and is only used when the whole tree is genuinely
  needed.
- RSS after a stage is released shows the memory the allocator
  returned to the process (not necessarily to the operating system).

## Limits

- The synthetic collection is uniform (small GET requests, no
  body/script/example). A real collection with large bodies, scripts,
  and examples costs more on a full read; lazy open and the index are
  unaffected by body contents.
- One run per size, with no controlled file-system cache warm-up;
  repeat several times for stable numbers.
- RSS is only readable on Linux; on other platforms the benchmark
  still reports time.
