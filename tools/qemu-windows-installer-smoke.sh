#!/usr/bin/env bash
set -euo pipefail

repo_root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
temp_root=$(mktemp -d "${TMPDIR:-/tmp}/boot4bitch-windows-uefi.XXXXXX")
qemu_pid=''
cleanup() {
  if [[ -n "$qemu_pid" ]] && kill -0 "$qemu_pid" 2>/dev/null; then
    kill "$qemu_pid" 2>/dev/null || true
    wait "$qemu_pid" 2>/dev/null || true
  fi
  rm -rf "$temp_root"
}
trap cleanup EXIT

for tool in 7z xorriso qemu-system-x86_64; do
  command -v "$tool" >/dev/null || { printf 'Missing required tool: %s\n' "$tool" >&2; exit 2; }
done
command -v wimlib-imagex >/dev/null || { echo 'Missing required tool: wimlib-imagex (wimtools package)' >&2; exit 2; }

efi_code="$repo_root/tools/efi-smoke/target/x86_64-unknown-uefi/release/BOOTX64.efi"
if [[ ! -f "$efi_code" ]]; then
  cargo build --manifest-path "$repo_root/tools/efi-smoke/Cargo.toml" --target x86_64-unknown-uefi --release
  efi_code="$repo_root/tools/efi-smoke/target/x86_64-unknown-uefi/release/BOOTX64.efi"
fi

ovmf_code=${BOOT4BITCH_OVMF_CODE:-}
ovmf_vars=${BOOT4BITCH_OVMF_VARS:-}
if [[ -z "$ovmf_code" ]]; then
  for candidate in /usr/share/OVMF/OVMF_CODE_4M.fd /usr/share/OVMF/OVMF_CODE.fd /usr/share/edk2/x64/OVMF_CODE.4m.fd; do
    if [[ -f "$candidate" ]]; then ovmf_code=$candidate; break; fi
  done
fi
if [[ -z "$ovmf_vars" ]]; then
  for candidate in /usr/share/OVMF/OVMF_VARS_4M.fd /usr/share/OVMF/OVMF_VARS.fd /usr/share/edk2/x64/OVMF_VARS.4m.fd; do
    if [[ -f "$candidate" ]]; then ovmf_vars=$candidate; break; fi
  done
fi
if [[ ! -f "$ovmf_code" || ! -f "$ovmf_vars" ]]; then
  echo 'OVMF firmware files were not found. Install the ovmf package.' >&2
  exit 2
fi

mkdir -p "$temp_root/iso/EFI/BOOT" "$temp_root/iso/sources"
cp "$efi_code" "$temp_root/iso/EFI/BOOT/BOOTX64.EFI"
printf 'Disposable Windows installer payload for UEFI smoke test\n' > "$temp_root/iso/sources/install.wim"
xorriso -as mkisofs -iso-level 3 -J -r -o "$temp_root/windows-installer.iso" "$temp_root/iso" >/dev/null 2>&1
if [[ -n "${BOOT4BITCH_WINDOWS_ISO_OUTPUT:-}" ]]; then
  cp "$temp_root/windows-installer.iso" "$BOOT4BITCH_WINDOWS_ISO_OUTPUT"
fi
cargo run --quiet --manifest-path "$repo_root/Cargo.toml" -p boot4bitch --no-default-features --example windows_installer_virtual -- "$temp_root/windows-installer.iso" "$temp_root/windows-installer-usb.img"

cp "$ovmf_vars" "$temp_root/OVMF_VARS.fd"
qemu-system-x86_64 \
  -machine q35,accel=tcg \
  -m 512 \
  -nodefaults \
  -display none \
  -serial none \
  -monitor none \
  -drive if=pflash,format=raw,readonly=on,file="$ovmf_code" \
  -drive if=pflash,format=raw,file="$temp_root/OVMF_VARS.fd" \
  -device qemu-xhci,id=xhci \
  -drive if=none,format=raw,id=installer,file="$temp_root/windows-installer-usb.img" \
  -device usb-storage,bus=xhci.0,drive=installer,bootindex=1 \
  -chardev file,id=debug,path="$temp_root/uefi-debug.log" \
  -device isa-debugcon,iobase=0x402,chardev=debug \
  >"$temp_root/qemu.log" 2>&1 &
qemu_pid=$!

booted=false
for _ in $(seq 1 30); do
  if grep -q 'boot4bitch-efi-ok' "$temp_root/uefi-debug.log" 2>/dev/null; then
    booted=true
    break
  fi
  if ! kill -0 "$qemu_pid" 2>/dev/null; then break; fi
  sleep 1
done
if [[ "$booted" != true ]]; then
  cat "$temp_root/qemu.log" >&2 || true
  cat "$temp_root/uefi-debug.log" >&2 || true
  echo 'UEFI firmware did not launch EFI/BOOT/BOOTX64.EFI and verify sources/install.wim.' >&2
  exit 1
fi
echo 'Disposable FAT32 installer media reached the UEFI fallback loader and exposed install.wim.'

# Exercise the same supported Linux WIM split tool with a real, small WIM and a
# small part limit so CI verifies split output without creating multi-gigabyte data.
mkdir -p "$temp_root/wim-source" "$temp_root/wim-parts"
dd if=/dev/urandom of="$temp_root/wim-source/payload.bin" bs=1M count=8 status=none
wimlib-imagex capture "$temp_root/wim-source" "$temp_root/split-test.wim" smoke --compress=none --check
wimlib-imagex split "$temp_root/split-test.wim" "$temp_root/wim-parts/install.swm" 1 --check
test -f "$temp_root/wim-parts/install.swm"
test -f "$temp_root/wim-parts/install2.swm"
echo 'wimlib-imagex split produced multiple verified FAT32-sized SWM parts.'
