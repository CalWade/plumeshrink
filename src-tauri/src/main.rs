mod adobe;
mod media;
mod metadata;
mod model;
mod native;
mod picture;
mod process;
mod queue;
mod scan;
mod store;
mod video;

use model::{Options, Row};
use queue::{Manager, ScanResult, Snapshot};
use std::{collections::BTreeMap, path::PathBuf, sync::Arc};
use tauri::{Emitter, Manager as _, State};

async fn blocking<T: Send + 'static>(
    task: impl FnOnce() -> anyhow::Result<T> + Send + 'static,
) -> Result<T, String> {
    tauri::async_runtime::spawn_blocking(task)
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())
}
#[tauri::command]
async fn scan_folder(
    manager: State<'_, Arc<Manager>>,
    path: PathBuf,
    in_place: bool,
    id: String,
) -> Result<ScanResult, String> {
    let m = manager.inner().clone();
    blocking(move || m.scan(path, in_place, id)).await
}
#[tauri::command]
async fn start_job(
    manager: State<'_, Arc<Manager>>,
    id: String,
    options: Options,
    accept_space: bool,
) -> Result<(), String> {
    let m = manager.inner().clone();
    blocking(move || m.start(&id, options, accept_space)).await
}
#[tauri::command]
async fn job_action(manager: State<'_, Arc<Manager>>, action: String) -> Result<(), String> {
    let m = manager.inner().clone();
    blocking(move || m.action(&action)).await
}
#[tauri::command]
fn job_status(manager: State<'_, Arc<Manager>>) -> Snapshot {
    manager.snapshot()
}
#[tauri::command]
fn report_rows(manager: State<'_, Arc<Manager>>) -> Vec<Row> {
    manager.rows()
}
#[tauri::command]
async fn reveal_output(manager: State<'_, Arc<Manager>>) -> Result<(), String> {
    let m = manager.inner().clone();
    blocking(move || m.reveal()).await
}
#[tauri::command]
async fn export_csv(
    manager: State<'_, Arc<Manager>>,
    path: PathBuf,
    headers: Vec<String>,
    labels: BTreeMap<String, String>,
) -> Result<(), String> {
    let m = manager.inner().clone();
    blocking(move || m.export(&path, headers, labels)).await
}
fn main() {
    let app = tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .setup(|app| {
            let tools = process::Tools::locate(&app.path().resource_dir()?)?;
            let handle = app.handle().clone();
            app.manage(Manager::open(
                app.path().app_data_dir()?.join("queue"),
                tools,
                move || {
                    let _ = handle.emit("plume-job-updated", ());
                },
            )?);
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            scan_folder,
            start_job,
            job_action,
            job_status,
            report_rows,
            reveal_output,
            export_csv
        ])
        .on_window_event(|window, event| {
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                if let Some(m) = window.try_state::<Arc<Manager>>() {
                    if matches!(
                        m.snapshot().phase.as_str(),
                        "running" | "pausing" | "cancelling"
                    ) {
                        api.prevent_close();
                        let _ = window.hide();
                    }
                }
            }
        })
        .build(tauri::generate_context!())
        .expect("failed to start Plume");
    app.run(|app, event| {
        if let tauri::RunEvent::ExitRequested { ref api, .. } = event {
            if let Some(m) = app.try_state::<Arc<Manager>>() {
                if m.stop_for_exit() {
                    api.prevent_exit();
                    let m = m.inner().clone();
                    let handle = app.clone();
                    std::thread::spawn(move || {
                        while m.snapshot().phase == "stopping" {
                            std::thread::sleep(std::time::Duration::from_millis(50));
                        }
                        handle.exit(0);
                    });
                }
            }
        }
        if let tauri::RunEvent::Reopen { .. } = event {
            if let Some(window) = app.get_webview_window("main") {
                let _ = window.show();
                let _ = window.set_focus();
            }
        }
    });
}
