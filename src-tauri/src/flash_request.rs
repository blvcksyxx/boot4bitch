use crate::images::{self, ImageCandidate, ImageKind};
use serde::{Deserialize, Serialize};

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FlashRequest {
    pub target_id: String,
    pub target_identity: String,
    pub target_capacity_bytes: u64,
    pub image_path: String,
    pub confirmation: String,
    #[serde(default)]
    pub expected_sha256: Option<String>,
}

pub fn verify_checksum_for_image(
    request: &FlashRequest,
    image: &ImageCandidate,
) -> Result<(), String> {
    if image.kind == ImageKind::WindowsIso {
        let expected = request.expected_sha256.as_deref().ok_or_else(|| {
            "Verify the Windows ISO against the SHA-256 shown on Microsoft's download page."
                .to_owned()
        })?;
        if expected.len() != 64 || !expected.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err("The Windows ISO SHA-256 value is invalid".into());
        }
        let actual = images::sha256_path(&image.path).map_err(|error| error.to_string())?;
        if actual != expected.to_ascii_lowercase() {
            return Err(format!(
                "Windows ISO SHA-256 verification failed (actual: {actual})"
            ));
        }
    } else if request.expected_sha256.is_some() {
        return Err("A Windows ISO checksum was supplied for a different image type".into());
    }
    Ok(())
}
