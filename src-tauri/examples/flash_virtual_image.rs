use boot4bitch_core::{
    flash::{CancellationToken, write_and_verify},
    images::{self, ImageKind},
};
use std::{
    fs::{self, File, OpenOptions},
    path::Path,
};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args_os().skip(1);
    let source = args
        .next()
        .ok_or("usage: flash_virtual_image SOURCE TARGET")?;
    let target = args
        .next()
        .ok_or("usage: flash_virtual_image SOURCE TARGET")?;
    let expected_kind = args.next();
    if args.next().is_some() {
        return Err("usage: flash_virtual_image SOURCE TARGET [linux-hybrid-iso|raw-image]".into());
    }
    let source = Path::new(&source);
    let target = Path::new(&target);
    if let Some(expected_kind) = expected_kind {
        let image = images::inspect_path(source)?;
        let expected = match expected_kind.to_string_lossy().as_ref() {
            "linux-hybrid-iso" => ImageKind::LinuxHybridIso,
            "raw-image" => ImageKind::RawImageCandidate,
            _ => return Err("unknown expected image classification".into()),
        };
        if image.kind != expected || !image.validated {
            return Err(format!(
                "image classification mismatch: expected {expected:?}, got {:?} (validated={})",
                image.kind, image.validated
            )
            .into());
        }
    }
    if fs::symlink_metadata(target)?.file_type().is_symlink()
        || !fs::metadata(target)?.is_file()
        || fs::canonicalize(source)? == fs::canonicalize(target)?
    {
        return Err("target must be a distinct regular disposable image file".into());
    }
    let mut source_file = File::open(source)?;
    let capacity = fs::metadata(target)?.len();
    let mut target_file = OpenOptions::new().read(true).write(true).open(target)?;
    let report = write_and_verify(
        &mut source_file,
        &mut target_file,
        capacity,
        &CancellationToken::default(),
        |progress| {
            eprintln!(
                "{:?}: {}/{}",
                progress.phase, progress.bytes_done, progress.total_bytes
            );
        },
    )?;
    println!(
        "verified {} bytes; SHA-256 {}",
        report.bytes_written, report.sha256
    );
    Ok(())
}
