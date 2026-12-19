use crate::flash::{CancellationToken, FlashPhase, FlashProgress, FlashReport};
use fatfs::{Dir, FileSystem, FormatVolumeOptions, FsOptions, ReadWriteSeek};
use fscommon::BufStream;
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{SystemTime, UNIX_EPOCH},
};

const SECTOR_BYTES: u64 = 512;
const PARTITION_START_SECTORS: u32 = 2048;
const FAT32_MAX_FILE_BYTES: u64 = u32::MAX as u64;
const WIM_PART_SIZE_MIB: &str = "3800";
const IO_CHUNK: usize = 1024 * 1024;

#[cfg(target_os = "windows")]
pub(crate) fn inspect_windows_iso_tree(
    iso_path: &Path,
) -> Result<Option<crate::images::WindowsIsoAnalysis>, String> {
    let Ok(mount) = mount_iso(iso_path, &CancellationToken::default()) else {
        return Ok(None);
    };
    let wim = find_relative_case_insensitive(&mount.root, "sources/install.wim")?;
    let esd = find_relative_case_insensitive(&mount.root, "sources/install.esd")?;
    let swm = find_relative_case_insensitive(&mount.root, "sources/install.swm")?;
    let efi = find_relative_case_insensitive(&mount.root, "efi/boot/bootx64.efi")?;
    let install_image_bytes = [wim, esd, swm]
        .into_iter()
        .flatten()
        .map(|path| {
            fs::metadata(path)
                .map(|metadata| metadata.len())
                .map_err(|error| error.to_string())
        })
        .collect::<Result<Vec<_>, _>>()?
        .into_iter()
        .max();
    if install_image_bytes.is_some() {
        Ok(Some(crate::images::WindowsIsoAnalysis {
            install_image_bytes,
            supports_uefi: efi.is_some(),
        }))
    } else {
        Ok(None)
    }
}

#[derive(Debug, Clone)]
struct ManifestEntry {
    path: String,
    bytes: u64,
    sha256: String,
}

struct PartitionDevice<'a> {
    disk: &'a mut File,
    offset: u64,
    length: u64,
    position: u64,
}

impl<'a> PartitionDevice<'a> {
    fn new(disk: &'a mut File, offset: u64, length: u64) -> Self {
        Self {
            disk,
            offset,
            length,
            position: 0,
        }
    }
}

impl Read for PartitionDevice<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        let remaining = self.length.saturating_sub(self.position);
        if remaining == 0 {
            return Ok(0);
        }
        let count = buffer.len().min(remaining.min(usize::MAX as u64) as usize);
        self.disk
            .seek(SeekFrom::Start(self.offset + self.position))?;
        let read = self.disk.read(&mut buffer[..count])?;
        self.position += read as u64;
        Ok(read)
    }
}

impl Write for PartitionDevice<'_> {
    fn write(&mut self, buffer: &[u8]) -> std::io::Result<usize> {
        let remaining = self.length.saturating_sub(self.position);
        if remaining == 0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::WriteZero,
                "write exceeded FAT32 partition boundary",
            ));
        }
        let count = buffer.len().min(remaining.min(usize::MAX as u64) as usize);
        self.disk
            .seek(SeekFrom::Start(self.offset + self.position))?;
        let written = self.disk.write(&buffer[..count])?;
        self.position += written as u64;
        Ok(written)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.disk.flush()
    }
}

impl Seek for PartitionDevice<'_> {
    fn seek(&mut self, from: SeekFrom) -> std::io::Result<u64> {
        let next = match from {
            SeekFrom::Start(value) => value as i128,
            SeekFrom::Current(delta) => self.position as i128 + delta as i128,
            SeekFrom::End(delta) => self.length as i128 + delta as i128,
        };
        if next < 0 || next > self.length as i128 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "seek exceeded FAT32 partition boundary",
            ));
        }
        self.position = next as u64;
        Ok(self.position)
    }
}

enum IsoMountKind {
    #[cfg(target_os = "linux")]
    Linux,
    #[cfg(target_os = "windows")]
    Windows(String),
}

struct IsoMount {
    root: PathBuf,
    kind: IsoMountKind,
}

