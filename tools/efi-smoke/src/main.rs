#![no_main]
#![no_std]

use core::{arch::asm, ffi::c_void, panic::PanicInfo, ptr};

const EFI_SUCCESS: usize = 0;
const EFI_OPEN_MODE_READ: u64 = 1;

#[repr(C)]
struct TableHeader {
    signature: u64,
    revision: u32,
    header_size: u32,
    crc32: u32,
    reserved: u32,
}

#[repr(C)]
struct Guid {
    data1: u32,
    data2: u16,
    data3: u16,
    data4: [u8; 8],
}

#[repr(C)]
pub struct SystemTable {
    header: TableHeader,
    firmware_vendor: *mut u16,
    firmware_revision: u32,
    console_in_handle: *mut c_void,
    console_in: *mut c_void,
    console_out_handle: *mut c_void,
    console_out: *mut c_void,
    standard_error_handle: *mut c_void,
    standard_error: *mut c_void,
    runtime_services: *mut RuntimeServices,
    boot_services: *mut BootServices,
    number_of_table_entries: usize,
    configuration_table: *mut c_void,
}

#[repr(C)]
struct BootServices {
    header: TableHeader,
    before_handle_protocol: [usize; 16],
    handle_protocol: unsafe extern "efiapi" fn(
        *mut c_void,
        *const Guid,
        *mut *mut c_void,
    ) -> usize,
}

#[repr(C)]
struct RuntimeServices {
    header: TableHeader,
    before_reset_system: [usize; 10],
    reset_system: unsafe extern "efiapi" fn(u32, usize, usize, *const u16),
}

#[repr(C)]
struct LoadedImageProtocol {
    revision: u32,
    parent_handle: *mut c_void,
    system_table: *mut SystemTable,
    device_handle: *mut c_void,
    file_path: *mut c_void,
    reserved: *mut c_void,
    load_options_size: u32,
    load_options: *mut c_void,
    image_base: *mut c_void,
    image_size: u64,
    image_code_type: u32,
    image_data_type: u32,
    unload: *mut c_void,
}

#[repr(C)]
struct SimpleFileSystemProtocol {
    revision: u64,
    open_volume: unsafe extern "efiapi" fn(
        *mut SimpleFileSystemProtocol,
        *mut *mut FileProtocol,
    ) -> usize,
}

#[repr(C)]
struct FileProtocol {
    revision: u64,
    open: unsafe extern "efiapi" fn(
        *mut FileProtocol,
        *mut *mut FileProtocol,
        *const u16,
        u64,
        u64,
    ) -> usize,
    close: unsafe extern "efiapi" fn(*mut FileProtocol) -> usize,
}

static LOADED_IMAGE_GUID: Guid = Guid {
    data1: 0x5b1b31a1,
    data2: 0x9562,
    data3: 0x11d2,
    data4: [0x8e, 0x3f, 0x00, 0xa0, 0xc9, 0x69, 0x72, 0x3b],
};

static SIMPLE_FILE_SYSTEM_GUID: Guid = Guid {
    data1: 0x964e5b22,
    data2: 0x6459,
    data3: 0x11d2,
    data4: [0x8e, 0x39, 0x00, 0xa0, 0xc9, 0x69, 0x72, 0x3b],
};

#[unsafe(no_mangle)]
pub extern "efiapi" fn efi_main(image_handle: *mut c_void, system_table: *mut SystemTable) -> usize {
    let present = unsafe { installer_wim_is_present(image_handle, system_table) };
    if present {
        debug_output(b"boot4bitch-efi-ok\n");
    } else {
        debug_output(b"boot4bitch-efi-missing-wim\n");
    }
    unsafe {
        ((*(*system_table).runtime_services).reset_system)(2, EFI_SUCCESS, 0, ptr::null());
    }
    loop {
        unsafe { asm!("hlt", options(nomem, nostack)) };
    }
}

unsafe fn installer_wim_is_present(
    image_handle: *mut c_void,
    system_table: *mut SystemTable,
) -> bool {
    let boot = unsafe { &mut *(*system_table).boot_services };
    let mut loaded_image = ptr::null_mut();
    if unsafe {
        (boot.handle_protocol)(
            image_handle,
            &LOADED_IMAGE_GUID,
            &mut loaded_image,
        )
    } != EFI_SUCCESS
    {
        return false;
    }
    let loaded_image = unsafe { &mut *(loaded_image as *mut LoadedImageProtocol) };
    let mut filesystem = ptr::null_mut();
    if unsafe {
        (boot.handle_protocol)(
            loaded_image.device_handle,
            &SIMPLE_FILE_SYSTEM_GUID,
            &mut filesystem,
        )
    } != EFI_SUCCESS
    {
        return false;
    }
    let filesystem = unsafe { &mut *(filesystem as *mut SimpleFileSystemProtocol) };
    let mut root = ptr::null_mut();
    if unsafe { (filesystem.open_volume)(filesystem, &mut root) } != EFI_SUCCESS {
        return false;
    }
    let path = [
        b'\\' as u16,
        b's' as u16,
        b'o' as u16,
        b'u' as u16,
        b'r' as u16,
        b'c' as u16,
        b'e' as u16,
        b's' as u16,
        b'\\' as u16,
        b'i' as u16,
        b'n' as u16,
        b's' as u16,
        b't' as u16,
        b'a' as u16,
        b'l' as u16,
        b'l' as u16,
        b'.' as u16,
        b'w' as u16,
        b'i' as u16,
        b'm' as u16,
        0,
    ];
    let mut file = ptr::null_mut();
    let root = unsafe { &mut *root };
    let opened = unsafe { (root.open)(root, &mut file, path.as_ptr(), EFI_OPEN_MODE_READ, 0) }
        == EFI_SUCCESS;
    if opened {
        let file = unsafe { &mut *file };
        let _ = unsafe { (file.close)(file) };
    }
    let _ = unsafe { (root.close)(root) };
    opened
}

fn debug_output(message: &[u8]) {
    for byte in message {
        unsafe {
            asm!("out dx, al", in("dx") 0x402u16, in("al") *byte, options(nomem, nostack, preserves_flags));
        }
    }
}

#[panic_handler]
fn panic(_info: &PanicInfo) -> ! {
    debug_output(b"boot4bitch-efi-panic\n");
    loop {
        unsafe { asm!("hlt", options(nomem, nostack)) };
    }
}
