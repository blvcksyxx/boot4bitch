use crate::Boot4BitchError;
#[cfg(target_os = "linux")]
use std::{fs, path::Path};

#[cfg(target_os = "windows")]
#[path = "windows_devices.rs"]
mod windows_devices;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SafetyState {
    RemovableNeedsConfirmation,
    RemovableMountedNeedsConfirmation,
    Protected { reason: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlockDevice {
    pub id: String,
    pub identity: String,
    pub model: String,
    pub capacity_bytes: u64,
    pub connection: String,
    pub safety: SafetyState,
}

/// Read-only Linux sysfs inventory. This module never opens `/dev` for writing.
#[cfg(target_os = "linux")]
pub fn enumerate() -> Result<Vec<BlockDevice>, Boot4BitchError> {
    enumerate_from(
        Path::new("/sys/block"),
        Path::new("/proc/self/mounts"),
        Path::new("/proc/swaps"),
    )
}

#[cfg(target_os = "linux")]
fn enumerate_from(
    sys_block: &Path,
    mounts_file: &Path,
    swaps_file: &Path,
) -> Result<Vec<BlockDevice>, Boot4BitchError> {
    let mounted_sources = read_device_sources(mounts_file)?;
    let swap_sources = read_device_sources(swaps_file)?;

    let entries =
        fs::read_dir(sys_block).map_err(|error| Boot4BitchError::Io(error.to_string()))?;
    let mut devices = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|error| Boot4BitchError::Io(error.to_string()))?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if !is_disk_name(&name) {
            continue;
        }
        let base = entry.path();
        let sectors = read_number(&base.join("size")).unwrap_or(0);
        let removable = read_number(&base.join("removable")).unwrap_or(0) == 1;
        let model = read_trimmed(&base.join("device/model"))
            .or_else(|| read_trimmed(&base.join("device/name")))
            .unwrap_or_else(|| name.clone());
        let model = model.split_whitespace().collect::<Vec<_>>().join(" ");
        let dev_path = format!("/dev/{name}");
        let related_names = related_block_names(&base)?;
        let mounted = mounted_sources.iter().any(|source| {
            is_disk_or_partition(source, &name)
                || Path::new(source)
                    .file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| related_names.contains(name))
        });
        let active_swap = swap_sources.iter().any(|source| {
            is_disk_or_partition(source, &name)
                || Path::new(source)
                    .file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| related_names.contains(name))
        });
        let system_disk = is_system_disk_mounted(mounts_file, &name, &related_names);
        let identity = read_trimmed(&base.join("dev"))
            .zip(read_number(&base.join("diskseq")))
            .filter(|(_, disk_sequence)| *disk_sequence != 0)
            .map(|(device_number, disk_sequence)| {
                format!(
                    "{device_number}:{}:{disk_sequence}",
                    sectors.saturating_mul(512)
                )
            })
            .unwrap_or_default();
        let safety = if identity.is_empty() || sectors == 0 {
            SafetyState::Protected {
                reason: "Could not positively determine device identity and capacity".into(),
            }
        } else if active_swap {
            SafetyState::Protected {
                reason: "Device contains active swap space".into(),
            }
        } else {
            classify_safety(removable, mounted, system_disk, active_swap)
        };
        let connection =
            read_link_name(&base.join("device/subsystem")).unwrap_or_else(|| "unknown".into());
        devices.push(BlockDevice {
            id: dev_path,
            identity,
            model,
            capacity_bytes: sectors.saturating_mul(512),
            connection,
            safety,
        });
    }
    devices.sort_by(|left, right| left.id.cmp(&right.id));
    Ok(devices)
}