impl Drop for IsoMount {
    fn drop(&mut self) {
        match &self.kind {
            #[cfg(target_os = "linux")]
            IsoMountKind::Linux => {
                let _ = fs::remove_dir_all(&self.root);
            }
            #[cfg(target_os = "windows")]
            IsoMountKind::Windows(image) => {
                let image = powershell_quote(image);
                let command = format!(
                    "$ErrorActionPreference='SilentlyContinue'; Dismount-DiskImage -ImagePath {image} | Out-Null"
                );
                let _ = Command::new("powershell.exe")
                    .args(["-NoProfile", "-NonInteractive", "-Command"])
                    .arg(command)
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status();
            }
        }
    }
}

struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> Result<Self, String> {
        let base = std::env::temp_dir();
        for attempt in 0..16u32 {
            let nonce = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos();
            let path = base.join(format!(
                "boot4bitch-{label}-{}-{nonce}-{attempt}",
                std::process::id()
            ));
            match fs::create_dir(&path) {
                Ok(()) => return Ok(Self(path)),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(error) => {
                    return Err(format!("Could not prepare a temporary directory: {error}"));
                }
            }
        }
        Err("Could not allocate a unique temporary directory".into())
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

pub fn create_windows_installer<F>(
    iso_path: &Path,
    target: &mut File,
    target_bytes: u64,
    cancellation: &CancellationToken,
    mut report_progress: F,
) -> Result<FlashReport, String>
where
    F: FnMut(FlashProgress),
{
    let mount = mount_iso(iso_path, cancellation)?;
    let install_wim = find_relative_case_insensitive(&mount.root, "sources/install.wim")?;
    let install_esd = find_relative_case_insensitive(&mount.root, "sources/install.esd")?;
    let boot_efi = find_relative_case_insensitive(&mount.root, "efi/boot/bootx64.efi")?;
    if boot_efi.is_none() || (install_wim.is_none() && install_esd.is_none()) {
        return Err(
            "The mounted ISO is missing EFI/BOOT/BOOTX64.EFI or sources/install.wim/install.esd"
                .into(),
        );
    }

    let stage = TempDir::new("wim")?;
    let split_wims = if let Some(wim) = install_wim.as_ref()
        && fs::metadata(wim).map_err(|error| error.to_string())?.len() > FAT32_MAX_FILE_BYTES
    {
        Some(split_install_wim(wim, &stage.0, cancellation)?)
    } else {
        None
    };
    if let Some(esd) = install_esd.as_ref()
        && fs::metadata(esd).map_err(|error| error.to_string())?.len() > FAT32_MAX_FILE_BYTES
    {
        return Err("This installer has an install.esd larger than FAT32 supports; Windows only provides a supported split operation for WIM files.".into());
    }

    let target_sectors = target_bytes / SECTOR_BYTES;
    if target_sectors <= PARTITION_START_SECTORS as u64 + 1024 {
        return Err("The target is too small to prepare a FAT32 installer volume".into());
    }
    let partition_sectors = target_sectors
        .saturating_sub(PARTITION_START_SECTORS as u64)
        .min(u32::MAX as u64) as u32;
    let partition_offset = PARTITION_START_SECTORS as u64 * SECTOR_BYTES;
    let partition_bytes = partition_sectors as u64 * SECTOR_BYTES;
    prepare_mbr(target, partition_sectors)?;
    target
        .sync_all()
        .map_err(|error| format!("Could not flush the new partition table: {error}"))?;
    fatfs::format_volume(
        PartitionDevice::new(target, partition_offset, partition_bytes),
        FormatVolumeOptions::new()
            .fat_type(fatfs::FatType::Fat32)
            .bytes_per_sector(SECTOR_BYTES as u16)
            .total_sectors(partition_sectors)
            .volume_label(*b"BOOT4BITCH ")
            .volume_id(0xB004_B17C),
    )
    .map_err(|error| format!("Could not format target as FAT32: {error}"))?;

    let mut manifest = Vec::new();
    let total_bytes;
    {
        let volume = FileSystem::new(
            BufStream::new(PartitionDevice::new(
                target,
                partition_offset,
                partition_bytes,
            )),
            FsOptions::new(),
        )
        .map_err(|error| format!("Could not open the new FAT32 volume: {error}"))?;
        let root = volume.root_dir();
        let skip_wim = split_wims.is_some();
        let total = total_regular_file_bytes(&mount.root, install_wim.as_deref(), skip_wim)?
            .saturating_add(
                split_wims
                    .as_ref()
                    .map(|files| {
                        files
                            .iter()
                            .map(|path| fs::metadata(path).map(|m| m.len()).unwrap_or(0))
                            .sum()
                    })
                    .unwrap_or(0),
            );
        total_bytes = total;
        if total.saturating_add(64 * 1024 * 1024) > partition_bytes {
            return Err("The target FAT32 partition does not have enough usable space for the installer files".into());
        }
        let mut bytes_done = 0u64;
        copy_directory(
            &mount.root,
            &root,
            &mount.root,
            install_wim.as_deref(),
            skip_wim,
            &mut manifest,
            &mut bytes_done,
            total,
            cancellation,
            &mut report_progress,
        )?;
        if let Some(split) = split_wims.as_ref() {
            let relative_wim = install_wim
                .as_ref()
                .unwrap()
                .strip_prefix(&mount.root)
                .map_err(|_| "WIM path escaped the mounted ISO".to_owned())?;
            let parent = relative_wim
                .parent()
                .ok_or_else(|| "Invalid install.wim location".to_owned())?;
            let parent_string = fat_relative(parent);
            let destination_dir = root.open_dir(&parent_string).map_err(|error| {
                format!("Could not open installer sources directory on FAT32: {error}")
            })?;
            for split_path in split {
                let name = split_path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .ok_or_else(|| "Invalid split WIM filename".to_owned())?;
                let relative = format!("{parent_string}/{name}");
                copy_one_file(
                    split_path,
                    &destination_dir,
                    name,
                    relative,
                    &mut manifest,
                    &mut bytes_done,
                    total,
                    cancellation,
                    &mut report_progress,
                )?;
            }
        }
        drop(root);
        volume
            .unmount()
            .map_err(|error| format!("Could not flush FAT32 metadata: {error}"))?;
    }
    target
        .sync_all()
        .map_err(|error| format!("Could not flush installer files to disk: {error}"))?;
    report_progress(FlashProgress {
        phase: FlashPhase::Verifying,
        bytes_done: 0,
        total_bytes,
        bytes_per_second: 0,
        eta_seconds: 0,
    });
    verify_manifest(
        target,
        partition_offset,
        partition_bytes,
        &manifest,
        total_bytes,
        cancellation,
        &mut report_progress,
    )?;
    let source_hash = crate::images::sha256_path(iso_path).map_err(|error| error.to_string())?;
    report_progress(FlashProgress {
        phase: FlashPhase::Complete,
        bytes_done: total_bytes,
        total_bytes,
        bytes_per_second: 0,
        eta_seconds: 0,
    });
    Ok(FlashReport {
        bytes_written: total_bytes,
        sha256: source_hash,
    })
}

fn prepare_mbr(target: &mut File, partition_sectors: u32) -> Result<(), String> {
    let mut sector = [0u8; 512];
    let partition = &mut sector[446..462];
    partition[0] = 0x80; // Mark the FAT32 volume active for legacy firmware.
    partition[1..4].copy_from_slice(&[0xfe, 0xff, 0xff]);
    partition[4] = 0x0c; // FAT32 LBA
    partition[5..8].copy_from_slice(&[0xfe, 0xff, 0xff]);
    partition[8..12].copy_from_slice(&PARTITION_START_SECTORS.to_le_bytes());
    partition[12..16].copy_from_slice(&partition_sectors.to_le_bytes());
    sector[440..444].copy_from_slice(&0xB004_B17Cu32.to_le_bytes());
    sector[510..512].copy_from_slice(&[0x55, 0xaa]);
    target
        .seek(SeekFrom::Start(0))
        .and_then(|_| target.write_all(&sector))
        .map_err(|error| format!("Could not prepare MBR partition table: {error}"))
}

fn split_install_wim(
    wim: &Path,
    staging: &Path,
    cancellation: &CancellationToken,
) -> Result<Vec<PathBuf>, String> {
    let output_dir = staging.join("sources");
    fs::create_dir(&output_dir).map_err(|error| error.to_string())?;
    let output = output_dir.join("install.swm");
    #[cfg(target_os = "linux")]
    let mut command = {
        let mut command = Command::new("wimlib-imagex");
        command
            .args(["split"])
            .arg(wim)
            .arg(&output)
            .arg(WIM_PART_SIZE_MIB)
            .arg("--check");
        command
    };
    #[cfg(target_os = "windows")]
    let mut command = {
        let mut command = Command::new("dism.exe");
        command
            .arg("/Split-Image")
            .arg(format!("/ImageFile:{}", wim.display()))
            .arg(format!("/SWMFile:{}", output.display()))
            .arg(format!("/FileSize:{WIM_PART_SIZE_MIB}"))
            .arg("/Quiet");
        command
    };
    #[cfg(not(any(target_os = "linux", target_os = "windows")))]
    return Err(
        "Windows installer media creation is supported on Linux and Windows hosts only".into(),
    );

    run_cancellable(&mut command, cancellation, "Could not split install.wim")?;
    let mut parts = fs::read_dir(&output_dir)
        .map_err(|error| error.to_string())?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| {
            path.extension()
                .is_some_and(|extension| extension.eq_ignore_ascii_case("swm"))
        })
        .collect::<Vec<_>>();
    parts.sort_by_key(|path| {
        path.file_name()
            .map(|name| name.to_string_lossy().to_ascii_lowercase())
    });
    if parts.is_empty()
        || !parts.iter().any(|path| {
            path.file_name()
                .is_some_and(|name| name.eq_ignore_ascii_case("install.swm"))
        })
    {
        return Err("WIM splitter completed without producing install.swm parts".into());
    }
    for part in &parts {
        if fs::metadata(part).map_err(|error| error.to_string())?.len() > FAT32_MAX_FILE_BYTES {
            return Err("WIM splitter produced a part larger than the FAT32 file limit".into());
        }
    }
    Ok(parts)
}

