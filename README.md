# boot4bitch

[github.com/blvcksyxx/boot4bitch](https://github.com/blvcksyxx/boot4bitch)

boot4bitch is a safety-focused desktop application for preparing bootable Linux and Windows installation media. It uses Rust, Tauri 2, Svelte, and TypeScript. The repository is under active development and is **not a v1.0.0 release candidate**.

## Implemented

- Tauri 2 desktop shell and typed command DTOs for device inventory, image inspection, and flash planning.
- Read-only Linux and Windows device inventory backends. Linux inventory protects mounted disks and active swap devices; Windows inventory protects the system disk and uses conservative classification.
- ISO/raw image inspection for supported structures, including GPT validation, hybrid Linux indicators, El Torito entries, and Windows image markers.
- A planner that selects raw writing for validated hybrid Linux ISOs and validated raw disk images. Windows ISOs are rejected because a Windows-aware creation strategy is not implemented.
- Official Ubuntu image catalog entries with pinned SHA-256 values, HTTPS publisher checks, resumable downloads, cancellation, and hash verification.
- A Linux-only privileged broker for raw hybrid ISO/IMG writes. It rechecks device identity and capacity, rejects system/internal/ambiguous devices, requires an exact device-and-capacity confirmation, safely unmounts removable partitions, opens the block device exclusively, and reports success only after flush and read-back SHA-256 verification.
- Tauri flash progress and cancellation events, with the Flash button gated on a validated image, supported strategy, safe current target, matching identity/capacity, and a current flash plan.
- English and Russian UI catalogs, theme switching, native file selection, automatic device refresh, download status, and a flash plan preview.
- Green native Linux/Windows Rust and desktop builds, frontend checks, and disposable QEMU USB bootability tests for both supported Linux raw writing strategies.

## Release blockers

- Windows has no privileged writer or installer media strategy yet; Windows ISO creation, including `install.wim` splitting, is rejected.
- The Windows 11 page publishes language-specific SHA-256 values and short-lived download links. Automated downloading is not wired because Microsoft's link generation requires its live page session and attestation flow; boot4bitch does not invent a static URL.
- The root `PKGBUILD` and `packaging/arch/.SRCINFO` prepare the `boot4bitch-git` AUR package; publication to the AUR remains pending.
- Physical USB tests have not been performed. They require explicit authorization and suitable disposable hardware.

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

It writes only a regular virtual disk image under the ignored `work/` directory. Do not run destructive operations against a physical disk without explicit authorization.

## License

MIT. See [LICENSE](LICENSE).
