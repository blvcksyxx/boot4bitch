#[cfg(feature = "desktop")]
pub mod app;
pub mod devices;
#[cfg(feature = "desktop")]
pub mod downloads;
pub mod flash;
pub mod flash_request;
pub mod images;
#[cfg(feature = "desktop")]
pub mod ipc;
pub mod planner;
#[cfg(all(feature = "desktop", target_os = "linux"))]
pub mod privileged;
pub mod windows_installer;
#[cfg(all(
    target_os = "windows",
    any(feature = "desktop", feature = "windows-broker")
))]
pub mod windows_privileged;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Boot4BitchError {
    Io(String),
    UnsupportedPlatform(&'static str),
}

impl std::fmt::Display for Boot4BitchError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(message) => write!(f, "I/O error: {message}"),
            Self::UnsupportedPlatform(message) => f.write_str(message),
        }
    }
}

impl std::error::Error for Boot4BitchError {}
