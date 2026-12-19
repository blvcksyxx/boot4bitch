use sha2::{Digest, Sha256};
use std::{
    fs::File,
    io::{Read, Seek, SeekFrom, Write},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Instant,
};

pub const CHUNK_BYTES: usize = 4 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FlashError {
    Cancelled,
    TargetTooSmall { image_bytes: u64, target_bytes: u64 },
    VerificationFailed,
    Io(String),
}

impl std::fmt::Display for FlashError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Cancelled => {
                f.write_str("Operation cancelled; target may contain incomplete data")
            }
            Self::TargetTooSmall {
                image_bytes,
                target_bytes,
            } => write!(
                f,
                "Target is too small ({target_bytes} bytes) for image ({image_bytes} bytes)"
            ),
            Self::VerificationFailed => f.write_str("Written data did not match the source image"),
            Self::Io(message) => write!(f, "Storage I/O error: {message}"),
        }
    }
}

impl std::error::Error for FlashError {}

impl From<std::io::Error> for FlashError {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error.to_string())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FlashPhase {
    Writing,
    Verifying,
    Complete,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FlashProgress {
    pub phase: FlashPhase,
    pub bytes_done: u64,
    pub total_bytes: u64,
    pub bytes_per_second: u64,
    pub eta_seconds: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FlashReport {
    pub bytes_written: u64,
    pub sha256: String,
}

/// Target handles expose only the operations required by the flash engine.
/// The production privileged broker and tests implement this trait separately.
pub trait FlashTarget: Read + Write + Seek {
    fn flush_storage(&mut self) -> std::io::Result<()>;
}

impl FlashTarget for File {
    fn flush_storage(&mut self) -> std::io::Result<()> {
        self.flush()?;
        self.sync_all()
    }
}

#[derive(Debug, Clone, Default)]
pub struct CancellationToken(Arc<AtomicBool>);

impl CancellationToken {
    pub fn cancel(&self) {
        self.0.store(true, Ordering::Release);
    }

    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }
}

pub fn write_and_verify<R, W, F>(
    source: &mut R,
    target: &mut W,
    target_bytes: u64,
    cancellation: &CancellationToken,
    mut report_progress: F,
) -> Result<FlashReport, FlashError>
where
    R: Read + Seek,
    W: FlashTarget,
    F: FnMut(FlashProgress),
{
    let total_bytes = source.seek(SeekFrom::End(0))?;
    source.seek(SeekFrom::Start(0))?;
    if total_bytes == 0 {
        return Err(FlashError::Io("Source image is empty".into()));
    }
    if total_bytes > target_bytes {
        return Err(FlashError::TargetTooSmall {
            image_bytes: total_bytes,
            target_bytes,
        });
    }
    target.seek(SeekFrom::Start(0))?;
    let started = Instant::now();
    let mut source_hash = Sha256::new();
    let mut buffer = vec![0u8; CHUNK_BYTES];
    let mut bytes_written = 0u64;
    loop {
        if cancellation.is_cancelled() {
            target.flush_storage()?;
            return Err(FlashError::Cancelled);
        }
        let count = source.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        target.write_all(&buffer[..count])?;
        source_hash.update(&buffer[..count]);
        bytes_written += count as u64;
        report_progress(progress(
            FlashPhase::Writing,
            bytes_written,
            total_bytes,
            started,
        ));
    }
    target.flush_storage()?;
    let source_digest = source_hash.finalize();

    target.seek(SeekFrom::Start(0))?;
    let mut target_hash = Sha256::new();
    let mut bytes_verified = 0u64;
    loop {
        if cancellation.is_cancelled() {
            return Err(FlashError::Cancelled);
        }
        let remaining = total_bytes.saturating_sub(bytes_verified);
        if remaining == 0 {
            break;
        }
        let read_size = remaining.min(buffer.len() as u64) as usize;
        let count = target.read(&mut buffer[..read_size])?;
        if count == 0 {
            break;
        }
        target_hash.update(&buffer[..count]);
        bytes_verified += count as u64;
        report_progress(progress(
            FlashPhase::Verifying,
            bytes_verified,
            total_bytes,
            started,
        ));
    }
    if bytes_verified != total_bytes || target_hash.finalize() != source_digest {
        return Err(FlashError::VerificationFailed);
    }
    report_progress(FlashProgress {
        phase: FlashPhase::Complete,
        bytes_done: total_bytes,
        total_bytes,
        bytes_per_second: speed(bytes_written, started),
        eta_seconds: 0,
    });
    Ok(FlashReport {
        bytes_written,
        sha256: hex_digest(&source_digest),
    })
}

fn progress(phase: FlashPhase, done: u64, total: u64, started: Instant) -> FlashProgress {
    let bps = speed(done, started);
    FlashProgress {
        phase,
        bytes_done: done,
        total_bytes: total,
        bytes_per_second: bps,
        eta_seconds: total.saturating_sub(done).checked_div(bps).unwrap_or(0),
    }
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
        result.push(HEX[(byte & 0x0f) as usize] as char);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::OpenOptions;
    use std::io::Read;
    use std::path::PathBuf;

    #[test]
    fn disposable_image_write_flushes_and_verifies_exact_bytes() {
        let source_data = (0..200_000)
            .map(|index| (index % 251) as u8)
            .collect::<Vec<_>>();
        let source_path = test_path("flash-source.img");
        let target_path = test_path("flash-target.img");
        std::fs::write(&source_path, &source_data).unwrap();
        let mut source = File::open(&source_path).unwrap();
        let mut target = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(true)
            .open(&target_path)
            .unwrap();
        target.set_len(source_data.len() as u64 + 4096).unwrap();
        let cancellation = CancellationToken::default();
        let mut phases = Vec::new();
        let report = write_and_verify(
            &mut source,
            &mut target,
            source_data.len() as u64 + 4096,
            &cancellation,
            |progress| phases.push(progress.phase),
        )
        .unwrap();
        assert_eq!(report.bytes_written, source_data.len() as u64);
        target.seek(SeekFrom::Start(0)).unwrap();
        let mut actual = vec![0; source_data.len()];
        target.read_exact(&mut actual).unwrap();
        assert_eq!(actual, source_data);
        assert!(phases.contains(&FlashPhase::Writing));
        assert!(phases.contains(&FlashPhase::Verifying));
        assert_eq!(phases.last(), Some(&FlashPhase::Complete));
        drop(target);
        drop(source);
        let _ = std::fs::remove_file(source_path);
        let _ = std::fs::remove_file(target_path);
    }

    #[test]
    fn too_small_virtual_target_is_rejected_before_writing() {
        let source_path = test_path("small-source.img");
        let target_path = test_path("small-target.img");
        std::fs::write(&source_path, vec![1u8; 1024]).unwrap();
        std::fs::write(&target_path, vec![0u8; 512]).unwrap();
        let mut source = File::open(&source_path).unwrap();
        let mut target = OpenOptions::new()
            .read(true)
            .write(true)
            .open(&target_path)
            .unwrap();
        let error = write_and_verify(
            &mut source,
            &mut target,
            512,
            &CancellationToken::default(),
            |_| {},
        )
        .unwrap_err();
        assert!(matches!(error, FlashError::TargetTooSmall { .. }));
        let mut actual = Vec::new();
        target.read_to_end(&mut actual).unwrap();
        assert!(actual.iter().all(|byte| *byte == 0));
        drop(target);
        let _ = std::fs::remove_file(source_path);
        let _ = std::fs::remove_file(target_path);
    }

    #[test]
    fn cancelled_operation_never_reports_success() {
        let source_path = test_path("cancel-source.img");
        let target_path = test_path("cancel-target.img");
        std::fs::write(&source_path, vec![1u8; 64]).unwrap();
        std::fs::write(&target_path, vec![0u8; 64]).unwrap();
        let mut source = File::open(&source_path).unwrap();
        let mut target = OpenOptions::new()
            .read(true)
            .write(true)
            .open(&target_path)
            .unwrap();
        let cancellation = CancellationToken::default();
        cancellation.cancel();
        assert_eq!(
            write_and_verify(&mut source, &mut target, 64, &cancellation, |_| {}),
            Err(FlashError::Cancelled)
        );
        drop(target);
        let _ = std::fs::remove_file(source_path);
        let _ = std::fs::remove_file(target_path);
    }

    fn test_path(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("boot4bitch-{}-{name}", std::process::id()))
    }
}
