//! SketchSmith — large model memory check | v1.1.0 | Tuesday 15 December 2026
//!
//! Opens `200 Tubes System.skp` (beside the project folder, not shipped)
//! and builds its snapping and picking index, reporting its size and the
//! process's peak memory. Ignored by default; run it under the memory cap:
//!
//! ```text
//! systemd-run --user --scope -p MemoryMax=6G -p MemorySwapMax=0 \
//!     cargo test -p smith-infer --release --test large_model -- --ignored --nocapture
//! ```

use std::path::Path;

use smith_geom::DMat4;
use smith_infer::scene::SceneIndex;
use smith_io::import::{ImportFormat, ImportOptions, place, read_import};
use smith_model::Document;

/// The process's peak resident memory so far, in MiB.
fn peak_mib() -> f64 {
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| {
            s.lines()
                .find(|l| l.starts_with("VmHWM:"))
                .and_then(|l| l.split_whitespace().nth(1)?.parse::<f64>().ok())
        })
        .map_or(0.0, |kib| kib / 1024.0)
}

#[test]
#[ignore = "needs 200 Tubes System.skp beside the project; run under the memory cap"]
fn the_200_tubes_model_indexes_within_the_memory_cap() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../200 Tubes System.skp");
    let options = ImportOptions::for_format(ImportFormat::Skp);
    let imported = read_import(&path, ImportFormat::Skp, &options).expect("import");
    let mut doc = Document::new();
    doc.transaction("Import", |d| place(d, None, DMat4::IDENTITY, &imported))
        .expect("place");
    drop(imported);
    let after_import = peak_mib();
    let start = std::time::Instant::now();
    let plan = doc.scene_plan(None).expect("plan");
    let laid_out: usize = plan
        .placements
        .iter()
        .map(|p| plan.sources[p.source].face_count())
        .sum::<usize>()
        + plan.own.face_count();
    let scene = SceneIndex::build(plan, doc.root());
    let took = start.elapsed();
    let peak = peak_mib();
    println!(
        "copies {}, definitions {}, faces laid out {}, triangles indexed {}, \
         built in {took:.2?}, peak {after_import:.0} MiB after import, {peak:.0} MiB after index",
        scene.copy_count(),
        scene.source_count(),
        laid_out,
        scene.indexed_triangles(),
    );
    assert!(!scene.incomplete());
    assert!(peak < 6.0 * 1024.0, "peak {peak:.0} MiB");
}
