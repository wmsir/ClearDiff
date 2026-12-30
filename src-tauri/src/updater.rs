//! ClearDiff 原生版本检查模块（参考小悦笔记 XyNote 架构）。
//!
//! 优先查询企业自定义内网端点或国内镜像 `https://fwpt.cn/downloads/cleardiff/latest.json?t=<unix_secs>`，
//! 非企业锁定模式下若镜像不可达或未报告更新，则交叉核验 GitHub Releases API，
//! 绕过 WebView CORS/CSP 限制并匹配当前平台/架构/便携模式直链安装包。

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const DOMESTIC_MANIFEST_URL: &str = "https://fwpt.cn/downloads/cleardiff/latest.json";
const DOMESTIC_DOWNLOAD_PAGE: &str = "https://fwpt.cn/cleardiff.html";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct UpdateCheckResult {
    pub current_version: String,
    pub latest_version: String,
    pub has_update: bool,
    pub release_url: String,
    pub release_name: String,
    pub release_notes: String,
    pub published_at: String,
    pub source: String,
    pub channel: String,
    pub can_one_click_install: bool,
    pub asset_url: String,
    pub asset_name: String,
    pub asset_size: u64,
}

#[derive(Debug, Clone, Deserialize)]
struct RemoteAsset {
    name: String,
    #[serde(default)]
    browser_download_url: String,
    #[serde(default)]
    url: String,
    #[serde(default)]
    size: u64,
}

