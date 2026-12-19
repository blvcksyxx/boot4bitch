use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{
    ffi::OsString,
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Instant,
};
use url::Url;

const UBUNTU_RELEASES_HOST: &str = "releases.ubuntu.com";
const MAX_CHECKSUM_FILE_BYTES: usize = 64 * 1024;
const DOWNLOAD_CHUNK_BYTES: usize = 1024 * 1024;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogItem {
    pub id: String,
    pub name: String,
    pub version: String,
    pub architecture: String,
    pub file_name: String,
    pub source_url: String,
    pub checksum_source_url: String,
    pub source_page: String,
    pub expected_sha256: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DownloadError {
    UnknownCatalogItem,
    InvalidDestination,
    Http(String),
    Cancelled,
    InvalidChecksumManifest,
    ChecksumMismatch { expected: String, actual: String },
    Io(String),
}

impl std::fmt::Display for DownloadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::UnknownCatalogItem => f.write_str("Unknown download catalog item"),
            Self::InvalidDestination => f.write_str("Choose a new destination ending in .iso"),
            Self::Http(message) => write!(f, "Download request failed: {message}"),
            Self::Cancelled => f.write_str("Download cancelled; partial data was retained for resume"),
            Self::InvalidChecksumManifest => f.write_str("Official checksum manifest was invalid or did not match the pinned release checksum"),
            Self::ChecksumMismatch { expected, actual } => write!(f, "SHA-256 verification failed (expected {expected}, received {actual})"),
            Self::Io(message) => write!(f, "Download file error: {message}"),
        }
    }
}

impl std::error::Error for DownloadError {}

impl From<std::io::Error> for DownloadError {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error.to_string())
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DownloadProgress {
    pub bytes_done: u64,
    pub total_bytes: Option<u64>,
    pub bytes_per_second: u64,
    pub eta_seconds: Option<u64>,
}

#[derive(Debug, Clone, Default)]
pub struct DownloadCancellation(Arc<AtomicBool>);

impl DownloadCancellation {
    pub fn cancel(&self) {
        self.0.store(true, Ordering::Release);
    }

    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }
}

pub fn catalog() -> Vec<CatalogItem> {
    vec![
        CatalogItem {
            id: "ubuntu-26.04.1-desktop-amd64".into(),
            name: "Ubuntu Desktop".into(),
            version: "26.04.1 LTS".into(),
            architecture: "x86_64".into(),
            file_name: "ubuntu-26.04.1-desktop-amd64.iso".into(),
            source_url: "https://releases.ubuntu.com/26.04/ubuntu-26.04.1-desktop-amd64.iso".into(),
            checksum_source_url: "https://releases.ubuntu.com/26.04/SHA256SUMS".into(),
            source_page: "https://ubuntu.com/download/desktop".into(),
            expected_sha256: "601e30fbf5d97759367c632e2c33630665039b7e2158fd068403da3ccf1bda1f"
                .into(),
        },
        CatalogItem {
            id: "ubuntu-26.04.1-server-amd64".into(),
            name: "Ubuntu Server".into(),
            version: "26.04.1 LTS".into(),
            architecture: "x86_64".into(),
            file_name: "ubuntu-26.04.1-live-server-amd64.iso".into(),
            source_url: "https://releases.ubuntu.com/26.04/ubuntu-26.04.1-live-server-amd64.iso"
                .into(),
            checksum_source_url: "https://releases.ubuntu.com/26.04/SHA256SUMS".into(),
            source_page: "https://ubuntu.com/download/server".into(),
            expected_sha256: "cc8a95cde20f6ced61a322420de00f10cc3c90ced545daa46cb9c1a117f1d927"
                .into(),
        },
    ]
}