fn mount_iso(iso: &Path, cancellation: &CancellationToken) -> Result<IsoMount, String> {
    #[cfg(target_os = "linux")]
    {
        let directory = TempDir::new("iso-mount")?;
        let mut command = Command::new("7z");
        command
            .arg("x")
            .arg("-y")
            .arg(format!("-o{}", directory.0.display()))
            .arg(iso);
        run_cancellable(
            &mut command,
            cancellation,
            "Could not extract the Windows ISO; install p7zip-full (UDF-capable 7-Zip)",
        )?;
        let root = directory.0.clone();
        std::mem::forget(directory);
        Ok(IsoMount {
            root,
            kind: IsoMountKind::Linux,
        })
    }
    #[cfg(target_os = "windows")]
    {
        let image = powershell_quote(iso.to_string_lossy().as_ref());
        let command = format!(
            "$ErrorActionPreference='Stop'; $img=Mount-DiskImage -ImagePath {image} -PassThru; $vol=$img | Get-Volume | Where-Object DriveLetter | Select-Object -First 1; if(-not $vol){{ throw 'Mounted ISO has no filesystem drive letter' }}; Write-Output ($vol.DriveLetter + ':\\')"
        );
        let output = Command::new("powershell.exe")
            .args(["-NoProfile", "-NonInteractive", "-Command"])
            .arg(command)
            .output()
            .map_err(|error| {
                format!("Could not mount Windows ISO with Mount-DiskImage: {error}")
            })?;
        if !output.status.success() {
            let detail = String::from_utf8_lossy(&output.stderr).trim().to_owned();
            return Err(if detail.is_empty() {
                format!("Windows Mount-DiskImage failed with {}", output.status)
            } else {
                format!("Windows Mount-DiskImage failed: {detail}")
            });
        }
        if cancellation.is_cancelled() {
            let command = format!(
                "$ErrorActionPreference='SilentlyContinue'; Dismount-DiskImage -ImagePath {image} | Out-Null"
            );
            let _ = Command::new("powershell.exe")
                .args(["-NoProfile", "-NonInteractive", "-Command"])
                .arg(command)
                .status();
            return Err("Operation cancelled".into());
        }
        let root = String::from_utf8_lossy(&output.stdout).trim().to_owned();
        if root.len() < 3 || !root.ends_with("\\") {
            return Err("Windows mounted the ISO but returned no usable drive root".into());
        }
        Ok(IsoMount {
            root: PathBuf::from(root),
            kind: IsoMountKind::Windows(iso.to_string_lossy().into_owned()),
        })
    }
    #[cfg(not(any(target_os = "linux", target_os = "windows")))]
    {
        let _ = (iso, cancellation);
        Err("Windows installer media creation is supported on Linux and Windows hosts only".into())
    }
}

