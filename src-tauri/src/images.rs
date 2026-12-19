use std::{
    collections::{HashSet, VecDeque},
    fs::File,
    io::{Read, Seek, SeekFrom},
    path::{Path, PathBuf},
};

const SECTOR: u64 = 2048;
const MAX_DIRECTORY_BYTES: u64 = 32 * 1024 * 1024;
const MAX_ENTRIES: usize = 200_000;
const MAX_DEPTH: usize = 16;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImageKind {
    LinuxHybridIso,
    WindowsIso,
    RawImageCandidate,
    UnsupportedIso,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImageCandidate {
    pub path: PathBuf,
    pub kind: ImageKind,
    pub size_bytes: u64,
    pub validated: bool,
    pub supports_bios: bool,
    pub supports_uefi: bool,
    pub windows_image_bytes: Option<u64>,
    pub explanation: String,
}

#[derive(Debug, Default)]
struct IsoAnalysis {
    has_linux_marker: bool,
    has_windows_marker: bool,
    is_hybrid: bool,
    supports_bios: bool,
    supports_uefi: bool,
    windows_image_bytes: Option<u64>,
    windows_supports_uefi: bool,
    windows_supports_bios: bool,
}

pub fn inspect_path(path: &Path) -> std::io::Result<ImageCandidate> {
    let metadata = std::fs::metadata(path)?;
    if !metadata.is_file() || metadata.len() == 0 {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "Image must be a non-empty regular file",
        ));
    }
    let extension = path
        .extension()
        .and_then(|value| value.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    if extension == "img" || extension == "raw" {
        let mut file = File::open(path)?;
        let raw = inspect_raw_layout(&mut file, metadata.len())?;
        return Ok(ImageCandidate {
            path: path.to_owned(),
            kind: ImageKind::RawImageCandidate,
            size_bytes: metadata.len(),
            validated: raw.valid,
            supports_bios: raw.bios,
            supports_uefi: raw.uefi,
            windows_image_bytes: None,
            explanation: if raw.valid {
                "Raw image has a structurally valid partition layout. Bootability is not inferred from the filename."
            } else {
                "Raw image extension found, but no structurally valid MBR or GPT partition layout was verified."
            }.into(),
        });
    }
    if extension != "iso" {
        return Ok(candidate(
            path,
            metadata.len(),
            ImageKind::Unknown,
            false,
            IsoAnalysis::default(),
            "Unsupported file extension.",
        ));
    }

    let mut file = File::open(path)?;
    let inspected = match inspect_iso(&mut file, metadata.len()) {
        Ok(analysis) if analysis.has_windows_marker => {
            let validated =
                analysis.windows_supports_uefi && analysis.windows_image_bytes.is_some();
            let explanation = if validated {
                "Windows installer ISO with an EFI bootloader and installation image detected. Verify its official SHA-256 before writing."
            } else {
                "Windows files were detected, but the ISO is missing a supported EFI bootloader or install image."
            };
            Ok(candidate(
                path,
                metadata.len(),
                ImageKind::WindowsIso,
                validated,
                analysis,
                explanation,
            ))
        }
        Ok(analysis)
            if analysis.has_linux_marker
                && analysis.is_hybrid
                && (analysis.supports_bios || analysis.supports_uefi) =>
        {
            Ok(candidate(
                path,
                metadata.len(),
                ImageKind::LinuxHybridIso,
                true,
                analysis,
                "Hybrid Linux ISO structure and El Torito boot catalog detected.",
            ))
        }
        Ok(analysis) => Ok(candidate(
            path,
            metadata.len(),
            ImageKind::UnsupportedIso,
            false,
            analysis,
            "ISO was parsed, but no supported bootable Linux hybrid or Windows installer layout was verified.",
        )),
        Err(error) if error.kind() == std::io::ErrorKind::InvalidData => Ok(candidate(
            path,
            metadata.len(),
            ImageKind::UnsupportedIso,
            false,
            IsoAnalysis::default(),
            "File has an ISO extension but failed ISO 9660 structure validation.",
        )),
        Err(error) => Err(error),
    };
    let candidate = inspected?;
    if candidate.kind == ImageKind::WindowsIso && candidate.validated {
        return Ok(candidate);
    }
    #[cfg(target_os = "linux")]
    if let Some(analysis) = inspect_windows_iso_with_7zip(path)? {
        return Ok(windows_candidate(path, metadata.len(), analysis));
    }
    #[cfg(target_os = "windows")]
    if let Some(analysis) =
        crate::windows_installer::inspect_windows_iso_tree(path).map_err(std::io::Error::other)?
    {
        return Ok(windows_candidate(path, metadata.len(), analysis));
    }
    Ok(candidate)
}

