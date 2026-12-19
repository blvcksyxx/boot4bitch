use super::{BlockDevice, SafetyState};
use crate::Boot4BitchError;
use std::mem::size_of;
use windows::{
    Win32::{
        Foundation::{CloseHandle, HANDLE},
        Storage::FileSystem::{
            CreateFileW, FILE_GENERIC_READ, FILE_SHARE_READ, FILE_SHARE_WRITE, FindFirstVolumeW,
            FindNextVolumeW, FindVolumeClose, GetVolumePathNamesForVolumeNameW, OPEN_EXISTING,
        },
        System::{
            IO::DeviceIoControl,
            Ioctl::{
                IOCTL_DISK_GET_LENGTH_INFO, IOCTL_STORAGE_GET_DEVICE_NUMBER,
                IOCTL_STORAGE_GET_HOTPLUG_INFO, IOCTL_STORAGE_QUERY_PROPERTY, STORAGE_HOTPLUG_INFO,
            },
            SystemInformation::GetSystemDirectoryW,
        },
    },
    core::PCWSTR,
};

const STORAGE_BUS_USB: u32 = 7;
const STORAGE_BUS_NVME: u32 = 17;
const MAX_PHYSICAL_DRIVES: u32 = 64;

#[repr(C)]
struct StoragePropertyQuery {
    property_id: u32,
    query_type: u32,
    additional_parameters: [u8; 1],
}

#[repr(C)]
#[derive(Default)]
struct StorageDeviceNumber {
    device_type: u32,
    device_number: u32,
    partition_number: u32,
}

struct DeviceHandle(HANDLE);