#[cfg(target_os = "linux")]
fn related_block_names(
    disk_sysfs_path: &Path,
) -> Result<std::collections::HashSet<String>, Boot4BitchError> {
    let mut names = std::collections::HashSet::new();
    let mut pending = vec![disk_sysfs_path.to_path_buf()];
    for entry in
        fs::read_dir(disk_sysfs_path).map_err(|error| Boot4BitchError::Io(error.to_string()))?
    {
        let entry = entry.map_err(|error| Boot4BitchError::Io(error.to_string()))?;
        if entry.path().join("partition").is_file() {
            pending.push(entry.path());
        }
    }
    while let Some(block_path) = pending.pop() {
        let Some(name) = block_path.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        if !names.insert(name.to_owned()) {
            continue;
        }
        let holders = block_path.join("holders");
        match fs::read_dir(&holders) {
            Ok(entries) => {
                for entry in entries {
                    let entry = entry.map_err(|error| Boot4BitchError::Io(error.to_string()))?;
                    pending.push(entry.path());
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(Boot4BitchError::Io(error.to_string())),
        }
    }
    Ok(names)
}

#[cfg(target_os = "linux")]
fn read_device_sources(path: &Path) -> Result<Vec<String>, Boot4BitchError> {
    let content =
        fs::read_to_string(path).map_err(|error| Boot4BitchError::Io(error.to_string()))?;
    Ok(content
        .lines()
        .skip(usize::from(path.ends_with("swaps")))
        .filter_map(|line| line.split_whitespace().next())
        .map(|source| {
            let unescaped = source
                .replace("\\040", " ")
                .replace("\\011", "\t")
                .replace("\\012", "\n")
                .replace("\\134", "\\");
            let path = Path::new(&unescaped);
            if path.starts_with("/dev/") {
                fs::canonicalize(path)
                    .unwrap_or_else(|_| path.to_path_buf())
                    .to_string_lossy()
                    .into_owned()
            } else {
                unescaped
            }
        })
        .collect())
}

#[cfg(target_os = "linux")]
pub fn unmount_removable_target(target_id: &str, expected_identity: &str) -> Result<(), String> {
    let selected = enumerate()
        .map_err(|error| error.to_string())?
        .into_iter()
        .find(|device| device.id == target_id)
        .ok_or_else(|| "Target device disappeared".to_owned())?;
    if selected.identity != expected_identity {
        return Err("Target device identity changed; select it again".into());
    }
    if !matches!(
        selected.safety,
        SafetyState::RemovableNeedsConfirmation | SafetyState::RemovableMountedNeedsConfirmation
    ) {
        return Err("Target is protected or its safety could not be established".into());
    }
    let name = Path::new(target_id)
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| "Invalid Linux block device path".to_owned())?;
    if !is_disk_name(name) {
        return Err("Unsupported block device name".into());
    }
    let sysfs_path = Path::new("/sys/block").join(name);
    let related = related_block_names(&sysfs_path).map_err(|error| error.to_string())?;
    let mounts = fs::read_to_string("/proc/self/mounts")
        .map_err(|error| format!("Cannot inspect mounted filesystems: {error}"))?;
    let mut mount_points = mounts
        .lines()
        .filter_map(parse_mount_source_and_path)
        .filter_map(|(source, mount_point)| {
            let source = Path::new(&source);
            let source = fs::canonicalize(source).unwrap_or_else(|_| source.to_path_buf());
            source
                .file_name()
                .and_then(|value| value.to_str())
                .filter(|source_name| related.contains(*source_name))
                .map(|_| mount_point)
        })
        .collect::<Vec<_>>();
    mount_points.sort_by_key(|mount_point| std::cmp::Reverse(mount_point.len()));
    mount_points.dedup();
    for mount_point in mount_points {
        let mount_point = std::ffi::CString::new(mount_point.as_bytes())
            .map_err(|_| "Mount path contains an invalid null byte".to_owned())?;
        let result = unsafe { libc::umount2(mount_point.as_ptr(), 0) };
        if result != 0 {
            return Err(format!(
                "Could not safely unmount target volume: {}",
                std::io::Error::last_os_error()
            ));
        }
    }
    let refreshed = enumerate()
        .map_err(|error| error.to_string())?
        .into_iter()
        .find(|device| device.id == target_id)
        .ok_or_else(|| "Target disappeared while unmounting".to_owned())?;
    if refreshed.identity != expected_identity
        || refreshed.safety != SafetyState::RemovableNeedsConfirmation
    {
        return Err("Target changed or is still in use after unmounting".into());
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn parse_mount_source_and_path(line: &str) -> Option<(String, String)> {
    let mut fields = line.split_whitespace();
    let source = fields.next()?;
    let mount_point = fields.next()?;
    Some((decode_mount_field(source), decode_mount_field(mount_point)))
}

#[cfg(target_os = "linux")]
fn decode_mount_field(value: &str) -> String {
    value
        .replace("\\040", " ")
        .replace("\\011", "\t")
        .replace("\\012", "\n")
        .replace("\\134", "\\")
}

#[cfg(target_os = "linux")]
fn is_disk_or_partition(source: &str, disk_name: &str) -> bool {
    let Some(source_name) = Path::new(source).file_name().and_then(|name| name.to_str()) else {
        return false;
    };
    let Some(suffix) = source_name.strip_prefix(disk_name) else {
        return false;
    };
    suffix.is_empty()
        || suffix.chars().all(|ch| ch.is_ascii_digit())
        || (suffix.starts_with('p')
            && !suffix[1..].is_empty()
            && suffix[1..].chars().all(|ch| ch.is_ascii_digit()))
}

#[cfg(target_os = "linux")]
fn classify_safety(
    removable: bool,
    mounted: bool,
    system_disk: bool,
    active_swap: bool,
) -> SafetyState {
    if system_disk {
        SafetyState::Protected {
            reason: "Contains a mounted running-system partition".into(),
        }
    } else if active_swap {
        SafetyState::Protected {
            reason: "Device contains active swap space".into(),
        }
    } else if mounted && !removable {
        SafetyState::Protected {
            reason: "Device has a mounted filesystem".into(),
        }
    } else if mounted {
        SafetyState::RemovableMountedNeedsConfirmation
    } else if !removable {
        SafetyState::Protected {
            reason: "Device is not positively identified as removable".into(),
        }
    } else {
        SafetyState::RemovableNeedsConfirmation
    }
}

#[cfg(target_os = "linux")]
fn is_system_disk_mounted(
    mounts_file: &Path,
    disk_name: &str,
    related_names: &std::collections::HashSet<String>,
) -> bool {
    let Ok(mounts) = fs::read_to_string(mounts_file) else {
        return true;
    };
    mounts.lines().any(|line| {
        let mut fields = line.split_whitespace();
        let Some(mount_source) = fields.next() else {
            return false;
        };
        let Some(mount_point) = fields.next() else {
            return false;
        };
        let mount_point = mount_point
            .replace("\\040", " ")
            .replace("\\011", "\t")
            .replace("\\012", "\n")
            .replace("\\134", "\\");
        let is_system = matches!(
            mount_point.as_str(),
            "/" | "/boot" | "/boot/efi" | "/usr" | "/var" | "/home" | "/etc" | "/opt"
        );
        if !is_system {
            return false;
        }
        let source_path = Path::new(mount_source);
        let canonical = fs::canonicalize(source_path).unwrap_or_else(|_| source_path.to_path_buf());
        is_disk_or_partition(canonical.to_string_lossy().as_ref(), disk_name)
            || canonical
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| related_names.contains(name))
    })
}

#[cfg(target_os = "linux")]
fn is_disk_name(name: &str) -> bool {
    ["sd", "nvme", "mmcblk", "vd", "xvd"]
        .iter()
        .any(|prefix| name.starts_with(prefix))
}

#[cfg(target_os = "linux")]
fn read_number(path: &Path) -> Option<u64> {
    fs::read_to_string(path).ok()?.trim().parse().ok()
}

#[cfg(target_os = "linux")]
fn read_trimmed(path: &Path) -> Option<String> {
    let value = fs::read_to_string(path).ok()?;
    let value = value.trim();
    (!value.is_empty()).then(|| value.to_owned())
}

#[cfg(target_os = "linux")]
fn read_link_name(path: &Path) -> Option<String> {
    fs::read_link(path)
        .ok()?
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
}

#[cfg(target_os = "windows")]
pub fn enumerate() -> Result<Vec<BlockDevice>, Boot4BitchError> {
    windows_devices::enumerate()
}

#[cfg(all(not(target_os = "linux"), not(target_os = "windows")))]
pub fn enumerate() -> Result<Vec<BlockDevice>, Boot4BitchError> {
    Err(Boot4BitchError::UnsupportedPlatform(
        "Device discovery is not implemented for this platform yet",
    ))
}

#[cfg(test)]
mod tests {
    #[test]
    fn linux_disk_name_filter_excludes_virtual_memory_devices() {
        #[cfg(target_os = "linux")]
        {
            assert!(super::is_disk_name("sda"));
            assert!(super::is_disk_name("nvme0n1"));
            assert!(super::is_disk_name("mmcblk0"));
            assert!(!super::is_disk_name("loop0"));
            assert!(!super::is_disk_name("ram0"));
        }
    }

    #[test]
    fn mounted_removable_device_is_marked_for_confirmed_unmount() {
        #[cfg(target_os = "linux")]
        assert_eq!(
            super::classify_safety(true, true, false, false),
            super::SafetyState::RemovableMountedNeedsConfirmation
        );
    }

    #[test]
    fn linux_inventory_binds_identity_to_disk_sequence_and_fails_closed_without_it() {
        #[cfg(target_os = "linux")]
        {
            let root =
                std::env::temp_dir().join(format!("boot4bitch-diskseq-{}", std::process::id()));
            let sys_block = root.join("sys/block");
            let disk = sys_block.join("sdb");
            std::fs::create_dir_all(disk.join("device")).unwrap();
            std::fs::create_dir_all(disk.join("holders")).unwrap();
            std::fs::write(disk.join("size"), "8\n").unwrap();
            std::fs::write(disk.join("removable"), "1\n").unwrap();
            std::fs::write(disk.join("dev"), "8:16\n").unwrap();
            std::fs::write(disk.join("diskseq"), "12345\n").unwrap();
            std::fs::write(disk.join("device/model"), "Disposable USB\n").unwrap();
            std::os::unix::fs::symlink(root.join("usb"), disk.join("device/subsystem")).unwrap();
            let mounts = root.join("mounts");
            let swaps = root.join("swaps");
            std::fs::write(&mounts, "").unwrap();
            std::fs::write(&swaps, "Filename Type Size Used Priority\n").unwrap();

            let found = super::enumerate_from(&sys_block, &mounts, &swaps).unwrap();
            assert_eq!(found.len(), 1);
            assert_eq!(found[0].identity, "8:16:4096:12345");
            assert_eq!(
                found[0].safety,
                super::SafetyState::RemovableNeedsConfirmation
            );

            std::fs::remove_file(disk.join("diskseq")).unwrap();
            let found = super::enumerate_from(&sys_block, &mounts, &swaps).unwrap();
            assert_eq!(found.len(), 1);
            assert!(found[0].identity.is_empty());
            assert!(matches!(
                found[0].safety,
                super::SafetyState::Protected { .. }
            ));
            let _ = std::fs::remove_dir_all(root);
        }
    }

    #[test]
    fn non_removable_device_is_protected_by_default() {
        #[cfg(target_os = "linux")]
        assert!(matches!(
            super::classify_safety(false, false, false, false),
            super::SafetyState::Protected { .. }
        ));
    }

    #[test]
    fn removable_unmounted_device_still_requires_confirmation() {
        #[cfg(target_os = "linux")]
        assert_eq!(
            super::classify_safety(true, false, false, false),
            super::SafetyState::RemovableNeedsConfirmation
        );
    }

    #[test]
    fn mounted_removable_targets_require_confirmation_and_system_disk_stays_protected() {
        #[cfg(target_os = "linux")]
        {
            assert_eq!(
                super::classify_safety(true, true, false, false),
                super::SafetyState::RemovableMountedNeedsConfirmation
            );
            assert!(matches!(
                super::classify_safety(true, true, true, false),
                super::SafetyState::Protected { .. }
            ));
        }
    }

    #[test]
    fn active_swap_disks_are_always_protected() {
        #[cfg(target_os = "linux")]
        assert!(matches!(
            super::classify_safety(true, false, false, true),
            super::SafetyState::Protected { .. }
        ));
    }

    #[test]
    fn mounted_partition_matching_is_exact_and_understands_p_number_suffixes() {
        #[cfg(target_os = "linux")]
        {
            assert!(super::is_disk_or_partition("/dev/sda1", "sda"));
            assert!(super::is_disk_or_partition("/dev/nvme0n1p12", "nvme0n1"));
            assert!(super::is_disk_or_partition("/dev/mmcblk0", "mmcblk0"));
            assert!(!super::is_disk_or_partition("/dev/sda1", "sdaa"));
            assert!(!super::is_disk_or_partition("/dev/sdaa1", "sda"));
            assert!(!super::is_disk_or_partition("/dev/sdafoo", "sda"));
        }
    }

    #[test]
    fn root_mounts_on_stacked_partitions_protect_the_underlying_drive() {
        #[cfg(target_os = "linux")]
        {
            let path =
                std::env::temp_dir().join(format!("boot4bitch-root-mounts-{}", std::process::id()));
            std::fs::write(
                &path,
                "/dev/dm-0 / ext4 rw 0 0\n/dev/sdb1 /media/usb vfat rw 0 0\n",
            )
            .unwrap();
            let related = std::collections::HashSet::from(["sda".to_owned(), "dm-0".to_owned()]);
            let unrelated = std::collections::HashSet::from(["sdb".to_owned(), "sdb1".to_owned()]);
            assert!(super::is_system_disk_mounted(&path, "sda", &related));
            assert!(!super::is_system_disk_mounted(&path, "sdb", &unrelated));
            let _ = std::fs::remove_file(path);
        }
    }

    #[test]
    fn proc_mount_escape_sequences_are_normalized() {
        #[cfg(target_os = "linux")]
        {
            let path =
                std::env::temp_dir().join(format!("boot4bitch-mounts-{}", std::process::id()));
            std::fs::write(&path, "/dev/sda1 /media/My\\040USB vfat rw 0 0\n").unwrap();
            let sources = super::read_device_sources(&path).unwrap();
            let _ = std::fs::remove_file(&path);
            assert_eq!(sources, vec!["/dev/sda1"]);
        }
    }

    #[test]
    fn mount_records_decode_source_and_mountpoint_fields() {
        #[cfg(target_os = "linux")]
        assert_eq!(
            super::parse_mount_source_and_path("/dev/sdb1 /media/My\\040USB vfat rw 0 0"),
            Some(("/dev/sdb1".into(), "/media/My USB".into()))
        );
    }

    #[test]
    fn stacked_holder_devices_are_related_to_the_physical_disk() {
        #[cfg(target_os = "linux")]
        {
            let root =
                std::env::temp_dir().join(format!("boot4bitch-sysfs-{}", std::process::id()));
            let disk = root.join("sdb");
            let partition = disk.join("sdb1");
            let mapper = root.join("dm-0");
            std::fs::create_dir_all(partition.join("holders")).unwrap();
            std::fs::create_dir_all(mapper.join("holders")).unwrap();
            std::fs::write(partition.join("partition"), "1\n").unwrap();
            std::os::unix::fs::symlink(&mapper, partition.join("holders/dm-0")).unwrap();
            let names = super::related_block_names(&disk).unwrap();
            let _ = std::fs::remove_dir_all(&root);
            assert!(names.contains("sdb"));
            assert!(names.contains("sdb1"));
            assert!(names.contains("dm-0"));
        }
    }
}
