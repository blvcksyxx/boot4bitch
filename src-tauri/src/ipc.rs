use crate::{devices, images};
use serde::Serialize;
use std::path::PathBuf;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceDto {
    pub id: String,
    pub identity: String,
    pub model: String,
    pub capacity_bytes: u64,
    pub connection: String,
    pub safe_to_offer: bool,
    pub protection_reason: Option<String>,
    pub requires_unmount: bool,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImageDto {
    pub path: String,
    pub file_name: String,
    pub kind: String,
    pub size_bytes: u64,
    pub validated: bool,
    pub supports_bios: bool,
    pub supports_uefi: bool,
    pub windows_image_bytes: Option<u64>,
    pub writable: bool,
    pub explanation: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FlashPlanDto {
    pub strategy: String,
    pub target_id: String,
    pub target_identity: String,
    pub requires_unmount: bool,
    pub target_capacity_bytes: u64,
    pub image_bytes: u64,
    pub supports_bios: bool,
    pub supports_uefi: bool,
    pub confirmation_required: bool,
}

impl From<devices::BlockDevice> for DeviceDto {
    fn from(device: devices::BlockDevice) -> Self {
        let (safe_to_offer, protection_reason, requires_unmount) = match device.safety {
            devices::SafetyState::RemovableNeedsConfirmation => (true, None, false),
            devices::SafetyState::RemovableMountedNeedsConfirmation => (true, None, true),
            devices::SafetyState::Protected { reason } => (false, Some(reason), false),
        };
        Self {
            id: device.id,
            identity: device.identity,
            model: device.model,
            capacity_bytes: device.capacity_bytes,
            connection: device.connection,
            safe_to_offer,
            protection_reason,
            requires_unmount,
        }
    }
}

impl From<images::ImageCandidate> for ImageDto {
    fn from(image: images::ImageCandidate) -> Self {
        let file_name = image
            .path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| "Image".into());
        let kind = match image.kind {
            images::ImageKind::LinuxHybridIso => "linux_hybrid_iso",
            images::ImageKind::WindowsIso => "windows_iso",
            images::ImageKind::RawImageCandidate => "raw_image_candidate",
            images::ImageKind::UnsupportedIso => "unsupported_iso",
            images::ImageKind::Unknown => "unknown",
        };
        Self {
            path: image.path.to_string_lossy().into_owned(),
            file_name,
            kind: kind.into(),
            size_bytes: image.size_bytes,
            validated: image.validated,
            supports_bios: image.supports_bios,
            supports_uefi: image.supports_uefi,
            windows_image_bytes: image.windows_image_bytes,
            writable: cfg!(any(target_os = "linux", target_os = "windows"))
                && image.validated
                && matches!(
                    image.kind,
                    images::ImageKind::LinuxHybridIso
                        | images::ImageKind::RawImageCandidate
                        | images::ImageKind::WindowsIso
                ),
            explanation: image.explanation,
        }
    }
}

#[tauri::command]
pub fn list_devices() -> Result<Vec<DeviceDto>, String> {
    devices::enumerate()
        .map(|devices| devices.into_iter().map(DeviceDto::from).collect())
        .map_err(|error| error.to_string())
}

#[tauri::command]
pub fn inspect_image(path: String) -> Result<ImageDto, String> {
    if path.is_empty() || path.len() > 4096 || path.chars().any(char::is_control) {
        return Err("Invalid image path".into());
    }
    let candidate =
        images::inspect_path(&PathBuf::from(path)).map_err(|error| error.to_string())?;
    Ok(candidate.into())
}

#[tauri::command]
pub fn plan_flash(image_path: String, target_id: String) -> Result<FlashPlanDto, String> {
    if image_path.is_empty()
        || image_path.len() > 4096
        || image_path.chars().any(char::is_control)
        || target_id.is_empty()
        || target_id.len() > 256
        || target_id.chars().any(char::is_control)
    {
        return Err("Invalid flash planning request".into());
    }
    let image =
        images::inspect_path(&PathBuf::from(image_path)).map_err(|error| error.to_string())?;
    let device = devices::enumerate()
        .map_err(|error| error.to_string())?
        .into_iter()
        .find(|device| device.id == target_id)
        .ok_or_else(|| "Target device disappeared; refresh the device list".to_owned())?;
    let plan = crate::planner::plan_flash(&image, &device).map_err(|error| error.to_string())?;
    let strategy = match plan.strategy {
        crate::planner::FlashStrategy::RawHybridIso => "raw_hybrid_iso",
        crate::planner::FlashStrategy::RawDiskImage => "raw_disk_image",
        crate::planner::FlashStrategy::WindowsInstallerFat32 => "windows_installer_fat32",
    };
    Ok(FlashPlanDto {
        strategy: strategy.into(),
        target_id: plan.target_id,
        target_identity: plan.target_identity,
        requires_unmount: plan.requires_unmount,
        target_capacity_bytes: plan.target_capacity_bytes,
        image_bytes: plan.image_bytes,
        supports_bios: plan.supports_bios,
        supports_uefi: plan.supports_uefi,
        confirmation_required: plan.confirmation_required,
    })
}

#[tauri::command]
pub fn verify_windows_iso_sha256(path: String, expected_sha256: String) -> Result<String, String> {
    if path.is_empty()
        || path.len() > 4096
        || path.chars().any(char::is_control)
        || expected_sha256.len() != 64
        || !expected_sha256.bytes().all(|byte| byte.is_ascii_hexdigit())
    {
        return Err("Enter a 64-character hexadecimal SHA-256 hash.".into());
    }
    let image_path = PathBuf::from(path);
    let image = images::inspect_path(&image_path).map_err(|error| error.to_string())?;
    if image.kind != images::ImageKind::WindowsIso || !image.validated {
        return Err("Select a structurally validated Windows installer ISO first.".into());
    }
    let actual = images::sha256_path(&image_path).map_err(|error| error.to_string())?;
    if actual != expected_sha256.to_ascii_lowercase() {
        return Err(format!("SHA-256 mismatch: the ISO hash is {actual}."));
    }
    Ok(actual)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn image_response_never_claims_validation_or_write_capability() {
        let candidate = images::ImageCandidate {
            path: PathBuf::from("linux.iso"),
            kind: images::ImageKind::UnsupportedIso,
            size_bytes: 42,
            validated: false,
            supports_bios: false,
            supports_uefi: false,
            windows_image_bytes: None,
            explanation: "Not validated".into(),
        };
        let dto = ImageDto::from(candidate);
        assert!(!dto.validated);
        assert!(!dto.writable);
        assert_eq!(dto.kind, "unsupported_iso");
    }
}
