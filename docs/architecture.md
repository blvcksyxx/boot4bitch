# Architecture and implementation plan

## Current implementation status

The repository contains a Tauri 2 shell, typed commands for inventory/inspection/planning and downloads, Linux and Windows inventory code, structural image inspection, an official Ubuntu download manager, and a platform-independent raw writer. Linux uses a narrow `pkexec` helper; Windows launches a narrow UAC-elevated broker. Both stream progress and cancellation to the UI. Windows installer preparation uses a shared FAT32 writer with host-specific ISO extraction and WIM splitting.

## Planned components

```text
Svelte UI
  └─ typed Tauri IPC (strict request/response DTOs)
       ├─ image inspection and flash planner (unprivileged)
       ├─ download manager and SHA-256 verification
       └─ privileged operation broker (narrow, audited protocol)
            ├─ Linux backend (exclusive block device; raw hybrid ISO/IMG and FAT32 Windows installer)
            └─ Windows backend (exclusive PhysicalDrive; raw ISO/IMG and FAT32 Windows installer)
```

Domain logic stays platform-independent. Platform backends provide device inventory and narrow disk operations. Strategy selection is explicit and based on validated image metadata. Unsupported configurations return a structured explanation; they never fall through to raw copying.

## Safety boundaries

- Running-system disks and disks with mounted system partitions are always protected.
- Internal and ambiguous devices are protected by default. A removable flag alone is not sufficient authorization.
- A destructive operation must require a separate explicit confirmation that names the device and capacity.
- Device identity and capacity must be revalidated immediately before opening for write; removal/replacement invalidates consent.
- Linux identity includes the kernel `diskseq`; the helper checks `BLKGETDISKSEQ` on the opened block handle and fails closed when the kernel does not support it.
- The UI must not send shell commands. Privileged operations use typed, allowlisted requests.
- Target volumes must be locked and dismounted safely; writes must flush buffers and release handles.
- Cancellation must stop at a strategy-defined safe boundary and incomplete operations must never report success.
- Verification must match the strategy and report exact failures.
- Destructive tests run only against disposable virtual disks and image files.

## Remaining release work

1. Validate Windows installer creation against a real Windows ISO and supported Windows machines. QEMU currently verifies FAT32 layout, UEFI fallback loading, and presence of the installer image using a synthetic payload, not Windows Setup itself.
2. Obtain Windows ISOs from [Microsoft's official download page](https://www.microsoft.com/en-us/software-download/windows11), then import them locally and compare their SHA-256 with Microsoft's published value. There is no supported stable download-link API; the app does not automate the page's session-bound temporary URL flow.
3. Complete physical USB validation with explicit user authorization and record observed hardware/firmware results.

## Release gate

v1.0.0 is not ready until Linux and Windows builds, supported Windows ISO validation, safety tests, virtual disk tests, Windows and Linux strategy bootability tests, packages, and required manual hardware tests are complete. No physical-disk or physical USB tests have been performed. The public repository exists, but no release has been published.
