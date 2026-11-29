fn main() {
    // Only the app's own pages get these commands: capabilities/default.json grants them with no remote URLs.
    let app = tauri_build::AppManifest::new().commands(&["pair", "status"]);
    tauri_build::try_build(tauri_build::Attributes::new().app_manifest(app)).expect("tauri-build failed");
}
