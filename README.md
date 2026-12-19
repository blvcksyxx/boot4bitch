# boot4bitch

[github.com/blvcksyxx/boot4bitch](https://github.com/blvcksyxx/boot4bitch)

boot4bitch is a safety-focused desktop application for preparing bootable Linux and Windows installation media. It uses Rust, Tauri 2, Svelte, and TypeScript. **v1.0.0-rc.1 is a prerelease candidate**; see its release notes for validation limits.

## Implemented

- Tauri 2 desktop shell and typed command DTOs for device inventory, image inspection, and flash planning.
- Read-only Linux and Windows device inventory backends. Linux inventory protects mounted disks and active swap devices; Windows inventory protects the system disk and uses conservative classification.
- ISO/raw image inspection for supported structures, including GPT validation, hybrid Linux indicators, El Torito entries, and Windows image markers.
- A planner that selects raw writing for validated hybrid Linux ISOs and validated raw disk images, and FAT32 UEFI installer preparation for structurally validated Windows ISOs.
- Official Ubuntu image catalog entries with pinned SHA-256 values, HTTPS publisher checks, resumable downloads, cancellation, and hash verification.
- Linux and Windows privileged brokers for disk writing. Both recheck identity and capacity, reject system/internal/ambiguous devices, require an exact device-and-capacity confirmation, claim the target exclusively, support cancellation, and report success only after read-back verification. The Windows broker runs through UAC and locks/dismounts target volumes before writing.
- Windows installer creation on Linux and Windows: prepare an MBR/FAT32 UEFI volume, extract the ISO, copy EFI/setup files, split oversized `install.wim` files, and verify copied files by SHA-256 readback. Linux requires 7-Zip and wimlib for extraction and WIM splitting; Windows uses Mount-DiskImage and DISM.
- A local Windows ISO import flow that requires the user to compare its SHA-256 with the value on Microsoft's official download page. The app does not resolve the page's temporary download URLs or download Windows ISOs.
- Tauri flash progress and cancellation events, with the Flash button gated on a validated image, supported strategy, safe current target, matching identity/capacity, and a current flash plan.
- English and Russian UI catalogs, theme switching, native file selection, automatic device refresh, download status, and a flash plan preview.
- Native Linux/Windows Rust and desktop CI, frontend checks, and disposable QEMU tests for Linux raw writing and Windows installer UEFI media preparation. Genuine Arch Linux and Ubuntu images have booted in QEMU. The Windows QEMU test exercises generated FAT32 media and the fallback EFI path with a test loader; it does not boot Windows Setup itself.

## Known validation limits

- Microsoft requires the user to obtain the ISO from its official page. boot4bitch deliberately does not automate resolution of session-generated, temporary URLs; import the ISO and verify it against the official SHA-256 shown there.
- Physical USB tests have not been performed. They require explicit authorization and suitable disposable hardware.
- Actual Windows Setup boot from a genuine Microsoft ISO, including setup with a split `install.wim`, remains unverified. CI uses synthetic Windows installer media.
- The root `PKGBUILD` and `packaging/arch/.SRCINFO` prepare the `boot4bitch-git` AUR package; publication to the AUR remains separate from this GitHub release.

See [the compatibility matrix](docs/compatibility.md), [architecture and safety notes](docs/architecture.md), and [manual test checklist](docs/manual-testing.md).

## Development

Requirements: Rust stable, Node.js 22 or newer, npm, and Tauri v2 desktop prerequisites for the host platform.

```sh
npm ci
cargo fmt --all -- --check
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
npm run check
npm run build
npm run tauri dev
```

The QEMU smoke test additionally requires `qemu-system-x86_64`, `ripgrep`, GRUB utilities, `xorriso`, `cpio`, `gzip`, and a readable Linux kernel image. On GitHub Actions, the workflow installs `linux-image-generic` for this test. It writes and boots both the generated hybrid ISO and an identical raw IMG copy using disposable regular disk files:

```sh
tools/qemu-boot-smoke.sh
```

The Windows installer media smoke test requires `7z`, `wimlib-imagex`, `xorriso`, QEMU, OVMF, and the `x86_64-unknown-uefi` Rust target. It creates a synthetic installer ISO, a disposable file-backed USB image, and verifies `.swm` splitting with a small valid WIM:

```sh
rustup target add x86_64-unknown-uefi
tools/qemu-windows-installer-smoke.sh
```

It writes only a regular virtual disk image under the ignored `work/` directory. Do not run destructive operations against a physical disk without explicit authorization.

## License

MIT. See [LICENSE](LICENSE).