#[derive(Debug, Clone, Deserialize)]
struct DomesticManifest {
    #[serde(default)]
    version: Option<String>,
    #[serde(default)]
    tag_name: Option<String>,
    #[serde(default, rename = "betaVersion")]
    beta_version: Option<String>,
    #[serde(default, rename = "releaseUrl")]
    release_url: Option<String>,
    #[serde(default)]
    html_url: Option<String>,
    #[serde(default, rename = "betaReleaseUrl")]
    beta_release_url: Option<String>,
    #[serde(default, rename = "releaseName")]
    release_name: Option<String>,
    #[serde(default)]
    notes: Option<String>,
    #[serde(default)]
    body: Option<String>,
    #[serde(default, rename = "publishedAt")]
    published_at: Option<String>,
    #[serde(default)]
    pub_date: Option<String>,
    #[serde(default)]
    platforms: HashMap<String, serde_json::Value>,
    #[serde(default)]
    assets: Vec<RemoteAsset>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ParsedSemver {
    major: u64,
    minor: u64,
    patch: u64,
    pre: Vec<String>,
}

pub fn normalize_version(raw: &str) -> String {
    raw.trim().trim_start_matches(['v', 'V']).trim().to_string()
}

fn parse_semver(raw: &str) -> Option<ParsedSemver> {
    let clean = normalize_version(raw);
    let no_build = clean.split('+').next().unwrap_or("");
    let mut parts = no_build.splitn(2, '-');
    let core = parts.next().unwrap_or("");
    let pre_raw = parts.next().unwrap_or("").trim();
    let nums: Vec<&str> = core.split('.').collect();
    if nums.len() < 2 || nums.len() > 3 {
        return None;
    }
    let major = nums[0].parse::<u64>().ok()?;
    let minor = nums[1].parse::<u64>().ok()?;
    let patch = if nums.len() == 3 {
        nums[2].parse::<u64>().ok()?
    } else {
        0
    };
    let pre = if pre_raw.is_empty() {
        Vec::new()
    } else {
        pre_raw
            .split('.')
            .filter(|s| !s.is_empty())
            .map(ToString::to_string)
            .collect()
    };
    Some(ParsedSemver {
        major,
        minor,
        patch,
        pre,
    })
}

pub fn compare_semver(a: &str, b: &str) -> i32 {
    let (Some(pa), Some(pb)) = (parse_semver(a), parse_semver(b)) else {
        return match normalize_version(a).cmp(&normalize_version(b)) {
            std::cmp::Ordering::Greater => 1,
            std::cmp::Ordering::Less => -1,
            std::cmp::Ordering::Equal => 0,
        };
    };
    if pa.major != pb.major {
        return if pa.major > pb.major { 1 } else { -1 };
    }
    if pa.minor != pb.minor {
        return if pa.minor > pb.minor { 1 } else { -1 };
    }
    if pa.patch != pb.patch {
        return if pa.patch > pb.patch { 1 } else { -1 };
    }
    if pa.pre.is_empty() && pb.pre.is_empty() {
        return 0;
    }
    if pa.pre.is_empty() {
        return 1;
    }
    if pb.pre.is_empty() {
        return -1;
    }
    let max_len = pa.pre.len().max(pb.pre.len());
    for i in 0..max_len {
        match (pa.pre.get(i), pb.pre.get(i)) {
            (None, Some(_)) => return -1,
            (Some(_), None) => return 1,
            (Some(a_seg), Some(b_seg)) => {
                let na = a_seg.parse::<u64>().ok();
                let nb = b_seg.parse::<u64>().ok();
                match (na, nb) {
                    (Some(x), Some(y)) if x != y => return if x > y { 1 } else { -1 },
                    (Some(_), None) => return -1,
                    (None, Some(_)) => return 1,
                    _ if a_seg != b_seg => return if a_seg > b_seg { 1 } else { -1 },
                    _ => {}
                }
            }
            (None, None) => {}
        }
    }
    0
}

fn extract_url_origin(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.bytes().any(|b| b < 0x20 || b == 0x7f) {
        return None;
    }
    let (scheme, rest) = if let Some(r) = trimmed.strip_prefix("https://") {
        ("https", r)
    } else {
        ("http", trimmed.strip_prefix("http://")?)
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    if authority.is_empty()
        || authority.contains('@')
        || authority.chars().any(char::is_whitespace)
    {
        return None;
    }
    Some(format!("{scheme}://{}", authority.to_ascii_lowercase()))
}

pub fn sanitize_release_url(
    raw: Option<&str>,
    fallback: &str,
    allowed_custom_origin: Option<&str>,
) -> String {
    if let Some(val) = raw {
        let trimmed = val.trim();
        if let Some(origin) = extract_url_origin(trimmed) {
            if origin == "https://fwpt.cn" {
                return trimmed.to_string();
            }
            if let Some(custom_origin) = allowed_custom_origin {
                if origin == custom_origin {
                    return trimmed.to_string();
                }
            }
        }
    }
    fallback.to_string()
}

pub fn cache_busted_url(base: &str, ts_secs: u64) -> String {
    let sep = if base.contains('?') { '&' } else { '?' };
    format!("{base}{sep}t={ts_secs}")
}

#[allow(dead_code)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinuxPkgPref {
    AppImage,
    Deb,
    Rpm,
}

fn arch_matches(lower_name: &str, arch: &str) -> bool {
    if arch == "aarch64" || arch == "arm64" {
        lower_name.contains("aarch64") || lower_name.contains("arm64")
    } else {
        lower_name.contains("amd64") || lower_name.contains("x86_64") || lower_name.contains("x64")
    }
}

fn detect_linux_pkg_pref() -> LinuxPkgPref {
    if std::env::var_os("APPIMAGE").is_some() {
        return LinuxPkgPref::AppImage;
    }
    #[cfg(target_os = "linux")]
    {
        let has_dpkg = std::path::Path::new("/usr/bin/dpkg").exists();
        let has_rpm = std::path::Path::new("/usr/bin/rpm").exists();
        if has_dpkg && !has_rpm {
            return LinuxPkgPref::Deb;
        }
        if has_rpm && !has_dpkg {
            return LinuxPkgPref::Rpm;
        }
        if let Ok(os_release) = std::fs::read_to_string("/etc/os-release") {
            let lower = os_release.to_ascii_lowercase();
            if lower.contains("kylin")
                || lower.contains("ubuntu")
                || lower.contains("debian")
                || lower.contains("uos")
                || lower.contains("uniontech")
                || lower.contains("deepin")
            {
                return if has_dpkg {
                    LinuxPkgPref::Deb
                } else {
                    LinuxPkgPref::Rpm
                };
            }
            if lower.contains("fedora")
                || lower.contains("rhel")
                || lower.contains("centos")
                || lower.contains("openeuler")
                || lower.contains("suse")
            {
                return LinuxPkgPref::Rpm;
            }
        }
    }
    LinuxPkgPref::AppImage
}

pub fn is_running_portable() -> bool {
    std::env::current_exe()
        .ok()
        .and_then(|p| {
            p.file_name()
                .map(|n| n.to_string_lossy().to_ascii_lowercase())
        })
        .is_some_and(|name| name.contains("portable"))
}

pub fn pick_asset_for_mode_and_linux<'a>(
    names: &'a [String],
    os: &str,
    arch: &str,
    prefer_portable: bool,
    linux_pref: LinuxPkgPref,
) -> Option<&'a String> {
    let find = |pred: &dyn Fn(&str) -> bool| names.iter().find(|n| pred(&n.to_lowercase()));
    match os {
        "windows" => {
            if prefer_portable {
                find(&|n| n.ends_with("-portable.exe") && arch_matches(n, arch))
                    .or_else(|| find(&|n| n.ends_with("-setup.exe") && arch_matches(n, arch)))
                    .or_else(|| find(&|n| n.ends_with(".msi") && arch_matches(n, arch)))
                    .or_else(|| find(&|n| n.ends_with("-portable.exe")))
                    .or_else(|| find(&|n| n.ends_with("-setup.exe")))
                    .or_else(|| find(&|n| n.ends_with(".exe")))
            } else {
                find(&|n| n.ends_with("-setup.exe") && arch_matches(n, arch))
                    .or_else(|| find(&|n| n.ends_with(".msi") && arch_matches(n, arch)))
                    .or_else(|| find(&|n| n.ends_with("-portable.exe") && arch_matches(n, arch)))
                    .or_else(|| find(&|n| n.ends_with("-setup.exe")))
                    .or_else(|| find(&|n| n.ends_with(".msi")))
                    .or_else(|| find(&|n| n.ends_with(".exe")))
            }
        }
        "macos" => {
            let is_arm = arch == "aarch64" || arch == "arm64";
            find(&|n| {
                n.ends_with(".dmg")
                    && if is_arm {
                        n.contains("arm64") || n.contains("aarch64")
                    } else {
                        n.contains("x64") || n.contains("x86_64")
                    }
            })
            .or_else(|| find(&|n| n.ends_with(".dmg")))
        }
        _ => {
            let exts: [&str; 3] = match linux_pref {
                LinuxPkgPref::AppImage => [".appimage", ".deb", ".rpm"],
                LinuxPkgPref::Deb => [".deb", ".appimage", ".rpm"],
                LinuxPkgPref::Rpm => [".rpm", ".appimage", ".deb"],
            };
            for ext in exts {
                if let Some(hit) = find(&|n| n.ends_with(ext) && arch_matches(n, arch)) {
                    return Some(hit);
                }
            }
            for ext in exts {
                if let Some(hit) = find(&|n| n.ends_with(ext)) {
                    return Some(hit);
                }
            }
            None
        }
    }
}

