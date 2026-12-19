use crate::{
    devices::{self, BlockDevice, SafetyState},
    flash::{self, CancellationToken},
    flash_request::FlashRequest,
    images, planner,
};
use serde::{Deserialize, Serialize};
use std::{
    ffi::OsStr,
    fs::{self, File, OpenOptions},
    io::{BufRead, BufReader, Seek, SeekFrom, Write},
    os::windows::{ffi::OsStrExt, fs::MetadataExt, io::FromRawHandle},
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};
use windows::{
    Win32::{
        Foundation::{CloseHandle, HANDLE, WAIT_FAILED, WAIT_OBJECT_0},
        Storage::FileSystem::{
            CreateFileW, FILE_FLAG_WRITE_THROUGH, FILE_GENERIC_READ, FILE_GENERIC_WRITE,
            FILE_SHARE_MODE, FindVolumeClose, OPEN_EXISTING,
        },
        System::{
            IO::DeviceIoControl,
            Ioctl::{
                FSCTL_DISMOUNT_VOLUME, FSCTL_LOCK_VOLUME, IOCTL_DISK_GET_LENGTH_INFO,
                IOCTL_STORAGE_GET_DEVICE_NUMBER, IOCTL_STORAGE_QUERY_PROPERTY,
            },
            Threading::{GetExitCodeProcess, WaitForSingleObject},
        },
        UI::{Shell::*, WindowsAndMessaging::SW_HIDE},
    },
    core::PCWSTR,
};

#[cfg(windows)]
use std::os::windows::fs::OpenOptionsExt;

const HELPER_ARGUMENT: &str = "--boot4bitch-windows-write";
const ERROR_CANCELLED: i32 = 1223;
const MAX_REQUEST_BYTES: u64 = 16 * 1024;
const MAX_PROGRESS_BYTES: u64 = 32 * 1024 * 1024;

#[repr(C)]
#[derive(Default)]
struct StorageDeviceNumber {
    device_type: u32,
    device_number: u32,
    partition_number: u32,
}

#[repr(C)]
struct StoragePropertyQuery {
    property_id: u32,
    query_type: u32,
    additional_parameters: [u8; 1],
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase", deny_unknown_fields)]
pub enum HelperMessage {
    Progress {
        phase: String,
        bytes_done: u64,
        total_bytes: u64,
        bytes_per_second: u64,
        eta_seconds: u64,
    },
    Complete {
        bytes_written: u64,
        sha256: String,
    },
    Failed {
        message: String,
    },
}

struct OwnedHandle(HANDLE);

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

struct OperationDirectory(PathBuf);

impl Drop for OperationDirectory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

pub fn helper_argument() -> &'static str {
    HELPER_ARGUMENT
}

/// Entry point used by `main` only when the same signed application is relaunched
/// through the Windows UAC `runas` verb.
pub fn run_helper(request_path: &OsStr) -> i32 {
    if let Err(error) = validate_operation_path(Path::new(request_path)) {
        eprintln!("{error}");
        return 1;
    }
    match run_request(Path::new(request_path)) {
        Ok(()) => 0,
        Err(error) => {
            if let Some((_, progress_path, _)) = operation_paths(Path::new(request_path)) {
                let _ = append_message(&progress_path, &HelperMessage::Failed { message: error });
            }
            1
        }
    }
}