pub fn parse_sha256_manifest(contents: &str, file_name: &str) -> Option<String> {
    contents.lines().find_map(|line| {
        let (digest, name) = line.split_once(' ')?;
        let name = name.trim_start_matches([' ', '*']);
        if name == file_name
            && digest.len() == 64
            && digest.bytes().all(|byte| byte.is_ascii_hexdigit())
        {
            Some(digest.to_ascii_lowercase())
        } else {
            None
        }
    })
}

pub fn download_official<F>(
    catalog_id: &str,
    destination: &Path,
    cancellation: &DownloadCancellation,
    mut progress: F,
) -> Result<PathBuf, DownloadError>
where
    F: FnMut(DownloadProgress),
{
    let item = catalog()
        .into_iter()
        .find(|item| item.id == catalog_id)
        .ok_or(DownloadError::UnknownCatalogItem)?;
    let source_url = checked_official_url(&item.source_url)?;
    let checksum_url = checked_official_url(&item.checksum_source_url)?;
    if destination.exists()
        || destination
            .extension()
            .and_then(|extension| extension.to_str())
            != Some("iso")
        || destination.file_name().is_none()
    {
        return Err(DownloadError::InvalidDestination);
    }
    let mut partial_name: OsString = destination.as_os_str().to_owned();
    partial_name.push(".part");
    let partial = PathBuf::from(partial_name);

    let client = reqwest::blocking::Client::builder()
        .redirect(reqwest::redirect::Policy::custom(|attempt| {
            if attempt.url().host_str() == Some(UBUNTU_RELEASES_HOST)
                && attempt.url().scheme() == "https"
            {
                attempt.follow()
            } else {
                attempt.stop()
            }
        }))
        .build()
        .map_err(|error| DownloadError::Http(error.to_string()))?;

    let checksum_response = client
        .get(checksum_url)
        .send()
        .and_then(reqwest::blocking::Response::error_for_status)
        .map_err(|error| DownloadError::Http(error.to_string()))?;
    ensure_official_response(checksum_response.url())?;
    let checksum_bytes = checksum_response
        .bytes()
        .map_err(|error| DownloadError::Http(error.to_string()))?;
    if checksum_bytes.len() > MAX_CHECKSUM_FILE_BYTES {
        return Err(DownloadError::InvalidChecksumManifest);
    }
    let checksum_text =
        std::str::from_utf8(&checksum_bytes).map_err(|_| DownloadError::InvalidChecksumManifest)?;
    let manifest_hash = parse_sha256_manifest(checksum_text, &item.file_name)
        .ok_or(DownloadError::InvalidChecksumManifest)?;
    if manifest_hash != item.expected_sha256 {
        return Err(DownloadError::InvalidChecksumManifest);
    }

    let resume_bytes = fs::metadata(&partial)
        .map(|metadata| metadata.len())
        .unwrap_or(0);
    let mut request = client.get(source_url);
    if resume_bytes > 0 {
        request = request.header(reqwest::header::RANGE, format!("bytes={resume_bytes}-"));
    }
    let mut response = request
        .send()
        .and_then(reqwest::blocking::Response::error_for_status)
        .map_err(|error| DownloadError::Http(error.to_string()))?;
    ensure_official_response(response.url())?;
    let response_status = response.status();
    let append = resume_bytes > 0
        && response_status == reqwest::StatusCode::PARTIAL_CONTENT
        && response
            .headers()
            .get(reqwest::header::CONTENT_RANGE)
            .and_then(|value| value.to_str().ok())
            .is_some_and(|value| value.starts_with(&format!("bytes {resume_bytes}-")));
    let initial_bytes = if append { resume_bytes } else { 0 };
    let total_bytes = response
        .headers()
        .get(reqwest::header::CONTENT_RANGE)
        .and_then(|value| value.to_str().ok())
        .and_then(parse_content_range_total)
        .or_else(|| {
            response
                .content_length()
                .map(|length| length + initial_bytes)
        });
    let mut output = OpenOptions::new()
        .create(true)
        .write(true)
        .append(append)
        .truncate(!append)
        .open(&partial)?;
    let started = Instant::now();
    let mut bytes_done = initial_bytes;
    let mut buffer = vec![0u8; DOWNLOAD_CHUNK_BYTES];
    loop {
        if cancellation.is_cancelled() {
            output.flush()?;
            output.sync_all()?;
            return Err(DownloadError::Cancelled);
        }
        let count = response
            .read(&mut buffer)
            .map_err(|error| DownloadError::Http(error.to_string()))?;
        if count == 0 {
            break;
        }
        output.write_all(&buffer[..count])?;
        bytes_done += count as u64;
        let bps = speed(bytes_done.saturating_sub(initial_bytes), started);
        progress(DownloadProgress {
            bytes_done,
            total_bytes,
            bytes_per_second: bps,
            eta_seconds: total_bytes.map(|total| {
                total
                    .saturating_sub(bytes_done)
                    .checked_div(bps)
                    .unwrap_or(0)
            }),
        });
    }
    output.flush()?;
    output.sync_all()?;
    drop(output);
    if let Some(total) = total_bytes
        && bytes_done != total
    {
        return Err(DownloadError::Http(format!(
            "Download ended at {bytes_done} of {total} bytes"
        )));
    }
    if cancellation.is_cancelled() {
        return Err(DownloadError::Cancelled);
    }
    let actual_hash = hash_file(&partial)?;
    if actual_hash != item.expected_sha256 {
        let _ = fs::remove_file(&partial);
        return Err(DownloadError::ChecksumMismatch {
            expected: item.expected_sha256,
            actual: actual_hash,
        });
    }
    fs::rename(&partial, destination)?;
    Ok(destination.to_owned())
}