#[cfg(target_os = "windows")]
fn powershell_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "''"))
}

fn find_relative_case_insensitive(root: &Path, relative: &str) -> Result<Option<PathBuf>, String> {
    let mut current = root.to_path_buf();
    for component in relative.split('/') {
        let entries = fs::read_dir(&current)
            .map_err(|error| format!("Could not inspect mounted ISO: {error}"))?;
        let mut matched = None;
        for entry in entries {
            let entry = entry.map_err(|error| error.to_string())?;
            if entry
                .file_name()
                .to_string_lossy()
                .eq_ignore_ascii_case(component)
            {
                matched = Some(entry.path());
                break;
            }
        }
        match matched {
            Some(path) => current = path,
            None => return Ok(None),
        }
    }
    let metadata = fs::symlink_metadata(&current).map_err(|error| error.to_string())?;
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Ok(None);
    }
    Ok(Some(current))
}

fn total_regular_file_bytes(
    root: &Path,
    install_wim: Option<&Path>,
    skip_wim: bool,
) -> Result<u64, String> {
    let mut total = 0u64;
    let mut pending = vec![root.to_path_buf()];
    while let Some(directory) = pending.pop() {
        for entry in fs::read_dir(&directory).map_err(|error| error.to_string())? {
            let entry = entry.map_err(|error| error.to_string())?;
            let path = entry.path();
            let metadata = fs::symlink_metadata(&path).map_err(|error| error.to_string())?;
            if metadata.file_type().is_symlink() {
                return Err(
                    "The mounted installer contains a symbolic link; refusing unsafe extraction"
                        .into(),
                );
            }
            if metadata.is_dir() {
                pending.push(path);
            } else if metadata.is_file() && !(skip_wim && Some(path.as_path()) == install_wim) {
                if metadata.len() > FAT32_MAX_FILE_BYTES {
                    return Err(format!(
                        "Installer file {} exceeds FAT32's per-file limit",
                        path.display()
                    ));
                }
                total = total.saturating_add(metadata.len());
            } else if !metadata.is_file() {
                return Err("The mounted installer contains a special file".into());
            }
        }
    }
    Ok(total)
}