#[derive(Default)]
pub(crate) struct WindowsIsoAnalysis {
    pub(crate) install_image_bytes: Option<u64>,
    pub(crate) supports_uefi: bool,
}

fn windows_candidate(path: &Path, size: u64, analysis: WindowsIsoAnalysis) -> ImageCandidate {
    let validated = analysis.supports_uefi && analysis.install_image_bytes.is_some();
    ImageCandidate {
        path: path.to_owned(),
        kind: ImageKind::WindowsIso,
        size_bytes: size,
        validated,
        supports_bios: false,
        supports_uefi: analysis.supports_uefi,
        windows_image_bytes: analysis.install_image_bytes,
        explanation: if validated {
            "Windows installer ISO with an EFI bootloader and installation image detected. Verify its official SHA-256 before writing.".into()
        } else {
            "Windows files were detected, but the ISO is missing a supported EFI bootloader or install image.".into()
        },
    }
}

#[cfg(target_os = "linux")]
fn inspect_windows_iso_with_7zip(path: &Path) -> std::io::Result<Option<WindowsIsoAnalysis>> {
    let Some(executable) = ["7z", "7zz"]
        .into_iter()
        .find(|name| std::process::Command::new(name).arg("i").output().is_ok())
    else {
        return Ok(None);
    };
    let output = match std::process::Command::new(executable)
        .arg("l")
        .arg("-slt")
        .arg(path)
        .output()
    {
        Ok(output) if output.status.success() => output,
        _ => return Ok(None),
    };
    let listing = String::from_utf8_lossy(&output.stdout);
    let mut analysis = WindowsIsoAnalysis::default();
    let mut entry_path = String::new();
    let mut entry_size = None;
    let mut entry_is_folder = false;
    let mut saw_entry = false;
    let finish = |analysis: &mut WindowsIsoAnalysis,
                  entry_path: &str,
                  entry_size: Option<u64>,
                  entry_is_folder: bool| {
        if !saw_7zip_archive_entry(entry_path) || entry_is_folder {
            return;
        }
        let normalized = entry_path
            .replace('\\', "/")
            .trim_start_matches('/')
            .to_ascii_lowercase();
        if normalized.ends_with("efi/boot/bootx64.efi") {
            analysis.supports_uefi = true;
        }
        if [
            "sources/install.wim",
            "sources/install.esd",
            "sources/install.swm",
        ]
        .iter()
        .any(|suffix| normalized.ends_with(suffix))
            && let Some(size) = entry_size
        {
            analysis.install_image_bytes =
                Some(analysis.install_image_bytes.unwrap_or(0).max(size));
        }
    };
    for line in listing.lines() {
        if line.is_empty() {
            if saw_entry {
                finish(&mut analysis, &entry_path, entry_size, entry_is_folder);
            }
            entry_path.clear();
            entry_size = None;
            entry_is_folder = false;
            saw_entry = false;
            continue;
        }
        let Some((key, value)) = line.split_once(" = ") else {
            continue;
        };
        match key {
            "Path" => {
                entry_path = value.to_owned();
                saw_entry = true;
            }
            "Size" => entry_size = value.parse().ok(),
            "Folder" => entry_is_folder = value == "+",
            _ => {}
        }
    }
    if saw_entry {
        finish(&mut analysis, &entry_path, entry_size, entry_is_folder);
    }
    if analysis.supports_uefi || analysis.install_image_bytes.is_some() {
        Ok(Some(analysis))
    } else {
        Ok(None)
    }
}

#[cfg(target_os = "linux")]
fn saw_7zip_archive_entry(path: &str) -> bool {
    !path.is_empty() && !path.starts_with("----------")
}

pub fn sha256_path(path: &Path) -> std::io::Result<String> {
    use sha2::{Digest, Sha256};
    let mut file = File::open(path)?;
    let mut digest = Sha256::new();
    let mut buffer = [0u8; 1024 * 1024];
    loop {
        let count = file.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        digest.update(&buffer[..count]);
    }
    let mut output = String::with_capacity(64);
    for byte in digest.finalize() {
        use std::fmt::Write;
        let _ = write!(&mut output, "{byte:02x}");
    }
    Ok(output)
}

