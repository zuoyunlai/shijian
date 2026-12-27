//! Manual performance baselines for the read paths that run on every screen
//! open and every search box keystroke.
//!
//! They are ordinary timing tests marked `#[ignore]` so the normal suite stays
//! fast and no dependency is added. Run them by hand with:
//!
//! ```text
//! cargo test --lib bench_ -- --ignored --nocapture
//! ```
//!
//! Numbers are a local smoke baseline, not a gate: they exist so a future
//! change to the index schema or queries can be compared against a known run.

use crate::index::Index;
use crate::note::Note;
use std::time::{Duration, Instant};

const CORPUS: usize = 1_000;

fn corpus(count: usize) -> Vec<(String, Note, String, String, String)> {
    (0..count)
        .map(|i| {
            let body = format!(
                "Benchmark note {i}. 搜索关键词 needle{i} 出现在这里。\n\n\
                 Paragraph with mixed English and 中文 text so the trigram tokenizer \
                 has realistic material to index. Item {i} repeats a few common words: \
                 project, review, schedule, meeting, notes, 便签, 索引, 搜索。"
            );
            let millis = i % 1000;
            let note = Note {
                id: format!("01BENCH{i:018}"),
                created: format!("2026-01-01T00:{:02}:{:02}.000Z", i % 60, (i / 60) % 60),
                updated: format!(
                    "2026-06-01T00:{:02}:{:02}.{:03}Z",
                    (i * 7) % 60,
                    i % 60,
                    millis
                ),
                source_title: Some(format!("Benchmark title {i}")),
                body: body.clone(),
                ..Default::default()
            };
            let rel = format!("notes/bench-{i:04}.md");
            let hash = format!("bench-hash-{i}");
            (rel, note, "note".to_string(), body.to_lowercase(), hash)
        })
        .collect()
}

fn index_with(count: usize) -> Index {
    let index = Index::open_in_memory().expect("open in-memory index");
    assert!(index.rebuild_all(&corpus(count)), "seed rebuild_all");
    index
}

fn print(label: &str, iterations: usize, elapsed: Duration) {
    let total_ms = elapsed.as_secs_f64() * 1000.0;
    let per_iter = total_ms / iterations as f64;
    println!("{label}: {total_ms:.2} ms total, {per_iter:.3} ms/iter ({iterations} iters)");
}

#[test]
#[ignore = "manual timing baseline"]
fn bench_search_trigram() {
    let index = index_with(CORPUS);
    let iterations = 200;
    let start = Instant::now();
    for i in 0..iterations {
        let q = format!("needle{}", i % CORPUS);
        let hits = index.search(&q, 20);
        assert!(!hits.is_empty(), "query {q} should hit its note");
    }
    print(
        "search (3+ chars, FTS trigram)",
        iterations,
        start.elapsed(),
    );
}

#[test]
#[ignore = "manual timing baseline"]
fn bench_search_short_like_fallback() {
    let index = index_with(CORPUS);
    let iterations = 200;
    let start = Instant::now();
    for i in 0..iterations {
        let q = format!("n{}", i % CORPUS);
        let _ = index.search(&q, 20);
    }
    print(
        "search (<3 chars, LIKE fallback)",
        iterations,
        start.elapsed(),
    );
}

#[test]
#[ignore = "manual timing baseline"]
fn bench_list_page() {
    let index = index_with(CORPUS);
    let iterations = 500;
    let start = Instant::now();
    for i in 0..iterations {
        let page = index.list_page(50, (i * 50) % CORPUS, 120);
        assert_eq!(page.len(), 50);
    }
    print("list_page(50, preview 120)", iterations, start.elapsed());
}

#[test]
#[ignore = "manual timing baseline"]
fn bench_rebuild_all() {
    let index = Index::open_in_memory().expect("open in-memory index");
    let rows = corpus(CORPUS);
    let iterations = 5;
    let start = Instant::now();
    for _ in 0..iterations {
        assert!(index.rebuild_all(&rows));
    }
    print(
        &format!("rebuild_all ({CORPUS} notes)"),
        iterations,
        start.elapsed(),
    );
}
