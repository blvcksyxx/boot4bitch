#!/bin/sh
set -eu

repo_root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
work_dir="$repo_root/work/qemu-boot"
iso_root="$work_dir/iso-root"
init_root="$work_dir/init-root"

for tool in grub-mkrescue xorriso qemu-system-x86_64 timeout truncate as ld cpio gzip cargo rg; do
    if ! command -v "$tool" >/dev/null 2>&1; then
        printf 'Missing required tool: %s\n' "$tool" >&2
        exit 2
    fi
done
kernel=${BOOT4BITCH_TEST_KERNEL:-/boot/vmlinuz-linux}
if [ ! -r "$kernel" ]; then
    if [ -r /boot/vmlinuz ]; then
        kernel=/boot/vmlinuz
    else
        kernel=$(find /boot -maxdepth 1 \( -type f -o -type l \) -name 'vmlinuz-*' -print 2>/dev/null | sort | tail -n 1)
    fi
fi
if [ -z "$kernel" ] || [ ! -r "$kernel" ]; then
    printf 'This smoke test needs a readable Linux kernel image in /boot\n' >&2
    exit 2
fi

mkdir -p "$work_dir" "$iso_root/boot/grub" "$init_root"
cat > "$work_dir/init.S" <<'EOF'
.section .rodata
message:
    .ascii "BOOT4BITCH_QEMU_USB_BOOT_OK\n"
.text
.global _start
_start:
    mov $1, %rax
    mov $1, %rdi
    lea message(%rip), %rsi
    mov $27, %rdx
    syscall
    mov $169, %rax
    mov $0xfee1dead, %rdi
    mov $0x28121969, %rsi
    mov $0x4321, %rdx
    xor %r10, %r10
    syscall
1:
    hlt
    jmp 1b
EOF
as --64 -o "$work_dir/init.o" "$work_dir/init.S"
ld -static -nostdlib -o "$init_root/init" "$work_dir/init.o"
chmod 755 "$init_root/init"
(cd "$init_root" && find . -print0 | cpio --null -o --format=newc 2>/dev/null | gzip -9 > "$work_dir/initramfs.cpio.gz")
cp "$kernel" "$iso_root/boot/vmlinuz"
cp "$work_dir/initramfs.cpio.gz" "$iso_root/boot/initramfs.cpio.gz"
cat > "$iso_root/boot/grub/grub.cfg" <<'EOF'
set timeout=0
set default=0
serial --unit=0 --speed=115200
terminal_input serial console
terminal_output serial console
menuentry 'boot4bitch disposable USB smoke test' {
    linux /boot/vmlinuz console=ttyS0,115200n8 panic=-1
    initrd /boot/initramfs.cpio.gz
}
EOF

iso="$work_dir/boot4bitch-qemu-smoke.iso"
virtual_disk="$work_dir/boot4bitch-qemu-usb.img"
serial_log="$work_dir/serial.log"
grub-mkrescue --output="$iso" "$iso_root" >/dev/null
raw_image="$work_dir/boot4bitch-qemu-smoke.img"
cp "$iso" "$raw_image"

boot_virtual_disk() {
    source_image=$1
    virtual_disk=$2
    serial_log=$3
    qemu_log=$4
    truncate -s "$(stat -c %s "$source_image")" "$virtual_disk"
    image_kind=$5
    cargo run --quiet --no-default-features --manifest-path "$repo_root/Cargo.toml" -p boot4bitch --example flash_virtual_image -- "$source_image" "$virtual_disk" "$image_kind"

    set +e
    timeout 30 qemu-system-x86_64 \
        -machine pc -m 512 -no-reboot -display none -monitor none \
        -serial "file:$serial_log" -boot order=c \
        -drive "file=$virtual_disk,if=none,format=raw,id=boot4bitch_usb" \
        -device qemu-xhci,id=boot4bitch_xhci \
        -device usb-storage,bus=boot4bitch_xhci.0,drive=boot4bitch_usb,bootindex=1 \
        >"$qemu_log" 2>&1
    qemu_status=$?
    set -e
    if ! rg -q 'BOOT4BITCH_QEMU_USB_BOOT_OK' "$serial_log"; then
        cat "$qemu_log" >&2
        cat "$serial_log" >&2 || true
        printf 'The disposable USB image did not reach the guest boot marker: %s\n' "$source_image" >&2
        exit 1
    fi
    if [ "$qemu_status" -ne 0 ] && [ "$qemu_status" -ne 124 ]; then
        cat "$qemu_log" >&2
        cat "$serial_log" >&2 || true
        printf 'QEMU exited with status %s after the guest boot marker\n' "$qemu_status" >&2
        exit "$qemu_status"
    fi
}

boot_virtual_disk "$iso" "$work_dir/linux-hybrid-usb.img" "$work_dir/linux-hybrid-serial.log" "$work_dir/linux-hybrid-qemu.log" linux-hybrid-iso
boot_virtual_disk "$raw_image" "$work_dir/raw-image-usb.img" "$work_dir/raw-image-serial.log" "$work_dir/raw-image-qemu.log" raw-image
printf 'QEMU booted the disposable Linux hybrid ISO and raw IMG USB images successfully.\n'
