# Changelog

## 1.0.0-rc.1 - 2026-12-19

- Add Linux and Windows device discovery and privileged raw ISO/IMG writing with device identity checks, system disk protection, exclusive access, cancellation, and readback verification.
- Add Windows UEFI installer USB creation on Linux and Windows, with FAT32 preparation, EFI files, and oversized `install.wim` splitting through wimlib or DISM.
- Add image inspection and strategy planning, verified Ubuntu downloads, local Windows ISO import, and Windows ISO SHA-256 verification.
- Add the desktop flash workflow, progress/cancellation, English and Russian localization, and safety-gated Flash action.
- Add Arch package, Linux AppImage, and Windows NSIS release packaging with per-package SHA-256 checksums.
- Validate raw writing and booting with disposable QEMU/OVMF virtual disks. Genuine Arch Linux and Ubuntu images booted in the validation environment; Windows installer CI uses synthetic media.

### Known validation limits

- Physical USB testing has not been performed. No physical disk was accessed during release preparation.
- A genuine Microsoft Windows 11 ISO was unavailable. Actual Windows Setup boot and split-WIM Setup bootability remain unverified; synthetic UEFI media and WIM splitting are covered by CI.
- Microsoft's Windows ISO workflow is manual: download from its official page, import locally, then verify the published SHA-256. The app does not resolve Microsoft's session-generated download URLs.
