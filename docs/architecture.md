# Architecture and implementation plan

## Current implementation status

The repository contains a Tauri 2 shell, typed commands for inventory/inspection/planning and downloads, Linux and Windows inventory code, structural image inspection, an official Ubuntu download manager, and a platform-independent raw writer. Linux additionally has a narrow `pkexec` helper protocol wired to UI progress/cancel events. The Windows inventory is read-only; Windows privileged writing and Windows installer creation are not implemented.

## Planned components

```text
Svelte UI
  └─ typed Tauri IPC (strict request/response DTOs)
       ├─ image inspection and flash planner (unprivileged)
       ├─ download manager and SHA-256 verification
       └─ privileged operation broker (narrow, audited protocol)
            ├─ Linux backend (block device APIs; raw hybrid ISO/IMG)
            └─ Windows backend (inventory only; writer remains a release blocker)
```

Domain logic stays platform-independent. Platform backends provide device inventory and narrow disk operations. Strategy selection is explicit and based on validated image metadata. Unsupported configurations return a structured explanation; they never fall through to raw copying.

## Safety boundaries

- Running-system disks and disks with mounted system partitions are always protected.
- Internal and ambiguous devices are protected by default. A removable flag alone is not sufficient authorization.
- A destructive operation must require a separate explicit confirmation that names the device and capacity.
- Device identity and capacity must be revalidated immediately before opening for write; removal/replacement invalidates consent.
- Linux identity includes the kernel `diskseq`; the helper checks `BLKGETDISKSEQ` on the opened block handle and fails closed when the kernel does not support it.
- The UI must not send shell commands. Privileged operations use typed, allowlisted requests.
- Target partitions must be unmounted safely; writes must flush buffers and release handles.
- Cancellation must stop at a strategy-defined safe boundary and incomplete operations must never report success.
- Verification must match the strategy and report exact failures.
- Destructive tests run only against disposable virtual disks and image files.

## Remaining implementation sequence

1. Implement and validate the Windows privileged broker with typed requests, device identity/capacity revalidation, safe volume handling, cancellation, and read-back verification.
2. Implement Windows-aware installer preparation, including WIM splitting or a firmware-verified layout, then test BIOS/UEFI bootability in QEMU.
3. Integrate Microsoft's official ISO link resolution and SHA-256 verification. The current Microsoft page has verified hashes, but its downloads require a live session flow.
4. Build and inspect AppImage/NSIS artifacts from the tagged release workflow; the AUR `PKGBUILD` and `.SRCINFO` are present, but AUR publication is not configured.
5. Keep the green native Linux and Windows GitHub Actions workflows passing as implementation changes land.
6. Complete physical USB validation with explicit user authorization and record the observed hardware/firmware results.

## Release gate

v1.0.0 is not ready until Linux and Windows builds, Windows strategy implementation, safety tests, virtual disk tests, Windows and Linux strategy bootability tests, packages, and required manual hardware tests are complete. QEMU currently covers the two Linux raw write classifications only and does not establish physical hardware compatibility. The public repository exists, but no release has been published.