fn candidate(
    path: &Path,
    size_bytes: u64,
    kind: ImageKind,
    validated: bool,
    analysis: IsoAnalysis,
    explanation: &str,
) -> ImageCandidate {
    ImageCandidate {
        path: path.to_owned(),
        kind,
        size_bytes,
        validated,
        supports_bios: analysis.supports_bios || analysis.windows_supports_bios,
        supports_uefi: analysis.supports_uefi || analysis.windows_supports_uefi,
        windows_image_bytes: analysis.windows_image_bytes,
        explanation: explanation.into(),
    }
}

fn inspect_iso(file: &mut File, file_size: u64) -> std::io::Result<IsoAnalysis> {
    let mut pvd: Option<[u8; SECTOR as usize]> = None;
    let mut joliet: Option<[u8; SECTOR as usize]> = None;
    let mut catalog_lba = None;
    let mut has_terminator = false;
    for lba in 16..272u64 {
        let sector = read_sector(file, lba, file_size)?;
        if &sector[1..6] != b"CD001" || sector[6] != 1 {
            return invalid_data();
        }
        match sector[0] {
            0 if &sector[7..30] == b"EL TORITO SPECIFICATION" => {
                catalog_lba = Some(le_u32(&sector, 71)? as u64);
            }
            1 => pvd = Some(sector),
            2 if sector[88..91].starts_with(b"%/") => joliet = Some(sector),
            255 => {
                has_terminator = true;
                break;
            }
            _ => {}
        }
    }
    if !has_terminator {
        return invalid_data();
    }
    let volume = joliet.as_ref().or(pvd.as_ref()).ok_or_else(invalid_error)?;
    let mut analysis = IsoAnalysis {
        is_hybrid: has_hybrid_mbr(file, file_size)?,
        ..IsoAnalysis::default()
    };
    if let Some(catalog_lba) = catalog_lba {
        let platforms = read_boot_catalog(file, catalog_lba, file_size).unwrap_or_default();
        analysis.supports_bios = platforms.contains(&0);
        analysis.supports_uefi = platforms.contains(&0xef);
    }
    let root = &volume[156..190];
    let root_lba = le_u32(root, 2)? as u64;
    let root_len = le_u32(root, 10)? as u64;
    let mut queue = VecDeque::from([(String::new(), root_lba, root_len, 0usize)]);
    let mut visited = HashSet::new();
    let mut entries_seen = 0usize;
    while let Some((parent, lba, len, depth)) = queue.pop_front() {
        if depth > MAX_DEPTH || len > MAX_DIRECTORY_BYTES || !visited.insert((lba, len)) {
            continue;
        }
        let entries = read_directory(file, lba, len, file_size, joliet.is_some())?;
        for entry in entries {
            entries_seen += 1;
            if entries_seen > MAX_ENTRIES {
                return invalid_data();
            }
            let path = if parent.is_empty() {
                entry.name.clone()
            } else {
                format!("{parent}/{}", entry.name)
            };
            let normalized = path.to_ascii_lowercase();
            if normalized.ends_with(".squashfs")
                || normalized == "isolinux/isolinux.bin"
                || normalized.ends_with("/filesystem.squashfs")
                || normalized.ends_with("/airootfs.sfs")
                || normalized.ends_with("/vmlinuz")
            {
                analysis.has_linux_marker = true;
            }
            if normalized.ends_with("sources/install.wim")
                || normalized.ends_with("sources/install.esd")
                || normalized.ends_with("sources/install.swm")
            {
                analysis.has_windows_marker = true;
                analysis.windows_image_bytes =
                    Some(analysis.windows_image_bytes.unwrap_or(0).max(entry.size));
            }
            if normalized == "efi/boot/bootx64.efi" {
                analysis.windows_supports_uefi = true;
            }
            if normalized == "bootmgr" {
                analysis.windows_supports_bios = true;
            }
            if normalized == "bootmgr" || normalized == "setup.exe" {
                analysis.has_windows_marker = true;
            }
            if entry.is_directory && entry.name != "." && entry.name != ".." {
                queue.push_back((path, entry.extent, entry.size, depth + 1));
            }
        }
    }
    Ok(analysis)
}

