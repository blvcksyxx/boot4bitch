use crate::{devices, flash, images, planner};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File, OpenOptions},
    io::{BufRead, Write},
    os::{
        fd::AsRawFd,
        unix::fs::{FileTypeExt, MetadataExt, OpenOptionsExt},
    },
    path::PathBuf,
    sync::atomic::{AtomicBool, Ordering},
};

const HELPER_ARGUMENT: &str = "--boot4bitch-privileged-write";
const BLKGETSIZE64_X86_64: libc::c_ulong = 0x8008_1272;
const BLKGETDISKSEQ_X86_64: libc::c_ulong = 0x8008_1280;

use crate::flash_request::FlashRequest;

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

pub fn run_helper() -> i32 {
    if unsafe { libc::geteuid() } != 0 {
        emit_message(HelperMessage::Failed {
            message:
                "The privileged broker must be started through the system authorization prompt"
                    .into(),
        });
        return 1;
    }
    let result = run_request();
    match result {
        Ok(report) => {
            emit_message(HelperMessage::Complete {
                bytes_written: report.bytes_written,
                sha256: report.sha256,
            });
            0
        }
        Err(error) => {
            emit_message(HelperMessage::Failed { message: error });
            1
        }
    }
}

fn run_request() -> Result<flash::FlashReport, String> {
    let stdin = std::io::stdin();
    let mut request_line = String::new();
    stdin
        .lock()
        .read_line(&mut request_line)
        .map_err(|error| format!("Could not read operation request: {error}"))?;
    if request_line.len() > 16 * 1024 {
        return Err("Operation request is too large".into());
    }
    let request: FlashRequest =
        serde_json::from_str(&request_line).map_err(|_| "Invalid operation request".to_owned())?;
    validate_request(&request)?;
    let cancellation = flash::CancellationToken::default();
    let cancel_flag = std::sync::Arc::new(AtomicBool::new(false));
    let thread_flag = cancel_flag.clone();
    std::thread::spawn(move || {
        for line in stdin.lock().lines() {
            if matches!(line.as_deref(), Ok("cancel")) {
                thread_flag.store(true, Ordering::Release);
                break;
            }
        }
    });

    let image_path = PathBuf::from(&request.image_path);
    let source_meta = fs::symlink_metadata(&image_path)
        .map_err(|error| format!("Could not inspect image: {error}"))?;
    if source_meta.file_type().is_symlink() || !source_meta.is_file() {
        return Err("Image must be a non-symlink regular file".into());
    }
    let image = images::inspect_path(&image_path).map_err(|error| error.to_string())?;
    crate::flash_request::verify_checksum_for_image(&request, &image)?;
    let target = find_and_validate_target(&request)?;
    let plan = planner::plan_flash(&image, &target).map_err(|error| error.to_string())?;

    devices::unmount_removable_target(&request.target_id, &request.target_identity)?;
    let target = find_and_validate_target(&request)?;
    if target.safety != devices::SafetyState::RemovableNeedsConfirmation {
        return Err("Target partitions are still mounted or the target is no longer safe".into());
    }

    let mut target_file = OpenOptions::new()
        .read(true)
        .write(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_EXCL)
        .open(&request.target_id)
        .map_err(|error| format!("Could not exclusively open the target device: {error}"))?;
    validate_open_target(&target_file, &request)?;
    let report_progress = |progress: flash::FlashProgress| {
        if cancel_flag.load(Ordering::Acquire) {
            cancellation.cancel();
        }
        emit_message(HelperMessage::Progress {
            phase: match progress.phase {
                flash::FlashPhase::Writing => "writing",
                flash::FlashPhase::Verifying => "verifying",
                flash::FlashPhase::Complete => "complete",
            }
            .into(),
            bytes_done: progress.bytes_done,
            total_bytes: progress.total_bytes,
            bytes_per_second: progress.bytes_per_second,
            eta_seconds: progress.eta_seconds,
        });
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
        let mut source = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(&image_path)
            .map_err(|error| format!("Could not open the image: {error}"))?;
        let opened_source = source
            .metadata()
            .map_err(|error| format!("Could not verify image file: {error}"))?;
        let current_source = fs::symlink_metadata(&image_path)
            .map_err(|error| format!("Image changed during validation: {error}"))?;
        if !opened_source.is_file()
            || current_source.file_type().is_symlink()
            || opened_source.dev() != current_source.dev()
            || opened_source.ino() != current_source.ino()
        {
            return Err("Image changed during validation".into());
        }
        flash::write_and_verify(
            &mut source,
            &mut target_file,
            request.target_capacity_bytes,
            &cancellation,
            report_progress,
        )
        .map_err(|error| error.to_string())?
    };
    Ok(report)
}

