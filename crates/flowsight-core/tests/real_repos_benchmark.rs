use flowsight_core::WorkspaceEngine;
use std::collections::HashMap;
use std::path::Path;
use std::time::Instant;

fn bench_repo(name: &str, path_str: &str) {
    let root = Path::new(path_str);
    if !root.exists() {
        println!("[SKIP] {} ({} not found)", name, path_str);
        return;
    }

    let storage = tempfile::tempdir().unwrap();

    // Cold run
    let t0 = Instant::now();
    let (model, cache_dir, summary) =
        WorkspaceEngine::prepare_model(root, Some(storage.path()), None, None);
    let (engine, ready_cold) = WorkspaceEngine::build_from_model(model, cache_dir, |_| {});
    let cold_ms = t0.elapsed().as_millis();

    // Warm cached run
    let t1 = Instant::now();
    let (model2, cache_dir2, _) =
        WorkspaceEngine::prepare_model(root, Some(storage.path()), None, None);
    let (_, ready_warm) = WorkspaceEngine::build_from_model(model2, cache_dir2, |_| {});
    let warm_ms = t1.elapsed().as_millis();

    // Butterfly query latency check on first entry
    let entries = engine.list_entries();
    let query_us = if let Some(first) = entries.first() {
        let q0 = Instant::now();
        let slice = engine.get_butterfly_slice(&first.entry_node_id, 1, 2, 24, true);
        assert!(slice.is_some());
        let chain = engine.get_feature_chain(&first.entry_node_id, 4, &HashMap::new(), None);
        assert!(chain.is_ok());
        q0.elapsed().as_micros()
    } else {
        0
    };

    println!(
        "[BENCH] {:<20} | Domain={:?} Kind={:?} | Files={} Symbols={} Edges={} Entries={} | Cold={}ms Warm={}ms (CacheHits={}/{}) | Query={}us",
        name,
        summary.domain_profile,
        summary.source_kind,
        ready_cold.total_files,
        ready_cold.total_symbols,
        ready_cold.total_edges,
        entries.len(),
        cold_ms,
        warm_ms,
        ready_warm.cache_hit_count,
        ready_warm.total_files,
        query_us,
    );

    assert!(ready_cold.total_symbols > 0, "{} should index symbols", name);
    assert_eq!(
        ready_warm.cache_hit_count, ready_warm.total_files,
        "{} warm cache hit rate should be 100%",
        name
    );
}

#[test]
fn test_real_local_repositories_readonly_benchmark() {
    bench_repo("APM_DAPLINK", "/home/ming/source/APM_DAPLINK");
    bench_repo("Azure_FileX", "/home/ming/source/filex");
    bench_repo(
        "Linux_Touchscreen",
        "/home/ming/source/orangepi/src/linux-mainline/drivers/input/touchscreen",
    );
    bench_repo("LVGL", "/home/ming/source/lvgl");
}