fn pick_asset_fields(
    assets: &[RemoteAsset],
    prefer_portable: bool,
    allowed_custom_origin: Option<&str>,
) -> (String, String, u64) {
    let names: Vec<String> = assets.iter().map(|a| a.name.clone()).collect();
    let linux_pref = detect_linux_pkg_pref();
    let picked = pick_asset_for_mode_and_linux(
        &names,
        std::env::consts::OS,
        std::env::consts::ARCH,
        prefer_portable,
        linux_pref,
    )
    .and_then(|name| assets.iter().find(|a| &a.name == name));

    let Some(asset) = picked else {
        return (String::new(), String::new(), 0);
    };
    let raw_url = if !asset.browser_download_url.trim().is_empty() {
        asset.browser_download_url.as_str()
    } else {
        asset.url.as_str()
    };
    let asset_url = sanitize_release_url(Some(raw_url), "", allowed_custom_origin);
    if asset_url.is_empty() {
        return (String::new(), String::new(), 0);
    }
    (asset_url, asset.name.clone(), asset.size)
}

fn parse_domestic_manifest(
    data: DomesticManifest,
    current_version: &str,
    channel: &str,
    prefer_portable: bool,
    allowed_custom_origin: Option<&str>,
) -> Option<UpdateCheckResult> {
    let stable_raw = data.version.or(data.tag_name).unwrap_or_default();
    let raw_ver = if channel == "beta" {
        if let Some(ref bv) = data.beta_version {
            if compare_semver(
                bv,
                if stable_raw.is_empty() {
                    "0.0.0"
                } else {
                    &stable_raw
                },
            ) >= 0
            {
                bv.clone()
            } else {
                stable_raw
            }
        } else {
            stable_raw
        }
    } else {
        stable_raw
    };
    let latest_version = normalize_version(&raw_ver);
    if latest_version.is_empty() {
        return None;
    }
    let current_norm = normalize_version(current_version);
    let raw_url = if channel == "beta" {
        data.beta_release_url.or(data.release_url).or(data.html_url)
    } else {
        data.release_url.or(data.html_url)
    };
    let (asset_url, asset_name, asset_size) =
        pick_asset_fields(&data.assets, prefer_portable, allowed_custom_origin);

    Some(UpdateCheckResult {
        current_version: current_norm.clone(),
        has_update: compare_semver(&latest_version, &current_norm) > 0,
        release_name: data
            .release_name
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| format!("v{latest_version}")),
        latest_version,
        release_url: sanitize_release_url(
            raw_url.as_deref(),
            DOMESTIC_DOWNLOAD_PAGE,
            allowed_custom_origin,
        ),
        release_notes: data
            .notes
            .or(data.body)
            .unwrap_or_default()
            .trim()
            .to_string(),
        published_at: data
            .published_at
            .or(data.pub_date)
            .unwrap_or_default()
            .trim()
            .to_string(),
        source: "fwpt".to_string(),
        channel: channel.to_string(),
        can_one_click_install: !data.platforms.is_empty(),
        asset_url,
        asset_name,
        asset_size,
    })
}

