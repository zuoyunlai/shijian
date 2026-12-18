//! Build script: generate ACL permissions for every app command.
//!
//! The command list is taken from `src/lib.rs`'s `generate_handler![...]`, so
//! `AppManifest::commands` can never drift from the registered handlers. The
//! generated `allow-*` permissions are what `capabilities/*.json` grant to the
//! main panel (all commands) and to the work window (only what it needs).

fn handler_commands() -> Vec<&'static str> {
    let lib = include_str!("src/lib.rs");
    let marker = "generate_handler![";
    let start = lib
        .find(marker)
        .expect("src/lib.rs must contain tauri::generate_handler![")
        + marker.len();
    let rest = &lib[start..];
    let end = rest
        .find("])")
        .expect("generate_handler![ must be closed with ])");
    rest[..end]
        .split(',')
        .filter_map(|entry| {
            let entry = entry.trim();
            if entry.is_empty() {
                return None;
            }
            let name = entry.rsplit("::").next()?.trim();
            if name.is_empty() {
                return None;
            }
            // AppManifest wants &'static [&'static str].
            Some(Box::leak(name.to_owned().into_boxed_str()) as &'static str)
        })
        .collect()
}

fn main() {
    println!("cargo:rerun-if-changed=src/lib.rs");
    let commands: &'static [&'static str] = Box::leak(handler_commands().into_boxed_slice());
    let attributes = tauri_build::Attributes::new()
        .app_manifest(tauri_build::AppManifest::new().commands(commands));
    tauri_build::try_build(attributes).expect("failed to run tauri-build");
}