#[derive(Debug)]
struct DirectoryEntry {
    name: String,
    extent: u64,
    size: u64,
    is_directory: bool,
}

fn read_directory(
    file: &mut File,
    extent: u64,
    length: u64,
    file_size: u64,
    joliet: bool,
) -> std::io::Result<Vec<DirectoryEntry>> {
    let start = extent.checked_mul(SECTOR).ok_or_else(invalid_error)?;
    if start
        .checked_add(length)
        .filter(|end| *end <= file_size)
        .is_none()
    {
        return invalid_data();
    }
    file.seek(SeekFrom::Start(start))?;
    let mut data = vec![0; length as usize];
    file.read_exact(&mut data)?;
    let mut entries = Vec::new();
    let mut offset = 0usize;
    while offset < data.len() {
        let record_len = data[offset] as usize;
        if record_len == 0 {
            offset = ((offset / SECTOR as usize) + 1) * SECTOR as usize;
            continue;
        }
        if record_len < 34 || offset + record_len > data.len() {
            return invalid_data();
        }
        let record = &data[offset..offset + record_len];
        let name_len = record[32] as usize;
        if 33 + name_len > record.len() {
            return invalid_data();
        }
        let raw_name = &record[33..33 + name_len];
        let name = if raw_name == [0] {
            ".".into()
        } else if raw_name == [1] {
            "..".into()
        } else if joliet {
            decode_joliet_name(raw_name)
        } else {
            String::from_utf8_lossy(raw_name).into_owned()
        };
        let name = name
            .split(';')
            .next()
            .unwrap_or_default()
            .trim_end_matches('.')
            .to_owned();
        entries.push(DirectoryEntry {
            name,
            extent: le_u32(record, 2)? as u64,
            size: le_u32(record, 10)? as u64,
            is_directory: record[25] & 0x02 != 0,
        });
        offset += record_len;
    }
    Ok(entries)
}

fn decode_joliet_name(bytes: &[u8]) -> String {
    let units: Vec<u16> = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| u16::from_be_bytes(*pair))
        .collect();
    String::from_utf16_lossy(&units)
}

fn read_boot_catalog(file: &mut File, lba: u64, file_size: u64) -> std::io::Result<HashSet<u8>> {
    let catalog = read_sector(file, lba, file_size)?;
    if catalog[0] != 1 || catalog[30] != 0x55 || catalog[31] != 0xaa {
        return invalid_data();
    }
    let checksum = catalog[..32]
        .as_chunks::<2>()
        .0
        .iter()
        .fold(0u16, |sum, word| {
            sum.wrapping_add(u16::from_le_bytes(*word))
        });
    if checksum != 0 {
        return invalid_data();
    }
    let mut platforms = HashSet::new();
    if catalog[32] == 0x88 {
        platforms.insert(catalog[1]);
    }
    let mut cursor = 32usize;
    while cursor + 2 <= catalog.len() {
        let indicator = catalog[cursor];
        if indicator != 0x90 && indicator != 0x91 {
            cursor += 32;
            continue;
        }
        let platform = catalog[cursor + 1];
        let count = u16::from_le_bytes([catalog[cursor + 2], catalog[cursor + 3]]) as usize;
        let end = cursor
            .saturating_add(32)
            .saturating_add(count.saturating_mul(32));
        if end > catalog.len() {
            return invalid_data();
        }
        for entry in catalog[cursor + 32..end].as_chunks::<32>().0 {
            if entry[0] == 0x88 {
                platforms.insert(platform);
            }
        }
        cursor = end;
        if indicator == 0x91 {
            break;
        }
    }
    Ok(platforms)
}

fn has_hybrid_mbr(file: &mut File, file_size: u64) -> std::io::Result<bool> {
    if file_size < 512 {
        return Ok(false);
    }
    file.seek(SeekFrom::Start(0))?;
    let mut mbr = [0u8; 512];
    file.read_exact(&mut mbr)?;
    Ok(mbr[510] == 0x55
        && mbr[511] == 0xaa
        && mbr[446..510].as_chunks::<16>().0.iter().any(|entry| {
            entry[4] != 0
                && u32::from_le_bytes(entry[8..12].try_into().unwrap_or_default()) > 0
                && u32::from_le_bytes(entry[12..16].try_into().unwrap_or_default()) > 0
        }))
}