/// Exchanges a direct `https://fwpt.cn/downloads/cleardiff/...` installer URL for a short-lived,
/// IP-bound client self-update download URL using only local software identity (no user login needed).
pub fn resolve_client_update_download_url(raw_url: &str) -> String {
    let trimmed = raw_url.trim();
    let path = if let Some(rest) = trimmed.strip_prefix("https://fwpt.cn") {
        rest.split(['?', '#']).next().unwrap_or("")
    } else if let Some(rest) = trimmed.strip_prefix("https://www.fwpt.cn") {
        rest.split(['?', '#']).next().unwrap_or("")
    } else {
        return trimmed.to_string();
    };
    if !path.starts_with("/downloads/cleardiff/")
        || path.ends_with("/latest.json")
        || path.ends_with("/SHA256SUMS.txt")
    {
        return trimmed.to_string();
    }
    let current = env!("CARGO_PKG_VERSION");
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(4))
        .timeout_read(Duration::from_secs(6))
        .build();
    let body = serde_json::json!({
        "app": "cleardiff",
        "version": current,
        "platform": std::env::consts::OS,
        "arch": std::env::consts::ARCH,
        "path": path,
    })
    .to_string();
    let resp = agent
        .post("https://fwpt.cn/api/v1/downloads/client-update-ticket")
        .set("User-Agent", &format!("ClearDiff/{current}"))
        .set("Accept", "application/json")
        .set("Content-Type", "application/json")
        .set("X-FWPT-Client-App", "cleardiff")
        .set("X-FWPT-Client-Version", current)
        .set("X-FWPT-Client-Platform", std::env::consts::OS)
        .set("X-FWPT-Client-Arch", std::env::consts::ARCH)
        .set("X-FWPT-Client-Intent", "self-update")
        .send_string(&body);
    if let Ok(r) = resp {
        if let Ok(txt) = r.into_string() {
            if let Ok(v) = serde_json::from_str::<serde_json::Value>(&txt) {
                if let Some(dl) = v.pointer("/data/download_url").and_then(|x| x.as_str()) {
                    if dl.starts_with("https://fwpt.cn/") {
                        return dl.to_string();
                    }
                }
            }
        }
    }
    trimmed.to_string()
}

fn fetch_json_text(
    agent: &ureq::Agent,
    url: &str,
    current: &str,
    accept: &str,
) -> Result<String, String> {
    let resp = agent
        .get(url)
        .set("User-Agent", &format!("ClearDiff/{current}"))
        .set("Accept", accept)
        .set("Cache-Control", "no-cache")
        .set("Pragma", "no-cache")
        .set("X-FWPT-Client-App", "cleardiff")
        .set("X-FWPT-Client-Version", current)
        .set("X-FWPT-Client-Platform", std::env::consts::OS)
        .set("X-FWPT-Client-Arch", std::env::consts::ARCH)
        .set("X-FWPT-Client-Intent", "self-update")
        .call();

    match resp {
        Ok(r) => {
            use std::io::Read as _;
            const MAX_MANIFEST_BYTES: u64 = 1024 * 1024;
            let mut buf = Vec::new();
            r.into_reader()
                .take(MAX_MANIFEST_BYTES + 1)
                .read_to_end(&mut buf)
                .map_err(|e| format!("读取更新信息失败 / Failed to read update manifest: {e}"))?;
            if buf.len() as u64 > MAX_MANIFEST_BYTES {
                return Err("更新清单体积超过安全上限 / Update manifest exceeds 1 MB limit".to_string());
            }
            String::from_utf8(buf)
                .map_err(|e| format!("更新清单编码无效 / Invalid update manifest UTF-8: {e}"))
        }
        Err(ureq::Error::Status(403, _)) | Err(ureq::Error::Status(429, _)) => {
            Err("检查太频繁，请稍后再试 / Too many update checks, please try again later".to_string())
        }
        Err(ureq::Error::Status(code, _)) => {
            Err(format!("更新服务器返回错误（{code}） / Update server returned error ({code})"))
        }
        Err(_) => Err(
            "连不上更新服务器，请检查网络后再试 / Unable to reach update server, please check your network and try again"
                .to_string(),
        ),
    }
}

