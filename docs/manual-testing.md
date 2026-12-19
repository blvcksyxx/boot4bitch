# Physical USB validation checklist

Physical-media tests are destructive and have not been performed. Run this checklist only after the operator explicitly authorizes writing the named USB device. A connected device alone is not authorization.

## Before connecting or selecting the USB

- [ ] Back up anything needed from the USB; flashing erases its partition table and contents.
- [ ] Record the machine, application version, operating system, firmware mode, image filename, expected SHA-256, and test objective.
- [ ] Keep a separate view of the running system disk and confirm its model and capacity. Never infer the target by drive letter or device number alone.
- [ ] Connect only the test USB for this run. Disconnect other removable storage and external disks where practical.
- [ ] In boot4bitch, refresh device discovery. Match the displayed USB model and capacity to the physical label and the operating system's disk inventory.
- [ ] Confirm the running system disk is marked protected and is not selectable. Confirm internal, system-volume, active-swap, mounted non-removable, ambiguous, and identity-incomplete devices are protected.
- [ ] If the displayed model, capacity, connection type, or protected state is unexpected, stop. Do not try to override safety checks.

## Identity and authorization gate

- [ ] Select the intended USB and read its stable identity and capacity back from the UI. Record the displayed model and capacity.
- [ ] Type the exact destructive confirmation shown by the UI. Check the target one final time before approving the OS authorization prompt.
- [ ] If the USB is unplugged, replugged, replaced, or changes identity/capacity at any point before writing, verify the operation aborts and requires a fresh selection and confirmation.
- [ ] If authorization is canceled, verify that no write starts.
- [ ] Do not proceed if the selected device differs from the explicitly authorized device.

## Linux hybrid ISO and raw IMG

- [ ] Use a known-good Linux hybrid ISO and a separately prepared raw IMG. Record and independently verify each input hash.
- [ ] For each image, confirm inspection chooses the expected raw strategy and firmware support is reported accurately.
- [ ] Flash the ISO, wait for readback verification to complete, and record the reported digest. Boot the USB in UEFI; test BIOS only if the image inspection reports BIOS support and the machine provides legacy firmware.
- [ ] Repeat for the raw IMG. Confirm the written prefix matches the image and the remaining USB capacity is handled as documented for that image's partition table.
- [ ] Cancel one disposable run during writing and another during verification. Confirm cancellation is reported, the target is treated as incomplete, and success is never shown.

## Windows 11 installer ISO

- [ ] Download the ISO from [Microsoft's official Windows 11 download page](https://www.microsoft.com/en-us/software-download/windows11). Record the exact ISO edition, language, architecture, and Microsoft-published SHA-256 for that download.
- [ ] Import the local ISO, enter the published SHA-256, and confirm the displayed verification succeeds. Change one checksum character and confirm flashing remains disabled or the operation is rejected.
- [ ] Confirm the plan is the documented UEFI/FAT32 installer strategy. Confirm BIOS support is not advertised.
- [ ] Use a disposable target with enough room for the extracted installer plus partition overhead. Confirm FAT32 preparation, EFI fallback files, and `sources` files are present after writing.
- [ ] If `install.wim` exceeds FAT32's per-file size limit, verify the media contains sequential `.swm` parts, no over-limit `install.wim`, and the full contents can be read. If an oversized `install.esd` is present, verify the app stops with the documented unsupported-file explanation.
- [ ] Boot the USB in UEFI and confirm actual Windows Setup starts. Proceed only as far as the first setup screen; do not install Windows on the test machine.
- [ ] Repeat Setup boot with an ISO whose WIM was split by the selected host's supported tool (wimlib on Linux, DISM on Windows). Record which host and tool version were used.

## After every run

- [ ] Confirm the application reports completion only after flushing and readback verification.
- [ ] Confirm cancellation, write errors, device removal, and failed verification do not report success.
- [ ] Re-enumerate devices and confirm the USB remains correctly identified. Check that the system disk was not modified.
- [ ] Record firmware settings, boot result, target model/capacity, image digest, partition layout, tool versions, operation outcome, and any error text. Keep logs free of unrelated personal data.
- [ ] Stop immediately and preserve logs if any protection check, identity revalidation, privilege prompt, cancellation, or verification result differs from expectations.

## Current validation status

The following genuine Linux images were checked against their publishers' SHA-256 values, written through the shared raw image writer to disposable virtual USB disk files, readback-verified, and booted with QEMU/OVMF:

- Arch Linux `2026.12.01` — `f8afaefe7db7f33017f6b510526f565867b4482977c68e8b2d3b6471f274f468`; boot reached the Arch live initramfs and mounted its root image. [Official Arch download page](https://archlinux.org/download/).
- Ubuntu Server `26.04.1` — `cc8a95cde20f6ced61a322420de00f10cc3c90ced545daa46cb9c1a117f1d927`; boot reached the live installer environment and initialized its live session. [Official Ubuntu 26.04 release files](https://releases.ubuntu.com/26.04/).

CI additionally covers disposable Linux ISO/IMG boot paths, Windows-style FAT32/UEFI installer layout, and WIM splitting. Its Windows installer image is synthetic. A genuine Microsoft ISO was not available for this validation, so actual Windows Setup boot and splitting against a genuine ISO remain unverified. Physical USB validation has not been performed and requires operator authorization for the specific device and test.