fn validate_request(request: &FlashRequest) -> Result<(), String> {
    if request.target_id.len() > 128
        || !request.target_id.starts_with("/dev/")
        || request.target_id.chars().any(char::is_control)
        || request.target_identity.len() > 128
        || request.target_capacity_bytes == 0
        || request.image_path.len() > 4096
        || request.image_path.chars().any(char::is_control)
        || !PathBuf::from(&request.image_path).is_absolute()
        || request.confirmation.len() > 512
    {
        return Err("Operation request fields are invalid".into());
    }
    Ok(())
}

fn find_and_validate_target(request: &FlashRequest) -> Result<devices::BlockDevice, String> {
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
        devices::SafetyState::RemovableNeedsConfirmation
            | devices::SafetyState::RemovableMountedNeedsConfirmation
    ) {
        return Err("Target is a system, internal, active-swap, or ambiguous disk".into());
    }
    let expected_confirmation = format!("{} ({})", target.model, target.capacity_bytes);
    if request.confirmation != expected_confirmation {
        return Err("Destructive confirmation did not match the current device".into());
    }
    Ok(target)
}

fn validate_open_target(file: &File, request: &FlashRequest) -> Result<(), String> {
    let metadata = file
        .metadata()
        .map_err(|error| format!("Could not inspect opened target: {error}"))?;
    if !metadata.file_type().is_block_device() {
        return Err("Opened target is not a block device".into());
    }
    let device_number = format!(
        "{}:{}",
        libc::major(metadata.rdev()),
        libc::minor(metadata.rdev())
    );
    let identity = request.target_identity.split(':').collect::<Vec<_>>();
    if identity.len() != 4 {
        return Err("Target identity token is malformed".into());
    }
    let mut disk_sequence = 0u64;
    let disk_sequence_result = unsafe {
        libc::ioctl(
            file.as_raw_fd(),
            BLKGETDISKSEQ_X86_64,
            &mut disk_sequence as *mut u64,
        )
    };
    if disk_sequence_result != 0
        || device_number != format!("{}:{}", identity[0], identity[1])
        || identity[2].parse::<u64>().ok() != Some(request.target_capacity_bytes)
        || identity[3].parse::<u64>().ok() != Some(disk_sequence)
    {
        return Err(
            "Opened target does not match the confirmed device instance and capacity".into(),
        );
    }
    let mut actual_size = 0u64;
    let result = unsafe {
        libc::ioctl(
            file.as_raw_fd(),
            BLKGETSIZE64_X86_64,
            &mut actual_size as *mut u64,
        )
    };
    if result != 0 || actual_size != request.target_capacity_bytes {
        return Err("Opened target capacity did not match the confirmed capacity".into());
    }
    Ok(())
}

fn emit_message(message: HelperMessage) {
    let stdout = std::io::stdout();
    let mut output = stdout.lock();
    if serde_json::to_writer(&mut output, &message).is_ok() {
        let _ = output.write_all(b"\n");
        let _ = output.flush();
    }
}

pub fn helper_argument() -> &'static str {
    HELPER_ARGUMENT
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn helper_rejects_unknown_or_incomplete_requests() {
        assert!(serde_json::from_str::<FlashRequest>("{}").is_err());
        assert!(serde_json::from_str::<FlashRequest>(
            r#"{"target_id":"/dev/sda","target_identity":"8:0:100","target_capacity_bytes":100,"image_path":"/tmp/image.iso","confirmation":"sda (100)","command":"rm -rf /"}"#
        )
        .is_err());
    }
}
