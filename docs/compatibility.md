# Image compatibility

This matrix records current backend support. Image inspection results do not imply that an image can be written to a physical device.

| Image | Inspection | Planned strategy | Current write support |
|---|---|---|---|
| Linux hybrid ISO with valid MBR and El Torito structures | Validated structurally; BIOS/UEFI indicators reported | Raw hybrid image copy | Linux privileged broker and UI path implemented; QEMU boots a disposable USB image written by the shared verified writer. Physical USB testing remains pending |
| Raw disk image with a valid MBR/GPT | Partition table and GPT checksums validated | Raw image copy | Linux privileged broker and UI path implemented; QEMU boots an IMG copy through the shared verified writer. Physical USB testing remains pending |
| Linux ISO without validated hybrid boot structures | Rejected for raw flashing | A verified filesystem-based strategy would be required | Unsupported |
| Windows installer ISO | Windows markers and `install.wim` size are inspected | Windows-aware UEFI/BIOS installer media | Unsupported on Linux and Windows; planner rejects it |
| Windows ISO with `install.wim` over FAT32's 4 GiB per-file limit | Large image detected | WIM splitting or another firmware-tested layout | Unsupported; no split implementation |
| Unknown, malformed, or unsupported image | Rejected with an explanation | None | Unsupported |

The parser validates image structure and boot indicators; it does not prove compatibility with every firmware implementation. QEMU boots both supported Linux raw writing classifications (hybrid ISO and raw IMG) through virtual USB. This is not physical hardware validation.

The integrated download catalog currently includes Ubuntu images from Canonical's official release host with pinned SHA-256 hashes. Microsoft's current Windows 11 page publishes ISO hashes and short-lived download links, but boot4bitch does not yet implement the interactive session flow required to resolve those links. No static Windows URL is used.
