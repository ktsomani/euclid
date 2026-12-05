# Euclid

Euclid is an offline Rust CLI for looking up Rust and Python declarations. It stores the parsed declarations in bundled SQLite and uses local Tantivy BM25 search for descriptive lookups.

With **Qwen3.5 2B Q4_K_M**, [verify.sh](verify.sh) passed **20/20 checks**. All ten real queries returned the exact indexed declaration and citation, and all ten near-match traps returned exactly `UNKNOWN`. Warm SQLite exact lookup measured **3.65 ms p95** across 200 lookups. Cold CLI lookups peaked at 10.90 ms in the live benchmark. These figures measure lookup time separately from model inference.

The Windows x64 release is a standalone `euclid.exe` that takes a local GGUF file. [Download v0.1](../../releases/tag/v0.1).

## Demo

![20-second split-screen replay showing raw Qwen and Euclid on the same Rust fixture](assets/euclid-demo.gif)

The GIF replays captured outputs from Qwen3.5 2B Q4_K_M. Raw Qwen supplies a signature for a missing function. Euclid returns `UNKNOWN` for that query and cites the indexed declaration on a real query.

## Build

Use Rust 1.87 or newer, a C/C++ toolchain, CMake 3.19 or newer, and libclang for bindgen. Set `LIBCLANG_PATH` to the directory containing the libclang library if bindgen cannot locate it. Cargo fetches dependencies during initial setup. With that cache populated, `--offline` builds from it. For the Windows GNU target, use a MinGW-w64 compiler on `PATH` and select an installed CMake generator such as Ninja.

```sh
cargo build --release --locked
```

## Use

```sh
euclid index ./fixtures/sample_repo
euclid ask "What is the signature of point_distance?" --model ./model.gguf --repo ./fixtures/sample_repo
```

The index lives in the repository's `.euclid` directory. Re-run `index` after source changes. Citation IDs are deterministic for the same indexed tree and can change when symbols are added, removed, or reordered. Rust and Python syntax trees from UTF-8 sources supply the declaration text, kind, source line range, and documentation. The model must be present locally.

Answers go to stdout. Lookup count and latency go to stderr. Backticks around a symbol name make an exact request explicit. Recognized names use SQLite's case-sensitive exact lookup. Descriptive requests let the model issue a search against SQLite and Tantivy. A missing lookup produces exactly `UNKNOWN`.

The decoder admits only the retrieved declaration and its source location with the matching citation.

```text
pub fn point_distance(a: [f64; 2], b: [f64; 2]) -> f64 (geometry.rs:7) [sym_002]
```

This constrains every emitted declaration, parameter, return type, file location, and citation to one indexed record. Descriptive retrieval can still select an irrelevant record. Euclid answers from the last index snapshot. The index covers explicit declarations, with macro-expanded and inferred signatures outside that scope.

## Verify

```sh
cargo test --locked
sh ./verify.sh /path/to/model.gguf
```

The shell benchmark checks complete stdout against 10 expected declarations and citations and 10 exact `UNKNOWN` responses. Set `EUCLID_BIN` to an existing executable to run it without rebuilding.