#[allow(clippy::too_many_arguments)]
fn copy_directory<T: ReadWriteSeek>(
    source: &Path,
    destination: &Dir<'_, T>,
    root: &Path,
    install_wim: Option<&Path>,
    skip_wim: bool,
    manifest: &mut Vec<ManifestEntry>,
    bytes_done: &mut u64,
    total: u64,
    cancellation: &CancellationToken,
    report: &mut impl FnMut(FlashProgress),
) -> Result<(), String> {
    let mut entries = fs::read_dir(source)
        .map_err(|error| error.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| error.to_string())?;
    entries.sort_by_key(|entry| entry.file_name().to_string_lossy().to_ascii_lowercase());
    for entry in entries {
        if cancellation.is_cancelled() {
            return Err(
                "Operation cancelled; the target contains an incomplete Windows installer".into(),
            );
        }
        let path = entry.path();
        let metadata = fs::symlink_metadata(&path).map_err(|error| error.to_string())?;
        if metadata.file_type().is_symlink() {
            return Err("The mounted installer contains a symbolic link".into());
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if metadata.is_dir() {
            let child = destination
                .create_dir(&name)
                .map_err(|error| format!("Could not create installer directory {name}: {error}"))?;
            copy_directory(
                &path,
                &child,
                root,
                install_wim,
                skip_wim,
                manifest,
                bytes_done,
                total,
                cancellation,
                report,
            )?;
        } else if metadata.is_file() {
            if skip_wim && Some(path.as_path()) == install_wim {
                continue;
            }
            if metadata.len() > FAT32_MAX_FILE_BYTES {
                return Err(format!(
                    "Installer file {name} exceeds FAT32's per-file limit"
                ));
            }
            let relative = path
                .strip_prefix(root)
                .map_err(|_| "Installer path escaped the mounted ISO".to_owned())?;
            let relative = fat_relative(relative);
            copy_one_file(
                &path,
                destination,
                &name,
                relative,
                manifest,
                bytes_done,
                total,
                cancellation,
                report,
            )?;
        } else {
            return Err("The mounted installer contains a special file".into());
        }
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn copy_one_file<T: ReadWriteSeek>(
    source: &Path,
    destination: &Dir<'_, T>,
    name: &str,
    relative: String,
    manifest: &mut Vec<ManifestEntry>,
    bytes_done: &mut u64,
    total: u64,
    cancellation: &CancellationToken,
    report: &mut impl FnMut(FlashProgress),
) -> Result<(), String> {
    let mut input = File::open(source).map_err(|error| error.to_string())?;
    let metadata = input.metadata().map_err(|error| error.to_string())?;
    if !metadata.is_file() || metadata.len() > FAT32_MAX_FILE_BYTES {
        return Err(format!("Installer file {name} is not safe for FAT32"));
    }
    let mut output = destination
        .create_file(name)
        .map_err(|error| format!("Could not create FAT32 file {relative}: {error}"))?;
    let mut digest = Sha256::new();
    let mut buffer = vec![0u8; IO_CHUNK];
    let mut copied = 0u64;
    loop {
        if cancellation.is_cancelled() {
            return Err(
                "Operation cancelled; the target contains an incomplete Windows installer".into(),
            );
        }
        let count = input.read(&mut buffer).map_err(|error| error.to_string())?;
        if count == 0 {
            break;
        }
        output
            .write_all(&buffer[..count])
            .map_err(|error| format!("Could not write {relative}: {error}"))?;
        digest.update(&buffer[..count]);
        copied += count as u64;
        *bytes_done += count as u64;
        report(FlashProgress {
            phase: FlashPhase::Writing,
            bytes_done: *bytes_done,
            total_bytes: total,
            bytes_per_second: 0,
            eta_seconds: 0,
        });
    }
    output.flush().map_err(|error| error.to_string())?;
    drop(output);
    manifest.push(ManifestEntry {
        path: relative,
        bytes: copied,
        sha256: hex_digest(&digest.finalize()),
    });
    Ok(())
}

fn verify_manifest(
    disk: &mut File,
    offset: u64,
    length: u64,
    manifest: &[ManifestEntry],
    total: u64,
    cancellation: &CancellationToken,
    report: &mut impl FnMut(FlashProgress),
) -> Result<(), String> {
    let volume = FileSystem::new(
        BufStream::new(PartitionDevice::new(disk, offset, length)),
        FsOptions::new(),
    )
    .map_err(|error| format!("Could not remount FAT32 for readback verification: {error}"))?;
    let root = volume.root_dir();
    let mut verified = 0u64;
    for entry in manifest {
        if cancellation.is_cancelled() {
            return Err("Operation cancelled during installer readback verification".into());
        }
        let mut file = root
            .open_file(&entry.path)
            .map_err(|error| format!("Readback is missing {}: {error}", entry.path))?;
        let mut digest = Sha256::new();
        let mut bytes = 0u64;
        let mut buffer = vec![0u8; IO_CHUNK];
        loop {
            if cancellation.is_cancelled() {
                return Err("Operation cancelled during installer readback verification".into());
            }
            let count = file.read(&mut buffer).map_err(|error| error.to_string())?;
            if count == 0 {
                break;
            }
            digest.update(&buffer[..count]);
            bytes += count as u64;
            verified += count as u64;
            report(FlashProgress {
                phase: FlashPhase::Verifying,
                bytes_done: verified,
                total_bytes: total,
                bytes_per_second: 0,
                eta_seconds: 0,
            });
        }
        if bytes != entry.bytes || hex_digest(&digest.finalize()) != entry.sha256 {
            return Err(format!("Readback verification failed for {}", entry.path));
        }
    }
    drop(root);
    volume
        .unmount()
        .map_err(|error| format!("Could not flush verified FAT32 volume: {error}"))?;
    Ok(())
}

fn fat_relative(path: &Path) -> String {
    path.components()
        .map(|component| component.as_os_str().to_string_lossy())
        .collect::<Vec<_>>()
        .join("/")
}

fn run_cancellable(
    command: &mut Command,
    cancellation: &CancellationToken,
    failure: &str,
) -> Result<(), String> {
    if cancellation.is_cancelled() {
        return Err("Operation cancelled".into());
    }
    let mut child = command
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|error| format!("{failure}: {error}"))?;
    loop {
        if cancellation.is_cancelled() {
            let _ = child.kill();
            let _ = child.wait();
            return Err("Operation cancelled".into());
        }
        match child
            .try_wait()
            .map_err(|error| format!("{failure}: {error}"))?
        {
            Some(status) if status.success() => return Ok(()),
            Some(_) => {
                return Err(format!(
                    "{failure}; the required system tool returned a failure"
                ));
            }
            None => std::thread::sleep(std::time::Duration::from_millis(100)),
        }
    }
}

fn hex_digest(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut output = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        output.push(HEX[(byte >> 4) as usize] as char);
        output.push(HEX[(byte & 0x0f) as usize] as char);
    }
    output
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::OpenOptions;

    #[cfg(target_os = "windows")]
    #[test]
    fn powershell_paths_are_single_quoted_without_expression_expansion() {
        assert_eq!(
            powershell_quote("D:\\images\\win's $iso.iso"),
            "'D:\\images\\win''s $iso.iso'"
        );
    }

    #[test]
    fn mbr_has_one_active_fat32_lba_partition_after_one_mib() {
        let path = std::env::temp_dir().join(format!("boot4bitch-mbr-{}.img", std::process::id()));
        let mut disk = OpenOptions::new()
            .create(true)
            .truncate(true)
            .read(true)
            .write(true)
            .open(&path)
            .unwrap();
        disk.set_len(64 * 1024 * 1024).unwrap();
        prepare_mbr(&mut disk, 100_000).unwrap();
        disk.seek(SeekFrom::Start(0)).unwrap();
        let mut sector = [0u8; 512];
        disk.read_exact(&mut sector).unwrap();
        assert_eq!(sector[510..512], [0x55, 0xaa]);
        assert_eq!(sector[446], 0x80);
        assert_eq!(sector[450], 0x0c);
        assert_eq!(
            u32::from_le_bytes(sector[454..458].try_into().unwrap()),
            PARTITION_START_SECTORS
        );
        assert_eq!(
            u32::from_le_bytes(sector[458..462].try_into().unwrap()),
            100_000
        );
        drop(disk);
        let _ = fs::remove_file(path);
    }

    #[test]
    fn disposable_virtual_disk_formats_fat32_and_reads_back_efi_and_wim_files() {
        let path =
            std::env::temp_dir().join(format!("boot4bitch-fat32-{}.img", std::process::id()));
        let mut disk = OpenOptions::new()
            .create(true)
            .truncate(true)
            .read(true)
            .write(true)
            .open(&path)
            .unwrap();
        let partition_sectors = 1_048_576u32;
        let partition_offset = PARTITION_START_SECTORS as u64 * SECTOR_BYTES;
        let partition_length = partition_sectors as u64 * SECTOR_BYTES;
        disk.set_len(partition_offset + partition_length).unwrap();
        prepare_mbr(&mut disk, partition_sectors).unwrap();
        fatfs::format_volume(
            PartitionDevice::new(&mut disk, partition_offset, partition_length),
            FormatVolumeOptions::new()
                .fat_type(fatfs::FatType::Fat32)
                .bytes_per_sector(SECTOR_BYTES as u16)
                .total_sectors(partition_sectors)
                .volume_label(*b"BOOT4BITCH "),
        )
        .unwrap();
        let volume = FileSystem::new(
            BufStream::new(PartitionDevice::new(
                &mut disk,
                partition_offset,
                partition_length,
            )),
            FsOptions::new(),
        )
        .unwrap();
        let root = volume.root_dir();
        let efi = root.create_dir("EFI").unwrap();
        let boot = efi.create_dir("BOOT").unwrap();
        boot.create_file("BOOTX64.EFI")
            .unwrap()
            .write_all(b"uefi boot app")
            .unwrap();
        let sources = root.create_dir("sources").unwrap();
        sources
            .create_file("install.wim")
            .unwrap()
            .write_all(b"virtual installer WIM")
            .unwrap();
        drop(efi);
        drop(boot);
        drop(sources);
        drop(root);
        volume.unmount().unwrap();
        disk.sync_all().unwrap();

        let volume = FileSystem::new(
            BufStream::new(PartitionDevice::new(
                &mut disk,
                partition_offset,
                partition_length,
            )),
            FsOptions::new(),
        )
        .unwrap();
        let root = volume.root_dir();
        let mut efi = root.open_file("EFI/BOOT/BOOTX64.EFI").unwrap();
        let mut boot_data = Vec::new();
        efi.read_to_end(&mut boot_data).unwrap();
        assert_eq!(boot_data, b"uefi boot app");
        let mut wim = root.open_file("sources/install.wim").unwrap();
        let mut wim_data = Vec::new();
        wim.read_to_end(&mut wim_data).unwrap();
        assert_eq!(wim_data, b"virtual installer WIM");
        drop(efi);
        drop(wim);
        drop(root);
        volume.unmount().unwrap();
        drop(disk);
        let _ = fs::remove_file(path);
    }
}
