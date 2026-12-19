# Image compatibility

This matrix records current backend support. Image inspection results do not imply that an image can be written to a physical device.

| Image | Inspection | Planned strategy | Current write support |
|---|---|---|---|
| Linux hybrid ISO with valid MBR and El Torito structures | Validated structurally; BIOS/UEFI indicators reported | Raw hybrid image copy | Linux/Windows privileged writer paths and UI integration exist; QEMU boot test is Linux-hosted. Physical USB testing remains pending |
| Raw disk image with a valid MBR/GPT | Partition table and GPT checksums validated | Raw image copy | Linux/Windows privileged writer paths and UI integration exist; QEMU boot test is Linux-hosted. Physical USB testing remains pending |
| Linux ISO without validated hybrid boot structures | Rejected for raw flashing | A verified filesystem-based strategy would be required | Unsupported |
| Windows installer ISO | UEFI loader and install WIM/ESD markers required; ISO SHA-256 must match the value published by Microsoft | MBR/FAT32 UEFI installer media | Linux and Windows writer paths implemented; plan requires a fresh device identity and exact destructive confirmation |
| Windows ISO with `install.wim` over FAT32's 4 GiB per-file limit | Large image detected | Split into FAT32-compatible `.swm` files (`wimlib-imagex` on Linux, DISM on Windows) | Implemented; ESD files exceeding FAT32's limit are rejected with an explanation |
| Windows installer BIOS boot | Not implemented by the FAT32 strategy | Windows BIOS bootstrap installation | Unsupported; planner reports UEFI capability only |
| Unknown, malformed, or unsupported image | Rejected with an explanation | None | Unsupported |

The parser validates image structure and boot indicators; it does not prove compatibility with every firmware implementation. QEMU boots both supported Linux raw writing classifications (hybrid ISO and raw IMG) through virtual USB. A second disposable QEMU/OVMF test creates Windows-style FAT32 installer media and confirms firmware launches `EFI/BOOT/BOOTX64.EFI` and can read `sources/install.wim`. That test uses a synthetic payload and does not claim Windows Setup boot compatibility. These tests are not physical hardware validation.

The integrated download catalog currently includes Ubuntu images from Canonical's official release host with pinned SHA-256 hashes. Windows ISO download is a manual official-page workflow: open [Microsoft's Windows 11 download page](https://www.microsoft.com/en-us/software-download/windows11), download the ISO there, import it into boot4bitch, and enter the SHA-256 Microsoft publishes for that exact ISO. Microsoft's page generates session-bound temporary URLs; boot4bitch does not automate URL resolution or invent a static download URL.