#[derive(Debug, Default)]
struct RawLayout {
    valid: bool,
    bios: bool,
    uefi: bool,
}

fn inspect_raw_layout(file: &mut File, file_size: u64) -> std::io::Result<RawLayout> {
    if file_size < 512 {
        return Ok(RawLayout::default());
    }
    file.seek(SeekFrom::Start(0))?;
    let mut mbr = [0u8; 512];
    file.read_exact(&mut mbr)?;
    let sector_count = file_size / 512;
    let mut mbr_valid = mbr[510] == 0x55 && mbr[511] == 0xaa;
    let mut mbr_has_partition = false;
    let mut mbr_has_uefi = false;
    if mbr_valid {
        for entry in mbr[446..510].as_chunks::<16>().0 {
            if entry[4] == 0 {
                continue;
            }
            let first = u32::from_le_bytes(entry[8..12].try_into().unwrap_or_default()) as u64;
            let sectors = u32::from_le_bytes(entry[12..16].try_into().unwrap_or_default()) as u64;
            if first == 0 || sectors == 0 || first.saturating_add(sectors) > sector_count {
                mbr_valid = false;
                break;
            }
            mbr_has_partition = true;
            mbr_has_uefi |= entry[4] == 0xef;
        }
    }
    mbr_valid &= mbr_has_partition;

    let mut gpt_valid = false;
    let mut gpt_has_uefi = false;
    if file_size >= 1024 {
        file.seek(SeekFrom::Start(512))?;
        let mut header = [0u8; 512];
        file.read_exact(&mut header)?;
        if &header[..8] == b"EFI PART" {
            let header_size =
                u32::from_le_bytes(header[12..16].try_into().unwrap_or_default()) as usize;
            let stored_crc = u32::from_le_bytes(header[16..20].try_into().unwrap_or_default());
            if (92..=512).contains(&header_size) {
                let mut crc_header = header[..header_size].to_vec();
                crc_header[16..20].fill(0);
                gpt_valid = crc32(&crc_header) == stored_crc
                    && u64::from_le_bytes(header[24..32].try_into().unwrap_or_default()) == 1
                    && u64::from_le_bytes(header[32..40].try_into().unwrap_or_default())
                        < sector_count;
                if gpt_valid {
                    let table_lba =
                        u64::from_le_bytes(header[72..80].try_into().unwrap_or_default());
                    let entry_count =
                        u32::from_le_bytes(header[80..84].try_into().unwrap_or_default()).min(4096);
                    let entry_size =
                        u32::from_le_bytes(header[84..88].try_into().unwrap_or_default());
                    let table_bytes = (entry_count as u64).saturating_mul(entry_size as u64);
                    if entry_size < 128 || table_bytes > 16 * 1024 * 1024 {
                        gpt_valid = false;
                    } else {
                        let table_offset = table_lba.saturating_mul(512);
                        if table_offset.saturating_add(table_bytes) > file_size {
                            gpt_valid = false;
                        } else {
                            file.seek(SeekFrom::Start(table_offset))?;
                            let mut entries = vec![0u8; table_bytes as usize];
                            file.read_exact(&mut entries)?;
                            let expected =
                                u32::from_le_bytes(header[88..92].try_into().unwrap_or_default());
                            gpt_valid = crc32(&entries) == expected;
                            gpt_has_uefi = entries.chunks_exact(entry_size as usize).any(|entry| {
                                entry.len() >= 16
                                    && entry[..16]
                                        == [
                                            0x28, 0x73, 0x2a, 0xc1, 0x1f, 0xf8, 0xd2, 0x11, 0xba,
                                            0x4b, 0x00, 0xa0, 0xc9, 0x3e, 0xc9, 0x3b,
                                        ]
                            });
                        }
                    }
                }
            }
        }
    }
    Ok(RawLayout {
        valid: mbr_valid || gpt_valid,
        bios: mbr_valid,
        uefi: mbr_has_uefi || (gpt_valid && gpt_has_uefi),
    })
}

fn crc32(data: &[u8]) -> u32 {
    let mut crc = !0u32;
    for byte in data {
        crc ^= *byte as u32;
        for _ in 0..8 {
            crc = (crc >> 1) ^ (0xedb8_8320 & (0u32.wrapping_sub(crc & 1)));
        }
    }
    !crc
}

