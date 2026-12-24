mod adobe;
mod inspection;
mod media;
mod metadata;
mod model;
mod native;
mod picture;
mod process;
mod quality;
mod queue;
mod scan;
mod store;
mod video;

use inspection::{Review, Sessions};
use model::Options;
use queue::{Manager, ReportRow, ScanResult, Snapshot};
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
fn report_rows(manager: State<'_, Arc<Manager>>) -> Vec<ReportRow> {
    manager.rows()
}
#[tauri::command]
async fn reveal_output(
    manager: State<'_, Arc<Manager>>,
    index: Option<usize>,
) -> Result<(), String> {
    let m = manager.inner().clone();
    blocking(move || m.reveal(index)).await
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
#[tauri::command]
async fn open_review(
    manager: State<'_, Arc<Manager>>,
    sessions: State<'_, Arc<Sessions>>,
    index: usize,
    compatible: bool,
) -> Result<Review, String> {
    let manager = manager.inner().clone();
    let sessions = sessions.inner().clone();
    blocking(move || manager.inspect(&sessions, index, compatible)).await
}
#[tauri::command]
async fn review_image(
    sessions: State<'_, Arc<Sessions>>,
    id: String,
    side: usize,
) -> Result<tauri::ipc::Response, String> {
    let sessions = sessions.inner().clone();
    blocking(move || sessions.image(&id, side).map(tauri::ipc::Response::new)).await
}
#[tauri::command]
async fn score_review(sessions: State<'_, Arc<Sessions>>, id: String) -> Result<f64, String> {
    let sessions = sessions.inner().clone();
    blocking(move || sessions.score(&id)).await
}
#[tauri::command]
fn close_review(sessions: State<'_, Arc<Sessions>>, id: String) {
    sessions.close(&id);
}

fn main() {
    let app = tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .manage(Arc::new(Sessions::default()))
        .register_asynchronous_uri_scheme_protocol("plume-review", |context, request, responder| {
            let sessions = context
                .app_handle()
                .state::<Arc<Sessions>>()
                .inner()
                .clone();
            tauri::async_runtime::spawn_blocking(move || {
                responder.respond(sessions.video(&request))
            });
        })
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
            export_csv,
            open_review,
            review_image,
            score_review,
            close_review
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