pub fn run_elevated<F>(
    request: &FlashRequest,
    cancellation: &AtomicBool,
    mut on_message: F,
) -> Result<(), String>
where
    F: FnMut(HelperMessage),
{
    let operation_dir = create_operation_dir()?;
    let _operation_dir = OperationDirectory(operation_dir.clone());
    let request_path = operation_dir.join("request.json");
    let progress_path = operation_dir.join("progress.jsonl");
    let cancel_path = operation_dir.join("cancel");
    let mut request_file = OpenOptions::new()
        .write(true)
        .create_new(true)
        // Keep the request immutable while the elevated child consumes it. The
        // elevated process can open it for reading, but another medium-integrity
        // process cannot rewrite or replace the selected target after UAC.
        .share_mode(windows::Win32::Storage::FileSystem::FILE_SHARE_READ.0)
        .open(&request_path)
        .map_err(|error| format!("Could not prepare the elevated disk request: {error}"))?;
    serde_json::to_writer(&mut request_file, request).map_err(|error| error.to_string())?;
    request_file
        .flush()
        .and_then(|_| request_file.sync_all())
        .map_err(|error| error.to_string())?;
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&progress_path)
        .map_err(|error| format!("Could not prepare disk progress channel: {error}"))?;

    let executable = std::env::current_exe().map_err(|error| error.to_string())?;
    let parameters = format!(
        "{} {}",
        quote_windows_argument(OsStr::new(HELPER_ARGUMENT)),
        quote_windows_argument(request_path.as_os_str())
    );
    let operation = shell_execute_elevated(&executable, &parameters)?;
    let mut progress_offset = 0u64;
    let mut saw_complete = false;
    let mut failure = None;
    loop {
        if cancellation.load(Ordering::Acquire) {
            let _ = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&cancel_path);
        }
        for message in read_new_messages(&progress_path, &mut progress_offset)? {
            if let HelperMessage::Complete { .. } = &message {
                saw_complete = true;
            }
            if let HelperMessage::Failed { message } = &message {
                failure = Some(message.clone());
            }
            on_message(message);
        }
        let result = unsafe { WaitForSingleObject(operation.0, 100) };
        if result == WAIT_OBJECT_0 {
            let mut exit_code = 1u32;
            unsafe { GetExitCodeProcess(operation.0, &mut exit_code) }
                .map_err(|error| format!("Could not read elevated writer exit status: {error}"))?;
            for message in read_new_messages(&progress_path, &mut progress_offset)? {
                match &message {
                    HelperMessage::Failed { message } => failure = Some(message.clone()),
                    HelperMessage::Complete { .. } => saw_complete = true,
                    HelperMessage::Progress { .. } => {}
                }
                on_message(message);
            }
            if exit_code != 0 {
                return Err(failure.unwrap_or_else(|| {
                    "The elevated writer stopped before verified completion".into()
                }));
            }
            if !saw_complete {
                return Err("The elevated writer exited without a verification report".into());
            }
            return Ok(());
        }
        if result == WAIT_FAILED {
            return Err(format!(
                "Could not wait for the elevated writer: {}",
                windows::core::Error::from_thread()
            ));
        }
        if cancellation.load(Ordering::Acquire) {
            // Keep the channel open until the broker observes cancellation and flushes.
            let _ = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&cancel_path);
        }
    }
}

