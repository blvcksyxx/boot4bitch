use crate::downloads::{self, DownloadCancellation, DownloadProgress};
#[cfg(any(target_os = "linux", target_os = "windows"))]
use crate::flash_request::FlashRequest;
#[cfg(target_os = "linux")]
use serde::Deserialize;
use serde::Serialize;
use std::collections::HashMap;
#[cfg(target_os = "linux")]
use std::io::{BufRead, BufReader, Write};
use std::sync::{Arc, Mutex};
use tauri::Emitter;

#[derive(Clone, Default)]
struct DownloadState(Arc<Mutex<HashMap<String, DownloadCancellation>>>);

#[derive(Clone, Default)]
#[cfg(any(target_os = "linux", target_os = "windows"))]
struct FlashState(Arc<Mutex<HashMap<String, Arc<std::sync::atomic::AtomicBool>>>>);

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct DownloadEvent {
    catalog_id: String,
    progress: Option<DownloadProgress>,
    result: Option<String>,
    error: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[cfg(any(target_os = "linux", target_os = "windows"))]
#[serde(rename_all = "camelCase")]
struct FlashEvent {
    target_id: String,
    phase: Option<String>,
    bytes_done: Option<u64>,
    total_bytes: Option<u64>,
    bytes_per_second: Option<u64>,
    eta_seconds: Option<u64>,
    sha256: Option<String>,
    error: Option<String>,
}

#[tauri::command]
fn download_catalog() -> Vec<downloads::CatalogItem> {
    downloads::catalog()
}

#[tauri::command]
async fn start_download(
    app: tauri::AppHandle,
    state: tauri::State<'_, DownloadState>,
    catalog_id: String,
    destination: String,
) -> Result<(), String> {
    if catalog_id.len() > 96
        || destination.is_empty()
        || destination.len() > 4096
        || destination.chars().any(char::is_control)
    {
        return Err("Invalid download request".into());
    }
    let destination = std::path::PathBuf::from(destination);
    if !destination.is_absolute()
        || destination
            .extension()
            .and_then(|extension| extension.to_str())
            != Some("iso")
    {
        return Err("Choose an absolute destination ending in .iso".into());
    }
    let cancellation = DownloadCancellation::default();
    {
        let mut active = state
            .0
            .lock()
            .map_err(|_| "Download state is unavailable".to_owned())?;
        if active.contains_key(&catalog_id) {
            return Err("This download is already running".into());
        }
        active.insert(catalog_id.clone(), cancellation.clone());
    }
    let state = state.inner().clone();
    let event_app = app.clone();
    let event_id = catalog_id.clone();
    let worker_id = catalog_id.clone();
    let join_result = tauri::async_runtime::spawn_blocking(move || {
        downloads::download_official(&worker_id, &destination, &cancellation, |progress| {
            let _ = event_app.emit(
                "download-progress",
                DownloadEvent {
                    catalog_id: event_id.clone(),
                    progress: Some(progress),
                    result: None,
                    error: None,
                },
            );
        })
        .map(|path| path.to_string_lossy().into_owned())
        .map_err(|error| error.to_string())
    })
    .await;
    if let Ok(mut active) = state.0.lock() {
        active.remove(&catalog_id);
    }
    let result = join_result.map_err(|error| error.to_string())?;
    match result {
        Ok(path) => {
            let _ = app.emit(
                "download-complete",
                DownloadEvent {
                    catalog_id,
                    progress: None,
                    result: Some(path),
                    error: None,
                },
            );
            Ok(())
        }
        Err(error) => {
            let _ = app.emit(
                "download-failed",
                DownloadEvent {
                    catalog_id,
                    progress: None,
                    result: None,
                    error: Some(error.clone()),
                },
            );
            Err(error)
        }
    }
}

#[tauri::command]
fn cancel_download(
    state: tauri::State<'_, DownloadState>,
    catalog_id: String,
) -> Result<(), String> {
    let active = state
        .0
        .lock()
        .map_err(|_| "Download state is unavailable".to_owned())?;
    let cancellation = active
        .get(&catalog_id)
        .ok_or_else(|| "No active download for this item".to_owned())?;
    cancellation.cancel();
    Ok(())
}

#[tauri::command]
#[cfg(any(target_os = "linux", target_os = "windows"))]
async fn start_flash(
    app: tauri::AppHandle,
    state: tauri::State<'_, FlashState>,
    request: FlashRequest,
) -> Result<(), String> {
    if request.target_id.len() > 128
        || request.target_identity.len() > 128
        || request.target_capacity_bytes == 0
        || request.image_path.is_empty()
        || request.image_path.len() > 4096
        || request.confirmation.len() > 512
        || request
            .target_id
            .chars()
            .chain(request.image_path.chars())
            .chain(request.confirmation.chars())
            .any(char::is_control)
    {
        return Err("Invalid flash request".into());
    }
    validate_flash_request(&request)?;
    let cancellation = Arc::new(std::sync::atomic::AtomicBool::new(false));
    {
        let mut active = state
            .0
            .lock()
            .map_err(|_| "Flash operation state is unavailable".to_owned())?;
        if active.contains_key(&request.target_id) {
            return Err("A flash operation is already running for this target".into());
        }
        active.insert(request.target_id.clone(), cancellation.clone());
    }
    let state = state.inner().clone();
    let operation_id = request.target_id.clone();
    let event_app = app.clone();
    let result = tauri::async_runtime::spawn_blocking(move || {
        run_privileged_flash(&event_app, &request, &cancellation)
    })
    .await
    .map_err(|error| error.to_string())
    .and_then(|result| result);
    if let Ok(mut active) = state.0.lock() {
        active.remove(&operation_id);
    }
    result
}

#[tauri::command]
#[cfg(any(target_os = "linux", target_os = "windows"))]
fn cancel_flash(state: tauri::State<'_, FlashState>, target_id: String) -> Result<(), String> {
    let active = state
        .0
        .lock()
        .map_err(|_| "Flash operation state is unavailable".to_owned())?;
    let cancellation = active
        .get(&target_id)
        .ok_or_else(|| "No active flash operation for this target".to_owned())?;
    cancellation.store(true, std::sync::atomic::Ordering::Release);
    Ok(())
}

#[cfg(any(target_os = "linux", target_os = "windows"))]
fn validate_flash_request(request: &FlashRequest) -> Result<(), String> {
    let image = crate::images::inspect_path(std::path::Path::new(&request.image_path))
        .map_err(|error| error.to_string())?;
    crate::flash_request::verify_checksum_for_image(request, &image)?;
    let target = crate::devices::enumerate()
        .map_err(|error| error.to_string())?
        .into_iter()
        .find(|device| device.id == request.target_id)
        .ok_or_else(|| "Target device disappeared; refresh the device list".to_owned())?;
    if target.identity != request.target_identity
        || target.capacity_bytes != request.target_capacity_bytes
    {
        return Err("Target identity or capacity changed; select it again".into());
    }
    crate::planner::plan_flash(&image, &target).map_err(|error| error.to_string())?;
    let expected_confirmation = format!("{} ({})", target.model, target.capacity_bytes);
    if request.confirmation != expected_confirmation {
        return Err("Type the exact device name and capacity to confirm".into());
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn run_privileged_flash(
    app: &tauri::AppHandle,
    request: &FlashRequest,
    cancellation: &std::sync::atomic::AtomicBool,
) -> Result<(), String> {
    let executable = std::env::current_exe().map_err(|error| error.to_string())?;
    let pkexec = ["/usr/bin/pkexec", "/bin/pkexec"]
        .into_iter()
        .find(|path| std::path::Path::new(path).is_file())
        .ok_or_else(|| "The system authorization service (pkexec) is not installed".to_owned())?;
    let mut child = std::process::Command::new(pkexec)
        .arg(executable)
        .arg(crate::privileged::helper_argument())
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .map_err(|error| format!("Could not start the privileged broker: {error}"))?;
    let mut child_input = child
        .stdin
        .take()
        .ok_or_else(|| "Privileged broker input is unavailable".to_owned())?;
    serde_json::to_writer(&mut child_input, request).map_err(|error| error.to_string())?;
    child_input
        .write_all(b"\n")
        .and_then(|_| child_input.flush())
        .map_err(|error| error.to_string())?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| "Privileged broker output is unavailable".to_owned())?;
    let mut reader = BufReader::new(stdout);
    let mut line = String::new();
    let mut cancel_sent = false;
    let mut completed = false;
    let mut operation_error = None;
    loop {
        line.clear();
        let count = reader
            .read_line(&mut line)
            .map_err(|error| error.to_string())?;
        if count == 0 {
            break;
        }
        if cancellation.load(std::sync::atomic::Ordering::Acquire) && !cancel_sent {
            child_input
                .write_all(b"cancel\n")
                .and_then(|_| child_input.flush())
                .map_err(|error| error.to_string())?;
            cancel_sent = true;
        }
        let message: crate::privileged::HelperMessage = serde_json::from_str(line.trim_end())
            .map_err(|error| {
                format!("Privileged broker returned an invalid progress message: {error}")
            })?;
        match message {
            crate::privileged::HelperMessage::Progress {
                phase,
                bytes_done,
                total_bytes,
                bytes_per_second,
                eta_seconds,
            } => {
                let _ = app.emit(
                    "flash-progress",
                    FlashEvent {
                        target_id: request.target_id.clone(),
                        phase: Some(phase),
                        bytes_done: Some(bytes_done),
                        total_bytes: Some(total_bytes),
                        bytes_per_second: Some(bytes_per_second),
                        eta_seconds: Some(eta_seconds),
                        sha256: None,
                        error: None,
                    },
                );
            }
            crate::privileged::HelperMessage::Complete {
                bytes_written,
                sha256,
            } => {
                completed = true;
                let _ = app.emit(
                    "flash-complete",
                    FlashEvent {
                        target_id: request.target_id.clone(),
                        phase: Some("complete".into()),
                        bytes_done: Some(bytes_written),
                        total_bytes: Some(bytes_written),
                        bytes_per_second: None,
                        eta_seconds: Some(0),
                        sha256: Some(sha256),
                        error: None,
                    },
                );
            }
            crate::privileged::HelperMessage::Failed { message } => {
                operation_error = Some(message.clone());
                let _ = app.emit(
                    "flash-failed",
                    FlashEvent {
                        target_id: request.target_id.clone(),
                        phase: None,
                        bytes_done: None,
                        total_bytes: None,
                        bytes_per_second: None,
                        eta_seconds: None,
                        sha256: None,
                        error: Some(message),
                    },
                );
            }
        }
    }
    drop(child_input);
    let status = child
        .wait()
        .map_err(|error| format!("Could not wait for privileged broker: {error}"))?;
    if !status.success() {
        let stderr = child
            .stderr
            .take()
            .map(|mut stderr| {
                let mut output = String::new();
                let _ = std::io::Read::read_to_string(&mut stderr, &mut output);
                output
            })
            .unwrap_or_default();
        return Err(operation_error.unwrap_or_else(|| {
            if stderr.trim().is_empty() {
                "Privileged authorization was canceled or the helper failed".into()
            } else {
                stderr.trim().to_owned()
            }
        }));
    }
    if !completed {
        return Err("Privileged broker exited without reporting verified completion".into());
    }
    Ok(())
}

#[cfg(target_os = "windows")]
fn run_privileged_flash(
    app: &tauri::AppHandle,
    request: &FlashRequest,
    cancellation: &std::sync::atomic::AtomicBool,
) -> Result<(), String> {
    crate::windows_privileged::run_elevated(request, cancellation, |message| match message {
        crate::windows_privileged::HelperMessage::Progress {
            phase,
            bytes_done,
            total_bytes,
            bytes_per_second,
            eta_seconds,
        } => {
            let _ = app.emit(
                "flash-progress",
                FlashEvent {
                    target_id: request.target_id.clone(),
                    phase: Some(phase),
                    bytes_done: Some(bytes_done),
                    total_bytes: Some(total_bytes),
                    bytes_per_second: Some(bytes_per_second),
                    eta_seconds: Some(eta_seconds),
                    sha256: None,
                    error: None,
                },
            );
        }
        crate::windows_privileged::HelperMessage::Complete {
            bytes_written,
            sha256,
        } => {
            let _ = app.emit(
                "flash-complete",
                FlashEvent {
                    target_id: request.target_id.clone(),
                    phase: Some("complete".into()),
                    bytes_done: Some(bytes_written),
                    total_bytes: Some(bytes_written),
                    bytes_per_second: None,
                    eta_seconds: Some(0),
                    sha256: Some(sha256),
                    error: None,
                },
            );
        }
        crate::windows_privileged::HelperMessage::Failed { message } => {
            let _ = app.emit(
                "flash-failed",
                FlashEvent {
                    target_id: request.target_id.clone(),
                    phase: None,
                    bytes_done: None,
                    total_bytes: None,
                    bytes_per_second: None,
                    eta_seconds: None,
                    sha256: None,
                    error: Some(message),
                },
            );
        }
    })
}

pub fn run() {
    #[cfg(target_os = "linux")]
    {
        tauri::Builder::default()
            .plugin(tauri_plugin_dialog::init())
            .manage(DownloadState::default())
            .manage(FlashState::default())
            .invoke_handler(tauri::generate_handler![
                crate::ipc::list_devices,
                crate::ipc::inspect_image,
                crate::ipc::plan_flash,
                crate::ipc::verify_windows_iso_sha256,
                download_catalog,
                start_download,
                cancel_download,
                start_flash,
                cancel_flash
            ])
            .run(tauri::generate_context!())
            .expect("failed to run boot4bitch");
    }
    #[cfg(target_os = "windows")]
    {
        tauri::Builder::default()
            .plugin(tauri_plugin_dialog::init())
            .manage(DownloadState::default())
            .manage(FlashState::default())
            .invoke_handler(tauri::generate_handler![
                crate::ipc::list_devices,
                crate::ipc::inspect_image,
                crate::ipc::plan_flash,
                crate::ipc::verify_windows_iso_sha256,
                download_catalog,
                start_download,
                cancel_download,
                start_flash,
                cancel_flash
            ])
            .run(tauri::generate_context!())
            .expect("failed to run boot4bitch");
    }
    #[cfg(not(any(target_os = "linux", target_os = "windows")))]
    {
        tauri::Builder::default()
            .plugin(tauri_plugin_dialog::init())
            .manage(DownloadState::default())
            .invoke_handler(tauri::generate_handler![
                crate::ipc::list_devices,
                crate::ipc::inspect_image,
                crate::ipc::plan_flash,
                crate::ipc::verify_windows_iso_sha256,
                download_catalog,
                start_download,
                cancel_download
            ])
            .run(tauri::generate_context!())
            .expect("failed to run boot4bitch");
    }
}