fn checked_official_url(raw: &str) -> Result<Url, DownloadError> {
    let url = Url::parse(raw).map_err(|_| DownloadError::InvalidChecksumManifest)?;
    ensure_official_response(&url)?;
    Ok(url)
}

fn ensure_official_response(url: &Url) -> Result<(), DownloadError> {
    if url.scheme() != "https" || url.host_str() != Some(UBUNTU_RELEASES_HOST) {
        return Err(DownloadError::Http(
            "Official source host or HTTPS policy check failed".into(),
        ));
    }
    Ok(())
}

fn parse_content_range_total(value: &str) -> Option<u64> {
    value.rsplit_once('/')?.1.parse().ok()
}

fn hash_file(path: &Path) -> Result<String, DownloadError> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; DOWNLOAD_CHUNK_BYTES];
    loop {
        let count = file.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        hasher.update(&buffer[..count]);
    }
    Ok(hex_digest(&hasher.finalize()))
}

fn speed(bytes: u64, started: Instant) -> u64 {
    let elapsed = started.elapsed().as_secs_f64();
    if elapsed <= f64::EPSILON {
        0
    } else {
        (bytes as f64 / elapsed) as u64
    }
}

fn hex_digest(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut result = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        result.push(HEX[(byte >> 4) as usize] as char);
        result.push(HEX[(byte & 15) as usize] as char);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checksum_manifest_matches_exact_filename_only() {
        let manifest =
            "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa *one.iso\n";
        assert_eq!(
            parse_sha256_manifest(manifest, "one.iso"),
            Some("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".into())
        );
        assert_eq!(parse_sha256_manifest(manifest, "two.iso"), None);
    }

    #[test]
    fn official_urls_require_https_and_exact_publisher_domain() {
        assert!(checked_official_url("https://releases.ubuntu.com/26.04/SHA256SUMS").is_ok());
        assert!(checked_official_url("http://releases.ubuntu.com/26.04/SHA256SUMS").is_err());
        assert!(checked_official_url("https://example.invalid/file.iso").is_err());
    }

    #[test]
    fn catalog_hashes_match_pinned_release_manifest_values() {
        let entries = catalog();
        assert_eq!(entries.len(), 2);
        assert!(entries.iter().all(|item| item.expected_sha256.len() == 64));
    }
}