fn run_request(request_path: &Path) -> Result<(), String> {
    validate_operation_path(request_path)?;
    let (operation_dir, progress_path, cancel_path) = operation_paths(request_path)
        .ok_or_else(|| "Invalid elevated request location".to_owned())?;
    let cancellation = CancellationToken::default();
    let watcher_stop = std::sync::Arc::new(AtomicBool::new(false));
    let watcher_done = watcher_stop.clone();
    let watcher_cancellation = cancellation.clone();
    let watcher_cancel_path = cancel_path.clone();
    let cancellation_watcher = std::thread::spawn(move || {
        while !watcher_done.load(Ordering::Acquire) {
            if watcher_cancel_path.exists() {
                watcher_cancellation.cancel();
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
    });
    let _cancellation_watcher = CancellationWatcher {
        stop: watcher_stop,
        thread: Some(cancellation_watcher),
    };
    let metadata = fs::symlink_metadata(request_path)
        .map_err(|error| format!("Could not inspect request file: {error}"))?;
    if metadata.file_type().is_symlink()
        || !metadata.is_file()
        || metadata.len() > MAX_REQUEST_BYTES
    {
        return Err("Elevated request must be a small regular file".into());
    }
    let request: FlashRequest =
        serde_json::from_reader(File::open(request_path).map_err(|error| error.to_string())?)
            .map_err(|_| "The elevated disk request is invalid".to_owned())?;
    validate_request_fields(&request)?;
    let image_path = PathBuf::from(&request.image_path);
    let image_meta = fs::symlink_metadata(&image_path)
        .map_err(|error| format!("Could not inspect source image: {error}"))?;
    if image_meta.file_type().is_symlink() || !image_meta.is_file() {
        return Err("Source image must be a non-symlink regular file".into());
    }
    // Pin the source object before parsing it. Sharing only for reads prevents
    // replacement or in-place edits between inspection, ISO mounting and copy.
    let _pinned_image = OpenOptions::new()
        .read(true)
        .custom_flags(windows::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT.0)
        .share_mode(windows::Win32::Storage::FileSystem::FILE_SHARE_READ.0)
        .open(&image_path)
        .map_err(|error| format!("Could not pin source image for safe reading: {error}"))?;
    let pinned_meta = _pinned_image
        .metadata()
        .map_err(|error| format!("Could not verify opened source image: {error}"))?;
    if !pinned_meta.is_file()
        || pinned_meta.file_attributes() & 0x400 != 0
        || pinned_meta.len() != image_meta.len()
    {
        return Err("Source image changed or is not a regular file".into());
    }
    let image = images::inspect_path(&image_path).map_err(|error| error.to_string())?;
    crate::flash_request::verify_checksum_for_image(&request, &image)?;
    let initial_target = validate_target(&request)?;
    let plan = planner::plan_flash(&image, &initial_target).map_err(|error| error.to_string())?;
    let volume_locks = lock_target_volumes(&request)?;
    // The volume handles stay locked while the raw disk is opened. Revalidation
    // here is performed against the exclusive physical-disk handle below; a full
    // inventory refresh at this point would itself try to open the locked volumes.
    let mut target_file = open_exclusive_target(&request)?;
    let mut last_progress_at = None;
    let mut last_progress_phase = None;
    let report_progress = |progress: flash::FlashProgress| {
        if cancel_path.exists() {
            cancellation.cancel();
        }
        let now = std::time::Instant::now();
        let should_report = last_progress_at
            .is_none_or(|last| now.duration_since(last) >= std::time::Duration::from_millis(250))
            || last_progress_phase != Some(progress.phase);
        if !should_report {
            return;
        }
        last_progress_at = Some(now);
        last_progress_phase = Some(progress.phase);
        let phase = match progress.phase {
            flash::FlashPhase::Writing => "writing",
            flash::FlashPhase::Verifying => "verifying",
            flash::FlashPhase::Complete => "complete",
        };
        let _ = append_message(
            &progress_path,
            &HelperMessage::Progress {
                phase: phase.into(),
                bytes_done: progress.bytes_done,
                total_bytes: progress.total_bytes,
                bytes_per_second: progress.bytes_per_second,
                eta_seconds: progress.eta_seconds,
            },
        );
    };
    let report = if plan.strategy == planner::FlashStrategy::WindowsInstallerFat32 {
        crate::windows_installer::create_windows_installer(
            &image_path,
            &mut target_file,
            request.target_capacity_bytes,
            &cancellation,
            report_progress,
        )?
    } else {
        let mut source = File::open(&image_path).map_err(|error| error.to_string())?;
        flash::write_and_verify(
            &mut source,
            &mut target_file,
            request.target_capacity_bytes,
            &cancellation,
            report_progress,
        )
        .map_err(|error| error.to_string())?
    };
    drop(volume_locks);
    append_message(
        &progress_path,
        &HelperMessage::Complete {
            bytes_written: report.bytes_written,
            sha256: report.sha256,
        },
    )?;
    let _ = fs::remove_file(request_path);
    let _ = fs::remove_dir(operation_dir);
    Ok(())
}

struct CancellationWatcher {
    stop: std::sync::Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Drop for CancellationWatcher {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn validate_request_fields(request: &FlashRequest) -> Result<(), String> {
    if request.target_id.len() > 128
        || !is_physical_drive_path(&request.target_id)
        || request.target_identity.len() > 1024
        || request.target_capacity_bytes == 0
        || request.image_path.len() > 4096
        || request.image_path.chars().any(char::is_control)
        || !Path::new(&request.image_path).is_absolute()
        || request.confirmation.len() > 512
    {
        return Err("Elevated request fields are invalid".into());
    }
    Ok(())
}

fn validate_target(request: &FlashRequest) -> Result<BlockDevice, String> {
    let target = devices::enumerate()
        .map_err(|error| error.to_string())?
        .into_iter()
        .find(|device| device.id == request.target_id)
        .ok_or_else(|| "Target device disappeared".to_owned())?;
    if target.identity != request.target_identity
        || target.capacity_bytes != request.target_capacity_bytes
    {
        return Err("Target identity or capacity changed; select it again".into());
    }
    if !matches!(
        target.safety,
        SafetyState::RemovableNeedsConfirmation | SafetyState::RemovableMountedNeedsConfirmation
    ) {
        return Err("Target is a system, internal, or ambiguous disk".into());
    }
    if request.confirmation != format!("{} ({})", target.model, target.capacity_bytes) {
        return Err("Destructive confirmation did not match the current device".into());
    }
    Ok(target)
}

fn lock_target_volumes(request: &FlashRequest) -> Result<Vec<OwnedHandle>, String> {
    use windows::Win32::{
        Storage::FileSystem::{FindFirstVolumeW, FindNextVolumeW},
        System::Ioctl::IOCTL_STORAGE_GET_DEVICE_NUMBER,
    };
    let mut name = [0u16; 1024];
    let search = unsafe { FindFirstVolumeW(&mut name) }
        .map_err(|error| format!("Could not enumerate target volumes: {error}"))?;
    let _search = SearchHandle(search);
    let target_number = parse_physical_drive_number(&request.target_id)
        .ok_or_else(|| "Invalid target device path".to_owned())?;
    let mut locked = Vec::new();
    loop {
        let end = name
            .iter()
            .position(|unit| *unit == 0)
            .ok_or_else(|| "Windows returned an invalid volume name".to_owned())?;
        let mut volume_path = name[..end].to_vec();
        if volume_path.last() == Some(&(b'\\' as u16)) {
            volume_path.pop();
        }
        volume_path.push(0);
        let handle = unsafe {
            CreateFileW(
                PCWSTR(volume_path.as_ptr()),
                FILE_GENERIC_READ.0 | FILE_GENERIC_WRITE.0,
                windows::Win32::Storage::FileSystem::FILE_SHARE_READ
                    | windows::Win32::Storage::FileSystem::FILE_SHARE_WRITE,
                None,
                OPEN_EXISTING,
                Default::default(),
                None,
            )
        }
        .map_err(|error| format!("Could not inspect every Windows volume safely: {error}"))?;
        let handle = OwnedHandle(handle);
        let mut number = StorageDeviceNumber::default();
        let mut returned = 0u32;
        let same_disk = unsafe {
            DeviceIoControl(
                handle.0,
                IOCTL_STORAGE_GET_DEVICE_NUMBER,
                None,
                0,
                Some((&mut number as *mut StorageDeviceNumber).cast()),
                std::mem::size_of::<StorageDeviceNumber>() as u32,
                Some(&mut returned),
                None,
            )
        }
        .is_ok()
            && number.device_number == target_number;
        if same_disk {
            unsafe {
                DeviceIoControl(
                    handle.0,
                    FSCTL_LOCK_VOLUME,
                    None,
                    0,
                    None,
                    0,
                    Some(&mut returned),
                    None,
                )
                .map_err(|error| format!("Could not lock every target volume: {error}"))?;
                DeviceIoControl(
                    handle.0,
                    FSCTL_DISMOUNT_VOLUME,
                    None,
                    0,
                    None,
                    0,
                    Some(&mut returned),
                    None,
                )
                .map_err(|error| format!("Could not dismount a target volume: {error}"))?;
            }
            locked.push(handle);
        }
        match unsafe { FindNextVolumeW(search, &mut name) } {
            Ok(()) => {}
            Err(error) if error.code().0 as u32 == 0x8007_0012 => break,
            Err(error) => return Err(format!("Could not continue volume enumeration: {error}")),
        }
    }
    // Empty volume sets are valid for an unpartitioned drive. Any mounted volume is
    // represented by at least one locked volume before the exclusive disk open.
    Ok(locked)
}

struct SearchHandle(HANDLE);
impl Drop for SearchHandle {
    fn drop(&mut self) {
        unsafe {
            let _ = FindVolumeClose(self.0);
        }
    }
}

fn open_exclusive_target(request: &FlashRequest) -> Result<File, String> {
    let path: Vec<u16> = request.target_id.encode_utf16().chain(Some(0)).collect();
    let handle = unsafe {
        CreateFileW(
            PCWSTR(path.as_ptr()),
            FILE_GENERIC_READ.0 | FILE_GENERIC_WRITE.0,
            FILE_SHARE_MODE(0),
            None,
            OPEN_EXISTING,
            FILE_FLAG_WRITE_THROUGH,
            None,
        )
    }
    .map_err(|error| format!("Could not exclusively open target disk: {error}"))?;
    validate_open_handle(handle, request)?;
    Ok(unsafe { File::from_raw_handle(handle.0) })
}

fn validate_open_handle(handle: HANDLE, request: &FlashRequest) -> Result<(), String> {
    let mut number = StorageDeviceNumber::default();
    let mut returned = 0u32;
    unsafe {
        DeviceIoControl(
            handle,
            IOCTL_STORAGE_GET_DEVICE_NUMBER,
            None,
            0,
            Some((&mut number as *mut StorageDeviceNumber).cast()),
            std::mem::size_of::<StorageDeviceNumber>() as u32,
            Some(&mut returned),
            None,
        )
    }
    .map_err(|error| format!("Could not revalidate opened disk number: {error}"))?;
    let mut length = [0u8; 8];
    unsafe {
        DeviceIoControl(
            handle,
            IOCTL_DISK_GET_LENGTH_INFO,
            None,
            0,
            Some(length.as_mut_ptr().cast()),
            length.len() as u32,
            Some(&mut returned),
            None,
        )
    }
    .map_err(|error| format!("Could not revalidate opened disk capacity: {error}"))?;
    let capacity = u64::from_le_bytes(length);
    let serial =
        query_serial(handle).ok_or_else(|| "Could not revalidate the disk serial".to_owned())?;
    let expected_number = parse_physical_drive_number(&request.target_id)
        .ok_or_else(|| "Invalid target disk path".to_owned())?;
    let expected_identity = format!("{expected_number}:{}:{serial}", capacity);
    if number.device_number != expected_number
        || capacity != request.target_capacity_bytes
        || expected_identity != request.target_identity
    {
        return Err("Opened disk is not the confirmed device instance".into());
    }
    Ok(())
}

fn query_serial(handle: HANDLE) -> Option<String> {
    let query = StoragePropertyQuery {
        property_id: 0,
        query_type: 0,
        additional_parameters: [0],
    };
    let mut data = [0u8; 4096];
    let mut returned = 0u32;
    unsafe {
        DeviceIoControl(
            handle,
            IOCTL_STORAGE_QUERY_PROPERTY,
            Some((&query as *const StoragePropertyQuery).cast()),
            std::mem::size_of::<StoragePropertyQuery>() as u32,
            Some(data.as_mut_ptr().cast()),
            data.len() as u32,
            Some(&mut returned),
            None,
        )
    }
    .ok()?;
    if returned < 36 {
        return None;
    }
    let offset = u32::from_le_bytes(data.get(24..28)?.try_into().ok()?) as usize;
    if offset == 0 || offset >= returned as usize {
        return None;
    }
    let end = data[offset..returned as usize]
        .iter()
        .position(|byte| *byte == 0)?
        + offset;
    let serial = String::from_utf8_lossy(&data[offset..end])
        .trim()
        .to_owned();
    (!serial.is_empty()).then_some(serial)
}

fn validate_operation_path(path: &Path) -> Result<(), String> {
    let root = fs::canonicalize(std::env::temp_dir()).map_err(|error| error.to_string())?;
    let parent = path
        .parent()
        .ok_or_else(|| "Invalid request location".to_owned())?;
    let canonical_parent = fs::canonicalize(parent).map_err(|error| error.to_string())?;
    if !canonical_parent.starts_with(root)
        || path.file_name().is_none_or(|name| name != "request.json")
    {
        return Err("Elevated request is outside the private temporary operation directory".into());
    }
    let metadata = fs::symlink_metadata(parent).map_err(|error| error.to_string())?;
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        return Err("Elevated operation directory must not be a reparse point".into());
    }
    Ok(())
}

fn operation_paths(request_path: &Path) -> Option<(PathBuf, PathBuf, PathBuf)> {
    let directory = request_path.parent()?.to_path_buf();
    Some((
        directory.clone(),
        directory.join("progress.jsonl"),
        directory.join("cancel"),
    ))
}

fn create_operation_dir() -> Result<PathBuf, String> {
    let base = std::env::temp_dir();
    for attempt in 0..16u32 {
        let tick = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let path = base.join(format!(
            "boot4bitch-write-{}-{tick}-{attempt}",
            std::process::id()
        ));
        match fs::create_dir(&path) {
            Ok(()) => return Ok(path),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => {
                return Err(format!(
                    "Could not create private disk operation directory: {error}"
                ));
            }
        }
    }
    Err("Could not allocate a unique disk operation directory".into())
}

fn append_message(path: &Path, message: &HelperMessage) -> Result<(), String> {
    let mut file = OpenOptions::new()
        .append(true)
        .open(path)
        .map_err(|error| format!("Could not write broker progress: {error}"))?;
    serde_json::to_writer(&mut file, message).map_err(|error| error.to_string())?;
    file.write_all(b"\n")
        .and_then(|_| file.flush())
        .map_err(|error| error.to_string())
}

fn read_new_messages(path: &Path, offset: &mut u64) -> Result<Vec<HelperMessage>, String> {
    let metadata = fs::metadata(path).map_err(|error| error.to_string())?;
    if metadata.len() > MAX_PROGRESS_BYTES {
        return Err("Elevated writer progress channel exceeded its limit".into());
    }
    let mut file = File::open(path).map_err(|error| error.to_string())?;
    file.seek(SeekFrom::Start(*offset))
        .map_err(|error| error.to_string())?;
    let mut reader = BufReader::new(file);
    let mut lines = Vec::new();
    loop {
        let mut line = String::new();
        let count = reader
            .read_line(&mut line)
            .map_err(|error| error.to_string())?;
        if count == 0 {
            break;
        }
        *offset += count as u64;
        if !line.ends_with('\n') {
            *offset -= count as u64;
            break;
        }
        lines.push(
            serde_json::from_str(line.trim_end())
                .map_err(|_| "Elevated writer sent an invalid progress message".to_owned())?,
        );
    }
    Ok(lines)
}

fn shell_execute_elevated(executable: &Path, parameters: &str) -> Result<OwnedHandle, String> {
    let executable: Vec<u16> = executable
        .as_os_str()
        .encode_wide()
        .chain(Some(0))
        .collect();
    let verb: Vec<u16> = OsStr::new("runas").encode_wide().chain(Some(0)).collect();
    let parameters: Vec<u16> = OsStr::new(parameters)
        .encode_wide()
        .chain(Some(0))
        .collect();
    let mut info = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS,
        lpVerb: PCWSTR(verb.as_ptr()),
        lpFile: PCWSTR(executable.as_ptr()),
        lpParameters: PCWSTR(parameters.as_ptr()),
        nShow: SW_HIDE.0,
        ..Default::default()
    };
    unsafe { ShellExecuteExW(&mut info) }.map_err(|error| {
        if error.code().0 == ERROR_CANCELLED {
            "Windows authorization was canceled".to_owned()
        } else {
            format!("Could not start the elevated Windows disk broker: {error}")
        }
    })?;
    if info.hProcess.is_invalid() {
        return Err("Windows did not return the elevated broker process handle".into());
    }
    Ok(OwnedHandle(info.hProcess))
}

fn quote_windows_argument(value: &OsStr) -> String {
    let value = value.to_string_lossy();
    let mut quoted = String::from("\"");
    let mut backslashes = 0usize;
    for character in value.chars() {
        match character {
            '\\' => backslashes += 1,
            '"' => {
                quoted.push_str(&"\\".repeat(backslashes * 2 + 1));
                quoted.push('"');
                backslashes = 0;
            }
            _ => {
                quoted.push_str(&"\\".repeat(backslashes));
                quoted.push(character);
                backslashes = 0;
            }
        }
    }
    quoted.push_str(&"\\".repeat(backslashes * 2));
    quoted.push('"');
    quoted
}

fn is_physical_drive_path(path: &str) -> bool {
    parse_physical_drive_number(path).is_some()
}

fn parse_physical_drive_number(path: &str) -> Option<u32> {
    path.strip_prefix(r"\\.\PhysicalDrive")?.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_canonical_physical_drive_names_are_accepted() {
        assert_eq!(
            parse_physical_drive_number(r"\\.\PhysicalDrive12"),
            Some(12)
        );
        assert_eq!(parse_physical_drive_number(r"\\.\PhysicalDrive12\.."), None);
        assert_eq!(parse_physical_drive_number(r"\\.\PhysicalDrive0;rm"), None);
        assert_eq!(parse_physical_drive_number(r"C:\"), None);
    }

    #[test]
    fn command_line_quoting_preserves_spaces_and_quotes() {
        assert_eq!(
            quote_windows_argument(OsStr::new(r"C:\Program Files\app.exe")),
            r#""C:\Program Files\app.exe""#
        );
        assert_eq!(quote_windows_argument(OsStr::new("a\"b")), r#""a\\\"b""#);
    }
}