fn read_sector(
    file: &mut File,
    lba: u64,
    file_size: u64,
) -> std::io::Result<[u8; SECTOR as usize]> {
    let offset = lba.checked_mul(SECTOR).ok_or_else(invalid_error)?;
    if offset
        .checked_add(SECTOR)
        .filter(|end| *end <= file_size)
        .is_none()
    {
        return invalid_data();
    }
    file.seek(SeekFrom::Start(offset))?;
    let mut sector = [0; SECTOR as usize];
    file.read_exact(&mut sector)?;
    Ok(sector)
}

fn le_u32(bytes: &[u8], offset: usize) -> std::io::Result<u32> {
    Ok(u32::from_le_bytes(
        bytes
            .get(offset..offset + 4)
            .ok_or_else(invalid_error)?
            .try_into()
            .map_err(|_| invalid_error())?,
    ))
}

fn invalid_error() -> std::io::Error {
    std::io::Error::new(
        std::io::ErrorKind::InvalidData,
        "Malformed or unsupported ISO 9660 image",
    )
}

fn invalid_data<T>() -> std::io::Result<T> {
    Err(invalid_error())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn malformed_descriptor_is_rejected() {
        let path = temp_path("invalid.iso");
        let mut file = File::create(&path).unwrap();
        file.set_len(40 * SECTOR).unwrap();
        assert!(inspect_iso(&mut file, 40 * SECTOR).is_err());
        drop(file);
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn descriptor_sequence_without_terminator_is_rejected() {
        let path = temp_path("no-terminator.iso");
        make_synthetic_iso(&path, false);
        let mut file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&path)
            .unwrap();
        file.seek(SeekFrom::Start(18 * SECTOR)).unwrap();
        file.write_all(&[1]).unwrap();
        let size = file.metadata().unwrap().len();
        assert!(inspect_iso(&mut file, size).is_err());
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn windows_iso_markers_are_detected_from_directory_tree() {
        let path = temp_path("windows.iso");
        make_synthetic_iso(&path, true);
        let candidate = inspect_path(&path).unwrap();
        assert_eq!(candidate.kind, ImageKind::WindowsIso);
        assert!(candidate.validated);
        assert!(candidate.supports_uefi);
        assert_eq!(candidate.windows_image_bytes, Some(9));
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn linux_requires_hybrid_partition_and_el_torito_entry() {
        let path = temp_path("linux.iso");
        make_synthetic_iso(&path, false);
        let candidate = inspect_path(&path).unwrap();
        assert_eq!(candidate.kind, ImageKind::LinuxHybridIso);
        assert!(candidate.supports_bios);
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn raw_image_requires_a_valid_partition_table() {
        let path = temp_path("raw.img");
        let mut bytes = vec![0u8; 1024 * 1024];
        bytes[510] = 0x55;
        bytes[511] = 0xaa;
        bytes[450] = 0xef;
        bytes[454..458].copy_from_slice(&1u32.to_le_bytes());
        bytes[458..462].copy_from_slice(&100u32.to_le_bytes());
        std::fs::write(&path, bytes).unwrap();
        let candidate = inspect_path(&path).unwrap();
        assert_eq!(candidate.kind, ImageKind::RawImageCandidate);
        assert!(candidate.validated);
        assert!(candidate.supports_bios);
        assert!(candidate.supports_uefi);
        let _ = std::fs::remove_file(path);
    }

    fn temp_path(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("boot4bitch-{}-{name}", std::process::id()))
    }

    fn make_synthetic_iso(path: &Path, windows: bool) {
        let mut bytes = vec![0u8; 48 * SECTOR as usize];
        bytes[510] = 0x55;
        bytes[511] = 0xaa;
        bytes[450] = 0x17;
        bytes[454..458].copy_from_slice(&1u32.to_le_bytes());
        bytes[458..462].copy_from_slice(&60u32.to_le_bytes());
        let pvd = SECTOR as usize * 16;
        bytes[pvd] = 1;
        bytes[pvd + 1..pvd + 6].copy_from_slice(b"CD001");
        bytes[pvd + 6] = 1;
        let root = record(20, SECTOR as u32, 2, &[0]);
        bytes[pvd + 156..pvd + 156 + root.len()].copy_from_slice(&root);
        let boot = SECTOR as usize * 17;
        bytes[boot] = 0;
        bytes[boot + 1..boot + 6].copy_from_slice(b"CD001");
        bytes[boot + 6] = 1;
        bytes[boot + 7..boot + 30].copy_from_slice(b"EL TORITO SPECIFICATION");
        bytes[boot + 71..boot + 75].copy_from_slice(&22u32.to_le_bytes());
        let term = SECTOR as usize * 18;
        bytes[term] = 255;
        bytes[term + 1..term + 6].copy_from_slice(b"CD001");
        bytes[term + 6] = 1;
        let mut root_dir = Vec::new();
        root_dir.extend(record(20, SECTOR as u32, 2, &[0]));
        root_dir.extend(record(20, SECTOR as u32, 2, &[1]));
        if windows {
            root_dir.extend(record(25, SECTOR as u32, 2, b"EFI"));
            root_dir.extend(record(21, SECTOR as u32, 2, b"SOURCES"));
            root_dir.extend(record(23, 7, 0, b"SETUP.EXE;1"));
            let efi_offset = SECTOR as usize * 25;
            let mut efi_dir = Vec::new();
            efi_dir.extend(record(25, SECTOR as u32, 2, &[0]));
            efi_dir.extend(record(20, SECTOR as u32, 2, &[1]));
            efi_dir.extend(record(26, SECTOR as u32, 2, b"BOOT"));
            bytes[efi_offset..efi_offset + efi_dir.len()].copy_from_slice(&efi_dir);
            let boot_offset = SECTOR as usize * 26;
            let mut boot_dir = Vec::new();
            boot_dir.extend(record(26, SECTOR as u32, 2, &[0]));
            boot_dir.extend(record(25, SECTOR as u32, 2, &[1]));
            boot_dir.extend(record(27, 1, 0, b"BOOTX64.EFI;1"));
            bytes[boot_offset..boot_offset + boot_dir.len()].copy_from_slice(&boot_dir);
            let offset = SECTOR as usize * 21;
            let mut dir = Vec::new();
            dir.extend(record(21, SECTOR as u32, 2, &[0]));
            dir.extend(record(20, SECTOR as u32, 2, &[1]));
            dir.extend(record(24, 9, 0, b"INSTALL.WIM;1"));
            bytes[offset..offset + dir.len()].copy_from_slice(&dir);
        } else {
            root_dir.extend(record(21, SECTOR as u32, 2, b"CASPER"));
            let offset = SECTOR as usize * 21;
            let mut dir = Vec::new();
            dir.extend(record(21, SECTOR as u32, 2, &[0]));
            dir.extend(record(20, SECTOR as u32, 2, &[1]));
            dir.extend(record(24, 7, 0, b"FILESYSTEM.SQUASHFS;1"));
            bytes[offset..offset + dir.len()].copy_from_slice(&dir);
        }
        bytes[SECTOR as usize * 20..SECTOR as usize * 20 + root_dir.len()]
            .copy_from_slice(&root_dir);
        let catalog = SECTOR as usize * 22;
        bytes[catalog] = 1;
        bytes[catalog + 1] = 0;
        bytes[catalog + 30] = 0x55;
        bytes[catalog + 31] = 0xaa;
        bytes[catalog + 32] = 0x88;
        let sum = bytes[catalog..catalog + 32]
            .as_chunks::<2>()
            .0
            .iter()
            .fold(0u16, |sum, word| {
                sum.wrapping_add(u16::from_le_bytes(*word))
            });
        bytes[catalog + 28..catalog + 30].copy_from_slice(&0u16.wrapping_sub(sum).to_le_bytes());
        let mut file = File::create(path).unwrap();
        file.write_all(&bytes).unwrap();
    }

    fn record(extent: u32, size: u32, flags: u8, name: &[u8]) -> Vec<u8> {
        let padding = usize::from(name.len().is_multiple_of(2));
        let len = 33 + name.len() + padding;
        let mut record = vec![0u8; len];
        record[0] = len as u8;
        record[2..6].copy_from_slice(&extent.to_le_bytes());
        record[6..10].copy_from_slice(&extent.to_be_bytes());
        record[10..14].copy_from_slice(&size.to_le_bytes());
        record[14..18].copy_from_slice(&size.to_be_bytes());
        record[25] = flags;
        record[28] = 1;
        record[30..32].copy_from_slice(&1u16.to_le_bytes());
        record[32] = name.len() as u8;
        record[33..33 + name.len()].copy_from_slice(name);
        record
    }
}
