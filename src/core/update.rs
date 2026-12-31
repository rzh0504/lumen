use anyhow::{Context, Result, bail};
use sha2::{Digest, Sha256};

pub const LATEST_PAGE_URL: &str = "https://github.com/rzh0504/lumen/releases/latest";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReleaseInfo {
    pub tag_name: String,
    pub version: String,
    pub download_url: String,
    pub checksum_url: String,
    pub page_url: String,
}

pub fn release_info_from_location(
    location: &str,
    current_version: &str,
) -> Result<Option<ReleaseInfo>> {
    let (_, rest) = location
        .split_once("/releases/tag/")
        .context("最新版本地址格式无效")?;
    let tag = rest.split(['?', '#', '/']).next().unwrap_or("").trim();
    if tag.is_empty()
        || tag.len() > 100
        || !tag
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_' | '-'))
    {
        bail!("发布标签格式无效");
    }
    let version_str = tag.strip_prefix('v').unwrap_or(tag);
    let version = semver::Version::parse(version_str).context("无法解析最新版本号")?;
    let current = semver::Version::parse(current_version).context("当前版本号无效")?;
    if version <= current {
        return Ok(None);
    }
    let page_url = format!("https://github.com/rzh0504/lumen/releases/tag/{tag}");
    let download_url = format!(
        "https://github.com/rzh0504/lumen/releases/download/{tag}/Lumen-Setup-{version_str}.exe"
    );
    let checksum_url = format!("{download_url}.sha256");
    Ok(Some(ReleaseInfo {
        tag_name: tag.to_string(),
        version: version_str.to_string(),
        download_url,
        checksum_url,
        page_url,
    }))
}

pub fn verify_sha256(data: &[u8], checksum_text: &str) -> Result<()> {
    let expected = checksum_text
        .split_whitespace()
        .next()
        .context("校验文件为空")?;
    if expected.len() != 64 || !expected.bytes().all(|b| b.is_ascii_hexdigit()) {
        bail!("校验值格式无效");
    }
    let digest = Sha256::digest(data);
    let actual: String = digest.iter().map(|byte| format!("{byte:02x}")).collect();
    if !actual.eq_ignore_ascii_case(expected) {
        bail!("安装包 SHA256 校验不匹配");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_newer_release_location_into_urls() {
        let info = release_info_from_location(
            "https://github.com/rzh0504/lumen/releases/tag/v0.2.0",
            "0.1.1",
        )
        .unwrap()
        .unwrap();
        assert_eq!(info.tag_name, "v0.2.0");
        assert_eq!(info.version, "0.2.0");
        assert_eq!(
            info.download_url,
            "https://github.com/rzh0504/lumen/releases/download/v0.2.0/Lumen-Setup-0.2.0.exe"
        );
        assert_eq!(info.checksum_url, format!("{}.sha256", info.download_url));
        assert_eq!(
            info.page_url,
            "https://github.com/rzh0504/lumen/releases/tag/v0.2.0"
        );
    }

    #[test]
    fn ignores_equal_or_older_release() {
        assert!(
            release_info_from_location(
                "https://github.com/rzh0504/lumen/releases/tag/v0.1.1",
                "0.1.1"
            )
            .unwrap()
            .is_none()
        );
        assert!(
            release_info_from_location(
                "https://github.com/rzh0504/lumen/releases/tag/v0.1.0",
                "0.1.1"
            )
            .unwrap()
            .is_none()
        );
    }

    #[test]
    fn strips_query_suffix_and_rejects_malformed_tags() {
        let info = release_info_from_location(
            "https://github.com/rzh0504/lumen/releases/tag/v0.2.0/?utm=1",
            "0.1.1",
        )
        .unwrap()
        .unwrap();
        assert_eq!(info.tag_name, "v0.2.0");
        assert!(
            release_info_from_location("https://github.com/rzh0504/lumen/releases", "0.1.1")
                .is_err()
        );
        assert!(
            release_info_from_location(
                "https://github.com/rzh0504/lumen/releases/tag/v0.2.0%2Fevil",
                "0.1.1"
            )
            .is_err()
        );
        assert!(
            release_info_from_location(
                "https://github.com/rzh0504/lumen/releases/tag/vnotsemver",
                "0.1.1"
            )
            .is_err()
        );
    }

    #[test]
    fn sha256_checksum_verifies_known_digest_and_formats() {
        let hash = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        assert!(verify_sha256(b"abc", hash).is_ok());
        assert!(verify_sha256(b"abc", &format!("{}  setup.exe", hash.to_uppercase())).is_ok());
        assert!(verify_sha256(b"abd", hash).is_err());
        assert!(verify_sha256(b"abc", "not-a-hash").is_err());
    }
}