impl Drop for DeviceHandle {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

struct VolumeSearch(HANDLE);

impl Drop for VolumeSearch {
    fn drop(&mut self) {
        unsafe {
            let _ = FindVolumeClose(self.0);
        }
    }
}

pub fn enumerate() -> Result<Vec<BlockDevice>, Boot4BitchError> {
    let system_disk = system_disk_number();
    let mounted_disks = mounted_disk_numbers();
    let mut devices = Vec::new();
    for number in 0..MAX_PHYSICAL_DRIVES {
        if let Some(device) = inspect_physical_drive(number, system_disk, mounted_disks.as_ref()) {
            devices.push(device);
        }
    }
    Ok(devices)
}

fn inspect_physical_drive(
    number: u32,
    system_disk: Option<u32>,
    mounted_disks: Option<&std::collections::HashSet<u32>>,
) -> Option<BlockDevice> {
    let path: Vec<u16> = physical_drive_path(number)
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let handle = unsafe {
        CreateFileW(
            PCWSTR(path.as_ptr()),
            FILE_GENERIC_READ.0,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            None,
            OPEN_EXISTING,
            Default::default(),
            None,
        )
        .ok()?
    };
    let handle = DeviceHandle(handle);
    let mut bytes = [0u8; 4096];
    let query = StoragePropertyQuery {
        property_id: 0, // StorageDeviceProperty
        query_type: 0,  // PropertyStandardQuery
        additional_parameters: [0],
    };
    let mut returned = 0u32;
    unsafe {
        DeviceIoControl(
            handle.0,
            IOCTL_STORAGE_QUERY_PROPERTY,
            Some((&query as *const StoragePropertyQuery).cast()),
            size_of::<StoragePropertyQuery>() as u32,
            Some(bytes.as_mut_ptr().cast()),
            bytes.len() as u32,
            Some(&mut returned),
            None,
        )
        .ok()?;
    }
    if returned < 36 {
        return None;
    }
    let bus_type = u32_at(&bytes, 28)?;
    let is_usb = bus_type == STORAGE_BUS_USB;
    let mut hotplug_info = STORAGE_HOTPLUG_INFO {
        Size: size_of::<STORAGE_HOTPLUG_INFO>() as u32,
        ..Default::default()
    };
    let hotplug_supported = unsafe {
        DeviceIoControl(
            handle.0,
            IOCTL_STORAGE_GET_HOTPLUG_INFO,
            None,
            0,
            Some((&mut hotplug_info as *mut STORAGE_HOTPLUG_INFO).cast()),
            size_of::<STORAGE_HOTPLUG_INFO>() as u32,
            Some(&mut returned),
            None,
        )
    }
    .is_ok()
        && (hotplug_info.DeviceHotplug || hotplug_info.MediaHotplug || hotplug_info.MediaRemovable);
    let model = [string_at(&bytes, 12), string_at(&bytes, 16)]
        .into_iter()
        .flatten()
        .filter(|value| !value.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    let serial = string_at(&bytes, 24).filter(|serial| !serial.is_empty());
    let model = if model.is_empty() {
        format!("Physical drive {number}")
    } else {
        model
    };
    let mut length_buffer = [0u8; 8];
    let capacity_bytes = unsafe {
        DeviceIoControl(
            handle.0,
            IOCTL_DISK_GET_LENGTH_INFO,
            None,
            0,
            Some(length_buffer.as_mut_ptr().cast()),
            length_buffer.len() as u32,
            Some(&mut returned),
            None,
        )
        .ok()
    }
    .and_then(|_| i64::from_le_bytes(length_buffer).try_into().ok())
    .unwrap_or(0);
    let mut device_number = StorageDeviceNumber::default();
    unsafe {
        DeviceIoControl(
            handle.0,
            IOCTL_STORAGE_GET_DEVICE_NUMBER,
            None,
            0,
            Some((&mut device_number as *mut StorageDeviceNumber).cast()),
            size_of::<StorageDeviceNumber>() as u32,
            Some(&mut returned),
            None,
        )
        .ok()?;
    }
    let safety = classify_safety(
        device_number.device_number,
        capacity_bytes,
        system_disk,
        mounted_disks,
        is_usb,
        hotplug_supported,
        serial.is_some(),
    );
    Some(BlockDevice {
        id: physical_drive_path(device_number.device_number),
        identity: serial
            .map(|serial| format!("{}:{capacity_bytes}:{serial}", device_number.device_number))
            .unwrap_or_default(),
        model,
        capacity_bytes,
        connection: match bus_type {
            STORAGE_BUS_USB => "USB",
            STORAGE_BUS_NVME => "NVMe",
            1 => "SCSI",
            3 => "ATA",
            _ => "Unknown",
        }
        .into(),
        safety,
    })
}

fn classify_safety(
    device_number: u32,
    capacity_bytes: u64,
    system_disk: Option<u32>,
    mounted_disks: Option<&std::collections::HashSet<u32>>,
    is_usb: bool,
    hotplug_supported: bool,
    identity_valid: bool,
) -> SafetyState {
    if capacity_bytes == 0 || !identity_valid {
        return SafetyState::Protected {
            reason: "Could not positively determine device capacity and stable identity".into(),
        };
    }
    match system_disk {
        None => SafetyState::Protected {
            reason: "Could not positively identify the active Windows system disk".into(),
        },
        Some(system) if system == device_number => SafetyState::Protected {
            reason: "Contains the active Windows system volume".into(),
        },
        Some(_) if mounted_disks.is_none() => SafetyState::Protected {
            reason: "Could not positively inspect mounted Windows volumes".into(),
        },
        Some(_) if !is_usb || !hotplug_supported => SafetyState::Protected {
            reason: "Device is internal or its removable status is ambiguous".into(),
        },
        Some(_) if mounted_disks.is_some_and(|mounted| mounted.contains(&device_number)) => {
            SafetyState::RemovableMountedNeedsConfirmation
        }
        Some(_) => SafetyState::RemovableNeedsConfirmation,
    }
}

fn mounted_disk_numbers() -> Option<std::collections::HashSet<u32>> {
    let mut volume_name = [0u16; 1024];
    let search = unsafe { FindFirstVolumeW(&mut volume_name).ok()? };
    let _search = VolumeSearch(search);
    let mut mounted = std::collections::HashSet::new();

    loop {
        let end = volume_name.iter().position(|unit| *unit == 0)?;
        let mut mount_paths = vec![0u16; 32768];
        let mut returned = 0u32;
        let paths_ok = unsafe {
            GetVolumePathNamesForVolumeNameW(
                PCWSTR(volume_name.as_ptr()),
                Some(&mut mount_paths),
                &mut returned,
            )
        }
        .is_ok();
        if !paths_ok {
            return None;
        }
        if mount_paths.first().is_some_and(|unit| *unit != 0) {
            let mut volume_path = volume_name[..end].to_vec();
            if volume_path.last() == Some(&(b'\\' as u16)) {
                volume_path.pop();
            }
            volume_path.push(0);
            let handle = unsafe {
                CreateFileW(
                    PCWSTR(volume_path.as_ptr()),
                    FILE_GENERIC_READ.0,
                    FILE_SHARE_READ | FILE_SHARE_WRITE,
                    None,
                    OPEN_EXISTING,
                    Default::default(),
                    None,
                )
                .ok()?
            };
            let handle = DeviceHandle(handle);
            let mut number = StorageDeviceNumber::default();
            let mut returned = 0u32;
            unsafe {
                DeviceIoControl(
                    handle.0,
                    IOCTL_STORAGE_GET_DEVICE_NUMBER,
                    None,
                    0,
                    Some((&mut number as *mut StorageDeviceNumber).cast()),
                    size_of::<StorageDeviceNumber>() as u32,
                    Some(&mut returned),
                    None,
                )
                .ok()?;
            }
            mounted.insert(number.device_number);
        }

        match unsafe { FindNextVolumeW(search, &mut volume_name) } {
            Ok(()) => {}
            Err(error) if error.code().0 as u32 == 0x8007_0012 => break,
            Err(_) => return None,
        }
    }
    Some(mounted)
}

fn system_disk_number() -> Option<u32> {
    let mut system_directory = [0u16; 32768];
    let length = unsafe { GetSystemDirectoryW(Some(&mut system_directory)) } as usize;
    if length == 0 || length >= system_directory.len() {
        return None;
    }
    let system_directory = &system_directory[..length];
    let mut volume_root = [0u16; 32768];
    unsafe {
        windows::Win32::Storage::FileSystem::GetVolumePathNameW(
            PCWSTR(system_directory.as_ptr()),
            &mut volume_root,
        )
        .ok()?;
    }
    let root =
        String::from_utf16_lossy(&volume_root[..volume_root.iter().position(|value| *value == 0)?]);
    let drive = root.trim_end_matches(['\\', '/']);
    if drive.len() != 2 || !drive.as_bytes()[0].is_ascii_alphabetic() {
        return None;
    }
    let volume_path: Vec<u16> = volume_device_path(drive)
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let handle = unsafe {
        CreateFileW(
            PCWSTR(volume_path.as_ptr()),
            FILE_GENERIC_READ.0,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            None,
            OPEN_EXISTING,
            Default::default(),
            None,
        )
        .ok()?
    };
    let handle = DeviceHandle(handle);
    let mut number = StorageDeviceNumber::default();
    let mut returned = 0u32;
    unsafe {
        DeviceIoControl(
            handle.0,
            IOCTL_STORAGE_GET_DEVICE_NUMBER,
            None,
            0,
            Some((&mut number as *mut StorageDeviceNumber).cast()),
            size_of::<StorageDeviceNumber>() as u32,
            Some(&mut returned),
            None,
        )
        .ok()?;
    }
    Some(number.device_number)
}

fn physical_drive_path(number: u32) -> String {
    format!(r"\\.\PhysicalDrive{number}")
}

fn volume_device_path(drive: &str) -> String {
    format!(r"\\.\{drive}")
}

fn u32_at(bytes: &[u8], offset: usize) -> Option<u32> {
    Some(u32::from_le_bytes(
        bytes.get(offset..offset + 4)?.try_into().ok()?,
    ))
}

fn string_at(bytes: &[u8], offset_location: usize) -> Option<String> {
    let offset = u32_at(bytes, offset_location)? as usize;
    if offset == 0 || offset >= bytes.len() {
        return None;
    }
    let end = bytes[offset..]
        .iter()
        .position(|byte| *byte == 0)
        .map(|length| offset + length)
        .unwrap_or(bytes.len());
    Some(
        String::from_utf8_lossy(&bytes[offset..end])
            .trim()
            .to_owned(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn physical_drive_paths_use_the_win32_device_namespace() {
        assert_eq!(physical_drive_path(7), r"\\.\PhysicalDrive7");
        assert_eq!(volume_device_path("C:"), r"\\.\C:");
    }

    #[test]
    fn only_positive_external_usb_identity_can_be_offered() {
        let mounted = std::collections::HashSet::from([4]);
        assert_eq!(
            classify_safety(4, 8_000_000_000, Some(0), Some(&mounted), true, true, true),
            SafetyState::RemovableMountedNeedsConfirmation
        );
        assert!(matches!(
            classify_safety(
                0,
                128_000_000_000,
                Some(0),
                Some(&mounted),
                false,
                false,
                true
            ),
            SafetyState::Protected { .. }
        ));
        assert!(matches!(
            classify_safety(4, 8_000_000_000, None, Some(&mounted), true, true, true),
            SafetyState::Protected { .. }
        ));
        assert!(matches!(
            classify_safety(4, 8_000_000_000, Some(0), None, true, true, true),
            SafetyState::Protected { .. }
        ));
        assert_eq!(
            classify_safety(
                4,
                8_000_000_000,
                Some(0),
                Some(&std::collections::HashSet::new()),
                true,
                true,
                true,
            ),
            SafetyState::RemovableNeedsConfirmation
        );
        assert!(matches!(
            classify_safety(4, 0, Some(0), Some(&mounted), true, true, true),
            SafetyState::Protected { .. }
        ));
    }
}
