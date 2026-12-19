use boot4bitch_core::{
    devices::{BlockDevice, SafetyState},
    flash::CancellationToken,
    images,
    planner::{self, FlashStrategy},
    windows_installer,
};
use std::{fs::OpenOptions, path::PathBuf};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args_os().skip(1);
    let iso = PathBuf::from(
        args.next()
            .ok_or("usage: windows_installer_virtual <iso> <disk.img>")?,
    );
    let virtual_disk = PathBuf::from(
        args.next()
            .ok_or("usage: windows_installer_virtual <iso> <disk.img>")?,
    );
    if args.next().is_some() {
        return Err("too many arguments".into());
    }
    let image = images::inspect_path(&iso)?;
    if image.kind != images::ImageKind::WindowsIso || !image.validated {
        return Err(format!(
            "synthetic installer ISO failed structural validation: {}",
            image.explanation
        )
        .into());
    }
    let mut target = OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .open(&virtual_disk)?;
    let capacity_bytes = 512 * 1024 * 1024u64;
    target.set_len(capacity_bytes)?;
    let device = BlockDevice {
        id: virtual_disk.to_string_lossy().into_owned(),
        identity: "disposable-file-backed-virtual-disk".into(),
        model: "Disposable QEMU installer disk".into(),
        capacity_bytes,
        connection: "virtual".into(),
        safety: SafetyState::RemovableNeedsConfirmation,
    };
    let plan = planner::plan_flash(&image, &device)?;
    if plan.strategy != FlashStrategy::WindowsInstallerFat32 {
        return Err("planner selected an unexpected Windows strategy".into());
    }
    let cancellation = CancellationToken::default();
    let result = windows_installer::create_windows_installer(
        &iso,
        &mut target,
        capacity_bytes,
        &cancellation,
        |progress| {
            eprintln!(
                "{:?} {}/{}",
                progress.phase, progress.bytes_done, progress.total_bytes
            )
        },
    )?;
    println!("{} {}", result.bytes_written, result.sha256);
    Ok(())
}
