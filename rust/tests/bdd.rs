#[path = "bdd/steps.rs"]
mod steps;

use std::path::PathBuf;

use cucumber::World as _;

#[tokio::main]
async fn main() {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let canonical = manifest_dir.join("../specs-workspace/specs/rust-http-mp4-engine.feature");
    let fallback = manifest_dir
        .join("../specs-workspace/changes/rust-http-mp4-engine/features/rust-http-mp4-engine.feature");
    let feature_path = if canonical.exists() {
        canonical.as_path()
    } else {
        fallback.as_path()
    };

    assert!(
        feature_path.exists(),
        "No se encontró feature file ni en {} ni en {}",
        canonical.display(),
        fallback.display()
    );

    // Serial execution is required because `EngineRuntime` is a process-wide singleton.
    steps::LanStreamWorld::cucumber()
        .max_concurrent_scenarios(1)
        .fail_on_skipped()
        .run_and_exit(feature_path)
        .await;
}
