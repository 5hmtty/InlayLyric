//! GitHub Release 最新版本检查。

use serde::{Deserialize, Serialize};
use std::time::Duration;

const REPO_URL: &str = "https://github.com/5hmtty/InlayLyric";
const LATEST_RELEASE_API: &str =
    "https://api.github.com/repos/5hmtty/InlayLyric/releases/latest";

#[derive(Debug, Clone, Serialize)]
pub struct UpdateInfo {
    pub current_version: String,
    pub latest_version: String,
    pub has_update: bool,
    pub release_url: String,
}

#[derive(Debug, Deserialize)]
struct Release {
    tag_name: Option<String>,
    name: Option<String>,
    html_url: Option<String>,
}

fn normalize_version(raw: &str) -> String {
    raw.trim().trim_start_matches(['v', 'V']).trim().to_string()
}

fn version_parts(raw: &str) -> Vec<u64> {
    let value = normalize_version(raw);
    let core = value.split(['-', '+']).next().unwrap_or(&value);
    core.split('.')
        .map(|part| {
            part.chars()
                .take_while(|c| c.is_ascii_digit())
                .collect::<String>()
                .parse::<u64>()
                .unwrap_or(0)
        })
        .collect()
}

fn is_newer(latest: &str, current: &str) -> bool {
    let latest = version_parts(latest);
    let current = version_parts(current);
    let len = latest.len().max(current.len());
    for index in 0..len {
        let left = latest.get(index).copied().unwrap_or(0);
        let right = current.get(index).copied().unwrap_or(0);
        if left != right {
            return left > right;
        }
    }
    false
}

fn release_url(raw: Option<String>) -> String {
    raw.filter(|url| url.starts_with(&format!("{REPO_URL}/")))
        .unwrap_or_else(|| format!("{REPO_URL}/releases/latest"))
}

pub async fn check_latest() -> Result<UpdateInfo, String> {
    let current_version = env!("CARGO_PKG_VERSION").to_string();
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(8))
        .build()
        .map_err(|e| format!("检查更新失败: {e}"))?;
    let response = client
        .get(LATEST_RELEASE_API)
        .header(reqwest::header::USER_AGENT, "InlayLyric")
        .header(reqwest::header::ACCEPT, "application/vnd.github+json")
        .send()
        .await
        .map_err(|e| format!("检查更新失败: {e}"))?;
    if !response.status().is_success() {
        return Err(format!("检查更新失败: HTTP {}", response.status()));
    }
    let release: Release = response
        .json()
        .await
        .map_err(|e| format!("解析更新信息失败: {e}"))?;
    let latest_version = normalize_version(
        release
            .tag_name
            .or(release.name)
            .as_deref()
            .unwrap_or_default(),
    );
    if latest_version.is_empty() {
        return Err("更新信息缺少版本号".into());
    }
    Ok(UpdateInfo {
        has_update: is_newer(&latest_version, &current_version),
        current_version,
        latest_version,
        release_url: release_url(release.html_url),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compares_version_numbers() {
        assert!(is_newer("v1.0.1", "1.0.0"));
        assert!(is_newer("1.10.0", "1.9.9"));
        assert!(!is_newer("1.0.0", "1.0.0"));
        assert!(!is_newer("v1.0.0", "1.0.1"));
        assert!(!is_newer("", "1.0.0"));
    }

    #[test]
    fn strips_prefix_and_build_metadata() {
        assert_eq!(normalize_version(" v1.2.3 "), "1.2.3");
        assert!(!is_newer("1.2.3-beta.1", "1.2.3"));
    }

    #[test]
    fn only_accepts_project_release_urls() {
        assert_eq!(
            release_url(Some("https://github.com/5hmtty/InlayLyric/releases/tag/v1.0.1".into())),
            "https://github.com/5hmtty/InlayLyric/releases/tag/v1.0.1"
        );
        assert_eq!(
            release_url(Some("https://evil.example/release".into())),
            "https://github.com/5hmtty/InlayLyric/releases/latest"
        );
    }
}