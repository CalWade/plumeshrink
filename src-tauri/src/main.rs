mod media;
mod metadata;
mod model;
mod native;
mod picture;
mod process;
mod scan;
mod store;
mod video;

fn main() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .run(tauri::generate_context!())
        .expect("failed to run Plume");
}