pub fn check(
    channel: &str,
    custom_endpoint: Option<&str>,
    prefer_portable: bool,
) -> Result<UpdateCheckResult, String> {
    let current = env!("CARGO_PKG_VERSION");
    let ch = if channel == "beta" { "beta" } else { "stable" };
    let now_secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);

    let custom = custom_endpoint
        .map(str::trim)
        .filter(|u| extract_url_origin(u).is_some());
    let custom_origin = custom.and_then(extract_url_origin);
    let is_custom_enterprise = custom.is_some();
    let manifest_base = custom.unwrap_or(DOMESTIC_MANIFEST_URL);
    let manifest_url = cache_busted_url(manifest_base, now_secs);

    let agent = ureq::AgentBuilder::new()
        .redirects(0)
        .timeout_connect(Duration::from_secs(6))
        .timeout(Duration::from_secs(12))
        .build();

    let mut primary_err: Option<String> = None;
    let domestic = match fetch_json_text(&agent, &manifest_url, current, "application/json") {
        Ok(text) => serde_json::from_str::<DomesticManifest>(text.trim_start_matches('\u{feff}'))
            .ok()
            .and_then(|m| {
                parse_domestic_manifest(
                    m,
                    current,
                    ch,
                    prefer_portable,
                    custom_origin.as_deref(),
                )
            }),
        Err(e) => {
            primary_err = Some(e);
            None
        }
    };

    if is_custom_enterprise {
        return domestic.ok_or_else(|| {
            primary_err.unwrap_or_else(|| "Enterprise update manifest unreachable".to_string())
        });
    }

    domestic.ok_or_else(|| primary_err.unwrap_or_else(|| "Invalid release payload".to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn semver_ordering() {
        assert!(compare_semver("1.3.1", "1.3.0") > 0);
        assert!(compare_semver("1.3.1-beta.2", "1.3.1-beta.1") > 0);
        assert!(compare_semver("1.3.1-beta.1", "1.3.1") < 0);
        assert_eq!(compare_semver("v1.3.1", "1.3.1"), 0);
    }

    #[test]
    fn picks_cleardiff_assets_by_platform_and_portable_mode() {
        let names: Vec<String> = [
            "SHA256SUMS.txt",
            "ClearDiff_1.3.1_x64-setup.exe",
            "ClearDiff-1.3.1-windows-x64-portable.exe",
            "ClearDiff_1.3.1_aarch64.dmg",
            "ClearDiff_1.3.1_x64.dmg",
            "ClearDiff_1.3.1_amd64.deb",
            "ClearDiff_1.3.1_amd64.AppImage",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();

        assert_eq!(
            pick_asset_for_mode_and_linux(&names, "windows", "x86_64", false, LinuxPkgPref::Deb)
                .unwrap(),
            "ClearDiff_1.3.1_x64-setup.exe"
        );
        assert_eq!(
            pick_asset_for_mode_and_linux(&names, "windows", "x86_64", true, LinuxPkgPref::Deb)
                .unwrap(),
            "ClearDiff-1.3.1-windows-x64-portable.exe"
        );
        assert_eq!(
            pick_asset_for_mode_and_linux(&names, "macos", "aarch64", false, LinuxPkgPref::Deb)
                .unwrap(),
            "ClearDiff_1.3.1_aarch64.dmg"
        );
        assert_eq!(
            pick_asset_for_mode_and_linux(&names, "linux", "x86_64", false, LinuxPkgPref::AppImage)
                .unwrap(),
            "ClearDiff_1.3.1_amd64.AppImage"
        );
    }

    #[test]
    fn cache_busted_url_appends_timestamp() {
        assert_eq!(
            cache_busted_url("https://fwpt.cn/downloads/cleardiff/latest.json", 99),
            "https://fwpt.cn/downloads/cleardiff/latest.json?t=99"
        );
    }
}
