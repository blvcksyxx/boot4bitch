use crate::{devices, images};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FlashStrategy {
    RawHybridIso,
    RawDiskImage,
    WindowsInstallerFat32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FlashPlan {
    pub strategy: FlashStrategy,
    pub image_bytes: u64,
    pub target_id: String,
    pub target_identity: String,
    pub requires_unmount: bool,
    pub target_capacity_bytes: u64,
    pub supports_bios: bool,
    pub supports_uefi: bool,
    pub confirmation_required: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlanError {
    ProtectedTarget(String),
    ImageNotValidated(String),
    TargetTooSmall { image_bytes: u64, target_bytes: u64 },
    UnsupportedImage(String),
}

impl std::fmt::Display for PlanError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::ProtectedTarget(reason) => write!(f, "Target is protected: {reason}"),
            Self::ImageNotValidated(reason) => write!(f, "Image is not validated: {reason}"),
            Self::TargetTooSmall {
                image_bytes,
                target_bytes,
            } => write!(
                f,
                "Image size ({image_bytes} bytes) exceeds target capacity ({target_bytes} bytes)"
            ),
            Self::UnsupportedImage(reason) => f.write_str(reason),
        }
    }
}

impl std::error::Error for PlanError {}

pub fn plan_flash(
    image: &images::ImageCandidate,
    target: &devices::BlockDevice,
) -> Result<FlashPlan, PlanError> {
    if let devices::SafetyState::Protected { reason } = &target.safety {
        return Err(PlanError::ProtectedTarget(reason.clone()));
    }
    if target.identity.is_empty() {
        return Err(PlanError::ProtectedTarget(
            "Device identity could not be validated".into(),
        ));
    }
    let minimum_target_bytes = if image.kind == images::ImageKind::WindowsIso {
        image.size_bytes.saturating_add(64 * 1024 * 1024)
    } else {
        image.size_bytes
    };
    if minimum_target_bytes > target.capacity_bytes {
        return Err(PlanError::TargetTooSmall {
            image_bytes: minimum_target_bytes,
            target_bytes: target.capacity_bytes,
        });
    }
    let strategy = match image.kind {
        images::ImageKind::LinuxHybridIso if image.validated => FlashStrategy::RawHybridIso,
        images::ImageKind::RawImageCandidate if image.validated => FlashStrategy::RawDiskImage,
        images::ImageKind::WindowsIso if image.validated => FlashStrategy::WindowsInstallerFat32,
        images::ImageKind::WindowsIso => {
            return Err(PlanError::ImageNotValidated(image.explanation.clone()));
        }
        images::ImageKind::LinuxHybridIso | images::ImageKind::RawImageCandidate => {
            return Err(PlanError::ImageNotValidated(image.explanation.clone()));
        }
        images::ImageKind::UnsupportedIso | images::ImageKind::Unknown => {
            return Err(PlanError::UnsupportedImage(image.explanation.clone()));
        }
    };
    Ok(FlashPlan {
        strategy,
        image_bytes: image.size_bytes,
        target_id: target.id.clone(),
        target_identity: target.identity.clone(),
        requires_unmount: target.safety == devices::SafetyState::RemovableMountedNeedsConfirmation,
        target_capacity_bytes: target.capacity_bytes,
        supports_bios: image.supports_bios && strategy != FlashStrategy::WindowsInstallerFat32,
        supports_uefi: image.supports_uefi,
        confirmation_required: true,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_device(safety: devices::SafetyState, capacity_bytes: u64) -> devices::BlockDevice {
        devices::BlockDevice {
            id: "/dev/test-drive".into(),
            identity: "9:1:2048".into(),
            model: "Disposable test drive".into(),
            capacity_bytes,
            connection: "virtual".into(),
            safety,
        }
    }

    #[test]
    fn validated_hybrid_linux_iso_plans_raw_write_with_confirmation() {
        let image = images::ImageCandidate {
            path: "installer.iso".into(),
            kind: images::ImageKind::LinuxHybridIso,
            size_bytes: 1024,
            validated: true,
            supports_bios: true,
            supports_uefi: true,
            windows_image_bytes: None,
            explanation: "Hybrid ISO verified".into(),
        };
        let target = test_device(devices::SafetyState::RemovableNeedsConfirmation, 2048);
        let plan = plan_flash(&image, &target).unwrap();
        assert_eq!(plan.strategy, FlashStrategy::RawHybridIso);
        assert!(plan.confirmation_required);
    }

    #[test]
    fn protected_target_is_never_plannable() {
        let image = images::ImageCandidate {
            path: "installer.iso".into(),
            kind: images::ImageKind::LinuxHybridIso,
            size_bytes: 512,
            validated: true,
            supports_bios: true,
            supports_uefi: false,
            windows_image_bytes: None,
            explanation: "Validated".into(),
        };
        let target = test_device(
            devices::SafetyState::Protected {
                reason: "system disk".into(),
            },
            2048,
        );
        assert!(matches!(
            plan_flash(&image, &target),
            Err(PlanError::ProtectedTarget(_))
        ));
    }

    #[test]
    fn validated_windows_installer_iso_selects_fat32_strategy() {
        let image = images::ImageCandidate {
            path: "windows.iso".into(),
            kind: images::ImageKind::WindowsIso,
            size_bytes: 512,
            validated: true,
            supports_bios: false,
            supports_uefi: true,
            windows_image_bytes: Some(4_300_000_000),
            explanation: "Windows ISO".into(),
        };
        let target = test_device(
            devices::SafetyState::RemovableNeedsConfirmation,
            8_000_000_000,
        );
        assert_eq!(
            plan_flash(&image, &target).unwrap().strategy,
            FlashStrategy::WindowsInstallerFat32
        );
    }
}
