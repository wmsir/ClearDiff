//! Local offline OCR engine for scanned images and scanned PDFs.
//!
//! Operates 100% offline with zero network access, strict per-page timeouts,
//! automatic temporary directory cleanup, and strict argument/path sanitization.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::{clean_display_path, validate_path, CoreError, CoreResult};

/// Default per-page OCR timeout in seconds.
pub const DEFAULT_OCR_TIMEOUT_SECS: u64 = 25;
/// Maximum allowed per-page OCR timeout in seconds.
pub const MAX_OCR_TIMEOUT_SECS: u64 = 120;
/// Default maximum PDF pages processed in a single OCR job.
pub const DEFAULT_OCR_MAX_PAGES: usize = 50;
/// Hard ceiling on PDF pages per OCR job.
pub const MAX_OCR_PAGES_CAP: usize = 200;
/// Default rasterization DPI when OCRing scanned PDF pages.
pub const DEFAULT_OCR_DPI: u32 = 200;

const MAX_CMD_OUTPUT_BYTES: usize = 8 * 1024 * 1024;
const PROBE_TIMEOUT_SECS: u64 = 4;

static TEMP_DIR_SEQ: AtomicU64 = AtomicU64::new(1);

/// Local offline OCR backend kind discovered on the current host.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum OcrEngineKind {
    Custom,
    Tesseract,
    WindowsWinRt,
    MacOsVision,
    Unavailable,
}

/// Information about the detected local offline OCR engine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OcrEngineInfo {
    pub available: bool,
    pub kind: OcrEngineKind,
    pub engine_name: String,
    pub binary_path: Option<String>,
    pub version: Option<String>,
    pub detail: String,
}

/// Configuration for local offline OCR execution.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct OcrOptions {
    /// Language specification such as `"chi_sim+eng"`, `"eng"`, or `"auto"`.
    pub language: Option<String>,
    /// Optional user-specified local OCR executable path.
    pub custom_binary_path: Option<String>,
    /// Strict timeout per page in seconds (default 25s, clamped to 1..=120).
    pub timeout_per_page_secs: u64,
    /// Maximum number of PDF pages to process (default 50, clamped to 1..=200).
    pub max_pages: usize,
    /// Optional password for encrypted PDF files.
    pub pdf_password: Option<String>,
    /// Rasterization DPI for PDF pages (default 200, clamped to 72..=400).
    pub dpi: u32,
}

impl Default for OcrOptions {
    fn default() -> Self {
        Self {
            language: None,
            custom_binary_path: None,
            timeout_per_page_secs: DEFAULT_OCR_TIMEOUT_SECS,
            max_pages: DEFAULT_OCR_MAX_PAGES,
            pdf_password: None,
            dpi: DEFAULT_OCR_DPI,
        }
    }
}

/// Recognized text for a single page or image.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OcrPageText {
    /// Zero-based page index.
    pub page_index: usize,
    pub text: String,
    pub elapsed_ms: u64,
}

/// Aggregated result returned by local offline OCR.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OcrResult {
    pub engine: OcrEngineInfo,
    pub text: String,
    pub pages: Vec<OcrPageText>,
    pub total_pages: usize,
    pub truncated_by_page_limit: bool,
    pub elapsed_ms: u64,
}

/// RAII temporary directory guard ensuring every temporary raster or decrypted file is removed.
pub(crate) struct TempDirGuard {
    path: PathBuf,
}

impl TempDirGuard {
    pub(crate) fn new(prefix: &str) -> CoreResult<Self> {
        let base = std::env::temp_dir();
        let pid = std::process::id();
        for _ in 0..32 {
            let seq = TEMP_DIR_SEQ.fetch_add(1, Ordering::Relaxed);
            let candidate = base.join(format!("cleardiff-{prefix}-{pid}-{seq}"));
            match std::fs::create_dir(&candidate) {
                Ok(()) => return Ok(Self { path: candidate }),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(CoreError::Io(e)),
            }
        }
        Err(CoreError::Internal(
            "无法创建本地临时工作目录 / Failed to create temporary working directory".into(),
        ))
    }

    pub(crate) fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

pub(crate) struct CommandOutput {
    pub success: bool,
    pub exit_code: Option<i32>,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

/// Executes an external command with bounded stdout/stderr pipes, optional stdin payload,
/// zero console window flashing on Windows, and strict kill-on-timeout enforcement.
pub(crate) fn run_command_with_timeout(
    mut cmd: Command,
    stdin_payload: Option<&[u8]>,
    timeout: Duration,
    max_output_bytes: usize,
) -> CoreResult<CommandOutput> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
    if stdin_payload.is_some() {
        cmd.stdin(Stdio::piped());
    } else {
        cmd.stdin(Stdio::null());
    }

    let mut child = cmd.spawn().map_err(|err| {
        CoreError::ParseError(format!(
            "无法启动本地进程 / Failed to start local process: {err}"
        ))
    })?;

    let stdin_writer = if let Some(payload) = stdin_payload {
        let owned = payload.to_vec();
        child.stdin.take().map(|mut pipe| {
            thread::spawn(move || {
                let _ = pipe.write_all(&owned);
                let _ = pipe.flush();
            })
        })
    } else {
        None
    };

    let stdout_reader = child.stdout.take().map(|pipe| {
        thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = pipe.take(max_output_bytes as u64).read_to_end(&mut buf);
            buf
        })
    });
    let stderr_reader = child.stderr.take().map(|pipe| {
        thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = pipe.take(max_output_bytes as u64).read_to_end(&mut buf);
            buf
        })
    });

    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    if let Some(h) = stdin_writer {
                        let _ = h.join();
                    }
                    if let Some(h) = stdout_reader {
                        let _ = h.join();
                    }
                    if let Some(h) = stderr_reader {
                        let _ = h.join();
                    }
                    return Err(CoreError::ParseError(format!(
                        "本地处理超时（超过 {} 秒） / Local process timed out after {}s",
                        timeout.as_secs(),
                        timeout.as_secs()
                    )));
                }
                thread::sleep(Duration::from_millis(25));
            }
            Err(err) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(CoreError::Io(err));
            }
        }
    };

    if let Some(h) = stdin_writer {
        let _ = h.join();
    }
    let stdout = stdout_reader
        .and_then(|h| h.join().ok())
        .unwrap_or_default();
    let stderr = stderr_reader
        .and_then(|h| h.join().ok())
        .unwrap_or_default();

    Ok(CommandOutput {
        success: status.success(),
        exit_code: status.code(),
        stdout,
        stderr,
    })
}

/// Locates an executable in `PATH` or platform-standard fallback directories.
pub(crate) fn find_executable_in_path(names: &[&str], extra_paths: &[&str]) -> Option<PathBuf> {
    if let Some(path_var) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path_var) {
            for name in names {
                let candidate = dir.join(name);
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
    }
    for raw in extra_paths {
        let candidate = PathBuf::from(raw);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

/// Validates an OCR language specifier (e.g. `"chi_sim+eng"`, `"zh-Hans"`, `"auto"`),
/// rejecting empty-only tokens, leading dashes, path separators, whitespace, and shell metacharacters.
pub fn validate_ocr_language(raw: &str) -> CoreResult<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("auto") {
        return Ok("auto".to_string());
    }
    if trimmed.len() > 64 {
        return Err(CoreError::InvalidInput(
            "OCR 语言参数过长（最多 64 字符） / OCR language code is too long (max 64 chars)"
                .into(),
        ));
    }
    if trimmed.starts_with('-') || trimmed.starts_with('+') || trimmed.ends_with('+') {
        return Err(CoreError::InvalidInput(
            "OCR 语言参数格式非法 / Invalid OCR language specifier".into(),
        ));
    }
    if trimmed.contains("++") || trimmed.contains("..") {
        return Err(CoreError::InvalidInput(
            "OCR 语言参数包含非法序列 / OCR language specifier contains invalid sequence".into(),
        ));
    }
    if !trimmed
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'+'))
    {
        return Err(CoreError::InvalidInput(
            "OCR 语言参数仅允许字母、数字及 _ - + 字符 / OCR language may only contain ASCII letters, digits, '_', '-', '+'".into(),
        ));
    }
    Ok(trimmed.to_string())
}

/// Validates a user-configured custom OCR executable path (must be a safe, existing regular file).
pub fn validate_custom_ocr_binary(raw: &str) -> CoreResult<PathBuf> {
    let trimmed = raw.trim().trim_matches('"');
    if trimmed.is_empty() {
        return Err(CoreError::InvalidInput(
            "自定义 OCR 程序路径不能为空 / Custom OCR binary path cannot be empty".into(),
        ));
    }
    let path = PathBuf::from(trimmed);
    validate_path(&path)?;
    if !path.is_file() {
        return Err(CoreError::NotFound(format!(
            "自定义 OCR 可执行文件不存在或不是常规文件 / Custom OCR executable not found: {}",
            clean_display_path(&path)
        )));
    }
    Ok(path)
}

fn probe_cli_version(bin: &Path) -> Option<String> {
    let mut cmd = Command::new(bin);
    cmd.arg("--version");
    let out = run_command_with_timeout(
        cmd,
        None,
        Duration::from_secs(PROBE_TIMEOUT_SECS),
        64 * 1024,
    )
    .ok()?;
    let combined = if !out.stdout.is_empty() {
        String::from_utf8_lossy(&out.stdout).into_owned()
    } else {
        String::from_utf8_lossy(&out.stderr).into_owned()
    };
    combined
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map(|s| s.chars().take(120).collect())
}

fn find_tesseract_binary() -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    {
        find_executable_in_path(
            &["tesseract.exe", "tesseract"],
            &[
                r"C:\Program Files\Tesseract-OCR\tesseract.exe",
                r"C:\Program Files (x86)\Tesseract-OCR\tesseract.exe",
            ],
        )
    }
    #[cfg(target_os = "macos")]
    {
        find_executable_in_path(
            &["tesseract"],
            &[
                "/opt/homebrew/bin/tesseract",
                "/usr/local/bin/tesseract",
                "/opt/local/bin/tesseract",
            ],
        )
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        find_executable_in_path(
            &["tesseract"],
            &["/usr/bin/tesseract", "/usr/local/bin/tesseract"],
        )
    }
}

#[cfg(target_os = "windows")]
fn find_windows_powershell() -> Option<PathBuf> {
    let mut extras: Vec<PathBuf> = Vec::new();
    if let Some(root) = std::env::var_os("SystemRoot") {
        extras.push(
            PathBuf::from(root)
                .join("System32")
                .join("WindowsPowerShell")
                .join("v1.0")
                .join("powershell.exe"),
        );
    }
    for cand in extras {
        if cand.is_file() {
            return Some(cand);
        }
    }
    find_executable_in_path(
        &["powershell.exe"],
        &[r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe"],
    )
}

#[cfg(target_os = "windows")]
const WINDOWS_WINRT_PROBE_SCRIPT: &str = r#"
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8
$ErrorActionPreference = 'Stop'
$null = [Windows.Media.Ocr.OcrEngine, Windows.Foundation, ContentType = WindowsRuntime]
$langs = @([Windows.Media.Ocr.OcrEngine]::AvailableRecognizerLanguages | ForEach-Object { $_.LanguageTag })
Write-Output ($langs -join ',')
"#;

#[cfg(target_os = "windows")]
const WINDOWS_WINRT_OCR_SCRIPT: &str = r#"
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8
$ErrorActionPreference = 'Stop'
$imgPath = $env:CLEARDIFF_OCR_IMAGE_PATH
if ([string]::IsNullOrWhiteSpace($imgPath) -or -not (Test-Path -LiteralPath $imgPath -PathType Leaf)) {
    throw 'OCR image path not found'
}
$fullPath = (Resolve-Path -LiteralPath $imgPath).Path
Add-Type -AssemblyName System.Runtime.WindowsRuntime
$asTaskGeneric = ([System.WindowsRuntimeSystemExtensions].GetMethods() | Where-Object {
    $_.Name -eq 'AsTask' -and $_.GetParameters().Count -eq 1 -and $_.GetParameters()[0].ParameterType.Name -eq 'IAsyncOperation`1'
})[0]
function Await-WinRt($WinRtTask, $ResultType) {
    $netTask = $asTaskGeneric.MakeGenericMethod($ResultType).Invoke($null, @($WinRtTask))
    $netTask.Wait(-1) | Out-Null
    return $netTask.Result
}
$null = [Windows.Storage.StorageFile, Windows.Storage, ContentType = WindowsRuntime]
$null = [Windows.Storage.FileAccessMode, Windows.Storage, ContentType = WindowsRuntime]
$null = [Windows.Storage.Streams.IRandomAccessStream, Windows.Storage.Streams, ContentType = WindowsRuntime]
$null = [Windows.Graphics.Imaging.BitmapDecoder, Windows.Graphics.Imaging, ContentType = WindowsRuntime]
$null = [Windows.Graphics.Imaging.SoftwareBitmap, Windows.Graphics.Imaging, ContentType = WindowsRuntime]
$null = [Windows.Media.Ocr.OcrEngine, Windows.Foundation, ContentType = WindowsRuntime]
$null = [Windows.Media.Ocr.OcrResult, Windows.Media.Ocr, ContentType = WindowsRuntime]
$null = [Windows.Globalization.Language, Windows.Globalization, ContentType = WindowsRuntime]

$ocrEngine = $null
$reqLang = $env:CLEARDIFF_OCR_LANG
if (-not [string]::IsNullOrWhiteSpace($reqLang) -and $reqLang.ToLowerInvariant() -ne 'auto') {
    $parts = $reqLang -split '\+'
    foreach ($p in $parts) {
        $tag = switch ($p.ToLowerInvariant()) {
            'chi_sim' { 'zh-Hans-CN' }
            'chi_tra' { 'zh-Hant-TW' }
            'eng' { 'en-US' }
            'jpn' { 'ja' }
            'kor' { 'ko' }
            default { $p }
        }
        try {
            $langObj = [Windows.Globalization.Language]::new($tag)
            if ([Windows.Media.Ocr.OcrEngine]::IsLanguageSupported($langObj)) {
                $ocrEngine = [Windows.Media.Ocr.OcrEngine]::TryCreateFromLanguage($langObj)
                if ($null -ne $ocrEngine) { break }
            }
        } catch {}
    }
}
if ($null -eq $ocrEngine) {
    $ocrEngine = [Windows.Media.Ocr.OcrEngine]::TryCreateFromUserProfileLanguages()
}
if ($null -eq $ocrEngine) {
    $avail = [Windows.Media.Ocr.OcrEngine]::AvailableRecognizerLanguages
    if ($avail.Count -gt 0) {
        $ocrEngine = [Windows.Media.Ocr.OcrEngine]::TryCreateFromLanguage($avail[0])
    }
}
if ($null -eq $ocrEngine) {
    throw 'No Windows OCR language pack available'
}
$storageFile = Await-WinRt ([Windows.Storage.StorageFile]::GetFileFromPathAsync($fullPath)) ([Windows.Storage.StorageFile])
$stream = Await-WinRt ($storageFile.OpenAsync([Windows.Storage.FileAccessMode]::Read)) ([Windows.Storage.Streams.IRandomAccessStream])
$bitmap = $null
try {
    $decoder = Await-WinRt ([Windows.Graphics.Imaging.BitmapDecoder]::CreateAsync($stream)) ([Windows.Graphics.Imaging.BitmapDecoder])
    $bitmap = Await-WinRt ($decoder.GetSoftwareBitmapAsync()) ([Windows.Graphics.Imaging.SoftwareBitmap])
    $ocrRes = Await-WinRt ($ocrEngine.RecognizeAsync($bitmap)) ([Windows.Media.Ocr.OcrResult])
    foreach ($line in $ocrRes.Lines) {
        Write-Output $line.Text
    }
} finally {
    if ($null -ne $bitmap) { $bitmap.Dispose() }
    $stream.Dispose()
}
"#;

#[cfg(target_os = "windows")]
fn probe_windows_winrt_ocr() -> Option<OcrEngineInfo> {
    let ps = find_windows_powershell()?;
    let mut cmd = Command::new(&ps);
    cmd.args([
        "-NoProfile",
        "-NonInteractive",
        "-ExecutionPolicy",
        "Bypass",
        "-Command",
        "-",
    ]);
    let out = run_command_with_timeout(
        cmd,
        Some(WINDOWS_WINRT_PROBE_SCRIPT.as_bytes()),
        Duration::from_secs(PROBE_TIMEOUT_SECS),
        32 * 1024,
    )
    .ok()?;
    if !out.success {
        return None;
    }
    let langs = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if langs.is_empty() {
        return None;
    }
    Some(OcrEngineInfo {
        available: true,
        kind: OcrEngineKind::WindowsWinRt,
        engine_name: "Windows 系统离线 OCR / Windows Native OCR".into(),
        binary_path: Some(clean_display_path(&ps)),
        version: Some("Windows.Media.Ocr".into()),
        detail: format!("已安装识别语言包: {langs} / Installed OCR languages: {langs}"),
    })
}

#[cfg(target_os = "macos")]
const MACOS_VISION_OCR_SCRIPT: &str = r#"
import Foundation
import Vision
import ImageIO

guard let imgPath = ProcessInfo.processInfo.environment["CLEARDIFF_OCR_IMAGE_PATH"], !imgPath.isEmpty else {
    fputs("Missing CLEARDIFF_OCR_IMAGE_PATH\n", stderr)
    exit(2)
}
let url = URL(fileURLWithPath: imgPath)
guard let src = CGImageSourceCreateWithURL(url as CFURL, nil),
      let cgImage = CGImageSourceCreateImageAtIndex(src, 0, nil) else {
    fputs("Failed to load image for OCR\n", stderr)
    exit(3)
}

let request = VNRecognizeTextRequest()
request.recognitionLevel = .accurate
request.usesLanguageCorrection = true

let rawLang = ProcessInfo.processInfo.environment["CLEARDIFF_OCR_LANG"] ?? ""
if !rawLang.isEmpty && rawLang.lowercased() != "auto" {
    let mapped: [String] = rawLang.split(separator: "+").map { part in
        switch part.lowercased() {
        case "chi_sim": return "zh-Hans"
        case "chi_tra": return "zh-Hant"
        case "eng": return "en-US"
        case "jpn": return "ja-JP"
        case "kor": return "ko-KR"
        default: return String(part)
        }
    }
    if !mapped.isEmpty {
        request.recognitionLanguages = mapped
    }
} else {
    request.recognitionLanguages = ["zh-Hans", "zh-Hant", "en-US"]
}

let handler = VNImageRequestHandler(cgImage: cgImage, options: [:])
do {
    try handler.perform([request])
    let observations = request.results ?? []
    for obs in observations {
        if let top = obs.topCandidates(1).first {
            print(top.string)
        }
    }
} catch {
    fputs("OCR failed: \(error.localizedDescription)\n", stderr)
    exit(4)
}
"#;

#[cfg(target_os = "macos")]
fn probe_macos_vision_ocr() -> Option<OcrEngineInfo> {
    let swift = find_executable_in_path(&["swift"], &["/usr/bin/swift"])?;
    Some(OcrEngineInfo {
        available: true,
        kind: OcrEngineKind::MacOsVision,
        engine_name: "macOS 系统离线 OCR / macOS Vision OCR".into(),
        binary_path: Some(clean_display_path(&swift)),
        version: Some("Vision.VNRecognizeTextRequest".into()),
        detail: "使用 macOS 系统内置文字识别引擎（100% 本地离线） / Uses macOS native text recognition (100% offline)".into(),
    })
}

/// Probes available local offline OCR engines in priority order:
/// (a) custom user-specified executable path,
/// (b) system `tesseract` CLI,
/// (c) Windows native `Windows.Media.Ocr.OcrEngine`,
/// (d) macOS native Vision `VNRecognizeTextRequest`.
pub fn detect_local_ocr_engine(custom_path: Option<&str>) -> OcrEngineInfo {
    if let Some(raw) = custom_path.map(str::trim).filter(|s| !s.is_empty()) {
        if let Ok(path) = validate_custom_ocr_binary(raw) {
            let version = probe_cli_version(&path);
            let display = clean_display_path(&path);
            return OcrEngineInfo {
                available: true,
                kind: OcrEngineKind::Custom,
                engine_name: "自定义本地 OCR 引擎 / Custom Local OCR".into(),
                binary_path: Some(display.clone()),
                version,
                detail: format!("已验证本地可执行文件: {display} / Verified local binary: {display}"),
            };
        }
    }

    if let Some(tess) = find_tesseract_binary() {
        let version = probe_cli_version(&tess);
        let display = clean_display_path(&tess);
        return OcrEngineInfo {
            available: true,
            kind: OcrEngineKind::Tesseract,
            engine_name: "Tesseract 本地离线 OCR / Tesseract Local OCR".into(),
            binary_path: Some(display.clone()),
            version,
            detail: format!("已检测到本地 Tesseract: {display} / Detected local Tesseract: {display}"),
        };
    }

    #[cfg(target_os = "windows")]
    if let Some(winrt) = probe_windows_winrt_ocr() {
        return winrt;
    }

    #[cfg(target_os = "macos")]
    if let Some(vision) = probe_macos_vision_ocr() {
        return vision;
    }

    OcrEngineInfo {
        available: false,
        kind: OcrEngineKind::Unavailable,
        engine_name: "未检测到本地 OCR 引擎 / No Local OCR Engine Found".into(),
        binary_path: None,
        version: None,
        detail: "请安装 Tesseract OCR（支持中文包 chi_sim），或在偏好设置中指定本地 OCR 程序路径 / Install Tesseract OCR or configure a local OCR executable path in Preferences".into(),
    }
}

fn sanitize_cli_input_path(path: &Path) -> PathBuf {
    let raw = path.to_string_lossy();
    if raw.starts_with('-') {
        PathBuf::from(".").join(path)
    } else {
        path.to_path_buf()
    }
}

fn resolve_tesseract_auto_language(bin: &Path) -> Option<String> {
    let mut cmd = Command::new(bin);
    cmd.arg("--list-langs");
    let out = run_command_with_timeout(
        cmd,
        None,
        Duration::from_secs(PROBE_TIMEOUT_SECS),
        64 * 1024,
    )
    .ok()?;
    if !out.success {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let mut has_chi_sim = false;
    let mut has_eng = false;
    for line in text.lines().map(str::trim) {
        if line == "chi_sim" {
            has_chi_sim = true;
        } else if line == "eng" {
            has_eng = true;
        }
    }
    match (has_chi_sim, has_eng) {
        (true, true) => Some("chi_sim+eng".into()),
        (true, false) => Some("chi_sim".into()),
        (false, true) => Some("eng".into()),
        (false, false) => None,
    }
}

fn run_tesseract_ocr(
    bin: &Path,
    image_path: &Path,
    lang: &str,
    timeout: Duration,
) -> CoreResult<String> {
    let safe_input = sanitize_cli_input_path(image_path);
    let mut cmd = Command::new(bin);
    cmd.arg(safe_input).arg("stdout").args(["--psm", "3"]);
    if lang != "auto" {
        cmd.args(["-l", lang]);
    } else if let Some(auto_lang) = resolve_tesseract_auto_language(bin) {
        cmd.arg("-l").arg(auto_lang);
    }
    let out = run_command_with_timeout(cmd, None, timeout, MAX_CMD_OUTPUT_BYTES)?;
    if !out.success {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(CoreError::ParseError(format!(
            "本地 OCR 识别失败 (code={:?}): {} / Local OCR failed: {}",
            out.exit_code, stderr, stderr
        )));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

#[cfg(target_os = "windows")]
fn run_windows_winrt_ocr(
    ps_bin: &Path,
    image_path: &Path,
    lang: &str,
    timeout: Duration,
) -> CoreResult<String> {
    let mut cmd = Command::new(ps_bin);
    cmd.args([
        "-NoProfile",
        "-NonInteractive",
        "-ExecutionPolicy",
        "Bypass",
        "-Command",
        "-",
    ])
    .env("CLEARDIFF_OCR_IMAGE_PATH", image_path)
    .env("CLEARDIFF_OCR_LANG", lang);
    let out = run_command_with_timeout(
        cmd,
        Some(WINDOWS_WINRT_OCR_SCRIPT.as_bytes()),
        timeout,
        MAX_CMD_OUTPUT_BYTES,
    )?;
    if !out.success {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(CoreError::ParseError(format!(
            "Windows 系统离线 OCR 识别失败: {} / Windows native OCR failed: {}",
            stderr, stderr
        )));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

#[cfg(target_os = "macos")]
fn run_macos_vision_ocr(
    swift_bin: &Path,
    image_path: &Path,
    lang: &str,
    timeout: Duration,
) -> CoreResult<String> {
    let mut cmd = Command::new(swift_bin);
    cmd.arg("-")
        .env("CLEARDIFF_OCR_IMAGE_PATH", image_path)
        .env("CLEARDIFF_OCR_LANG", lang);
    let out = run_command_with_timeout(
        cmd,
        Some(MACOS_VISION_OCR_SCRIPT.as_bytes()),
        timeout,
        MAX_CMD_OUTPUT_BYTES,
    )?;
    if !out.success {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(CoreError::ParseError(format!(
            "macOS 系统离线 OCR 识别失败: {} / macOS Vision OCR failed: {}",
            stderr, stderr
        )));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

fn dispatch_ocr_on_image(
    engine: &OcrEngineInfo,
    image_path: &Path,
    lang: &str,
    timeout: Duration,
) -> CoreResult<String> {
    let bin_path = engine.binary_path.as_deref().map(PathBuf::from);
    match engine.kind {
        OcrEngineKind::Custom | OcrEngineKind::Tesseract => {
            let bin = bin_path.ok_or_else(|| {
                CoreError::Internal("OCR 引擎路径缺失 / Missing OCR binary path".into())
            })?;
            run_tesseract_ocr(&bin, image_path, lang, timeout)
        }
        OcrEngineKind::WindowsWinRt => {
            #[cfg(target_os = "windows")]
            {
                let bin = bin_path.ok_or_else(|| {
                    CoreError::Internal(
                        "缺少系统 PowerShell 路径 / Missing PowerShell binary path".into(),
                    )
                })?;
                run_windows_winrt_ocr(&bin, image_path, lang, timeout)
            }
            #[cfg(not(target_os = "windows"))]
            {
                let _ = (bin_path, image_path, lang, timeout);
                Err(CoreError::ParseError(
                    "当前平台不支持 Windows 系统 OCR / Windows native OCR is unavailable on this OS"
                        .into(),
                ))
            }
        }
        OcrEngineKind::MacOsVision => {
            #[cfg(target_os = "macos")]
            {
                let bin = bin_path.ok_or_else(|| {
                    CoreError::Internal("缺少系统 Swift 路径 / Missing Swift binary path".into())
                })?;
                run_macos_vision_ocr(&bin, image_path, lang, timeout)
            }
            #[cfg(not(target_os = "macos"))]
            {
                let _ = (bin_path, image_path, lang, timeout);
                Err(CoreError::ParseError(
                    "当前平台不支持 macOS 系统 OCR / macOS Vision OCR is unavailable on this OS"
                        .into(),
                ))
            }
        }
        OcrEngineKind::Unavailable => Err(CoreError::ParseError(engine.detail.clone())),
    }
}

fn normalize_ocr_text(raw: &str) -> String {
    let unified = raw.replace("\r\n", "\n").replace('\r', "\n");
    let mut lines: Vec<&str> = Vec::new();
    let mut blank_run = 0u32;
    for line in unified.split('\n') {
        let trimmed = line.trim_end();
        if trimmed.is_empty() {
            blank_run += 1;
            if blank_run <= 1 && !lines.is_empty() {
                lines.push("");
            }
        } else {
            blank_run = 0;
            lines.push(trimmed);
        }
    }
    while lines.last().is_some_and(|l| l.is_empty()) {
        lines.pop();
    }
    lines.join("\n")
}

/// Runs 100% local offline OCR on a single image file (`.png`, `.jpg`, `.bmp`, `.tif`, `.webp`, etc.).
pub fn run_local_ocr_on_image(image_path: &Path, options: &OcrOptions) -> CoreResult<OcrResult> {
    validate_path(image_path)?;
    if !image_path.is_file() {
        return Err(CoreError::NotFound(format!(
            "待识别图片不存在 / OCR image file not found: {}",
            clean_display_path(image_path)
        )));
    }
    let lang = match options.language.as_deref() {
        Some(raw) => validate_ocr_language(raw)?,
        None => "auto".to_string(),
    };
    if let Some(custom) = options
        .custom_binary_path
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let _ = validate_custom_ocr_binary(custom)?;
    }

    let engine = detect_local_ocr_engine(options.custom_binary_path.as_deref());
    if !engine.available {
        return Err(CoreError::ParseError(engine.detail));
    }

    let timeout = Duration::from_secs(
        options
            .timeout_per_page_secs
            .clamp(1, MAX_OCR_TIMEOUT_SECS),
    );
    let started = Instant::now();
    let raw_text = dispatch_ocr_on_image(&engine, image_path, &lang, timeout)?;
    let cleaned = normalize_ocr_text(&raw_text);
    let elapsed_ms = started.elapsed().as_millis() as u64;

    Ok(OcrResult {
        engine,
        text: cleaned.clone(),
        pages: vec![OcrPageText {
            page_index: 0,
            text: cleaned,
            elapsed_ms,
        }],
        total_pages: 1,
        truncated_by_page_limit: false,
        elapsed_ms,
    })
}

/// Runs 100% local offline OCR across pages of a scanned PDF file with strict per-page timeout,
/// page-cap enforcement, and automatic temporary file cleanup.
pub fn run_local_ocr_on_pdf(pdf_path: &Path, options: &OcrOptions) -> CoreResult<OcrResult> {
    validate_path(pdf_path)?;
    if !pdf_path.is_file() {
        return Err(CoreError::NotFound(format!(
            "待识别 PDF 文件不存在 / OCR PDF file not found: {}",
            clean_display_path(pdf_path)
        )));
    }
    let lang = match options.language.as_deref() {
        Some(raw) => validate_ocr_language(raw)?,
        None => "auto".to_string(),
    };
    if let Some(custom) = options
        .custom_binary_path
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let _ = validate_custom_ocr_binary(custom)?;
    }

    let engine = detect_local_ocr_engine(options.custom_binary_path.as_deref());
    if !engine.available {
        return Err(CoreError::ParseError(engine.detail));
    }

    let doc_info =
        crate::pdf_render::inspect_pdf_pages(pdf_path, options.pdf_password.as_deref())?;
    if doc_info.page_count == 0 {
        return Err(CoreError::ParseError(
            "PDF 文档不包含可识别页面 / PDF document contains no pages to OCR".into(),
        ));
    }

    let max_pages = options.max_pages.clamp(1, MAX_OCR_PAGES_CAP);
    let pages_to_process = doc_info.page_count.min(max_pages);
    let truncated_by_page_limit = doc_info.page_count > max_pages;
    let dpi = options.dpi.clamp(72, 400);
    let timeout = Duration::from_secs(
        options
            .timeout_per_page_secs
            .clamp(1, MAX_OCR_TIMEOUT_SECS),
    );

    let temp_dir = TempDirGuard::new("ocr")?;
    let total_started = Instant::now();
    let mut pages = Vec::with_capacity(pages_to_process);
    let mut combined_parts = Vec::with_capacity(pages_to_process);

    for page_index in 0..pages_to_process {
        let page_started = Instant::now();
        let raster_path = crate::pdf_render::extract_pdf_page_raster_for_ocr(
            pdf_path,
            page_index,
            dpi,
            options.pdf_password.as_deref(),
            temp_dir.path(),
        )?;
        let ocr_res = dispatch_ocr_on_image(&engine, &raster_path, &lang, timeout);
        let _ = std::fs::remove_file(&raster_path);
        let raw_text = ocr_res?;
        let cleaned = normalize_ocr_text(&raw_text);
        let page_elapsed = page_started.elapsed().as_millis() as u64;
        if !cleaned.is_empty() {
            if pages_to_process > 1 {
                combined_parts.push(format!("--- Page {} ---\n{cleaned}", page_index + 1));
            } else {
                combined_parts.push(cleaned.clone());
            }
        }
        pages.push(OcrPageText {
            page_index,
            text: cleaned,
            elapsed_ms: page_elapsed,
        });
    }

    let mut full_text = combined_parts.join("\n\n");
    if truncated_by_page_limit {
        if !full_text.is_empty() {
            full_text.push_str("\n\n");
        }
        full_text.push_str(&format!(
            "[已达到单次 OCR 页数上限：已识别前 {pages_to_process} / {} 页 / OCR page limit reached: processed first {pages_to_process} of {} pages]",
            doc_info.page_count, doc_info.page_count
        ));
    }

    Ok(OcrResult {
        engine,
        text: full_text,
        pages,
        total_pages: doc_info.page_count,
        truncated_by_page_limit,
        elapsed_ms: total_started.elapsed().as_millis() as u64,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_ocr_language_and_rejects_injection_chars() {
        assert_eq!(validate_ocr_language("").unwrap(), "auto");
        assert_eq!(validate_ocr_language("  auto  ").unwrap(), "auto");
        assert_eq!(validate_ocr_language("chi_sim+eng").unwrap(), "chi_sim+eng");
        assert_eq!(validate_ocr_language("zh-Hans-CN").unwrap(), "zh-Hans-CN");
        assert_eq!(validate_ocr_language("eng").unwrap(), "eng");

        // Command-injection / flag-injection payloads must all be rejected.
        for bad in [
            "eng; rm -rf /",
            "eng && calc.exe",
            "eng | whoami",
            "$(whoami)",
            "`id`",
            "--oem",
            "-l",
            "chi_sim + eng",
            "chi_sim++eng",
            "chi_sim+",
            "+eng",
            "../eng",
            "eng\nfoo",
            "eng'quote",
            "eng\"quote",
            &"a".repeat(65),
        ] {
            assert!(
                validate_ocr_language(bad).is_err(),
                "expected invalid language to be rejected: {bad:?}"
            );
        }
    }

    #[test]
    fn custom_ocr_binary_validation_rejects_missing_dir_and_traversal() {
        assert!(validate_custom_ocr_binary("").is_err());
        assert!(validate_custom_ocr_binary("../tesseract").is_err());
        assert!(validate_custom_ocr_binary("/nonexistent/path/to/ocr_bin_xyz").is_err());

        let tmp = TempDirGuard::new("ocr-bin-test").unwrap();
        // Directory must be rejected (must be regular file).
        assert!(validate_custom_ocr_binary(&tmp.path().to_string_lossy()).is_err());

        // Existing regular file passes validation.
        let fake_bin = tmp.path().join("fake-ocr.bin");
        std::fs::write(&fake_bin, b"stub").unwrap();
        let validated = validate_custom_ocr_binary(&fake_bin.to_string_lossy()).unwrap();
        assert_eq!(validated, fake_bin);
    }

    #[test]
    fn detect_local_ocr_engine_prefers_valid_custom_binary_and_returns_structured_info() {
        let tmp = TempDirGuard::new("ocr-detect-test").unwrap();
        let fake_bin = tmp.path().join("custom-ocr-stub.exe");
        std::fs::write(&fake_bin, b"not-executable").unwrap();

        let info = detect_local_ocr_engine(Some(&fake_bin.to_string_lossy()));
        assert!(info.available);
        assert_eq!(info.kind, OcrEngineKind::Custom);
        assert!(info.binary_path.is_some());

        // Probing without custom path must never panic regardless of host setup.
        let host_info = detect_local_ocr_engine(None);
        assert!(!host_info.engine_name.is_empty());
        assert!(!host_info.detail.is_empty());
    }

    #[test]
    fn run_local_ocr_reports_missing_files_and_bad_options_cleanly() {
        let missing = Path::new("definitely_missing_ocr_input_12345.png");
        let err = run_local_ocr_on_image(missing, &OcrOptions::default()).unwrap_err();
        assert!(matches!(err, CoreError::NotFound(_)), "got: {err:?}");

        let missing_pdf = Path::new("definitely_missing_ocr_input_12345.pdf");
        let err_pdf = run_local_ocr_on_pdf(missing_pdf, &OcrOptions::default()).unwrap_err();
        assert!(matches!(err_pdf, CoreError::NotFound(_)), "got: {err_pdf:?}");

        // Reject traversal path.
        let traversal = Path::new("../outside.png");
        let err_trav = run_local_ocr_on_image(traversal, &OcrOptions::default()).unwrap_err();
        assert!(
            matches!(err_trav, CoreError::PermissionDenied(_)),
            "got: {err_trav:?}"
        );

        // Reject injection language even when file exists.
        let tmp = TempDirGuard::new("ocr-err-test").unwrap();
        let img = tmp.path().join("sample.png");
        std::fs::write(&img, b"\x89PNG\r\n\x1a\n").unwrap();
        let bad_opts = OcrOptions {
            language: Some("eng;whoami".into()),
            ..OcrOptions::default()
        };
        let err_lang = run_local_ocr_on_image(&img, &bad_opts).unwrap_err();
        assert!(
            matches!(err_lang, CoreError::InvalidInput(_)),
            "got: {err_lang:?}"
        );
    }

    #[test]
    fn command_timeout_guard_kills_slow_process_cleanly() {
        #[cfg(windows)]
        let cmd = {
            let mut c = Command::new("powershell.exe");
            c.args([
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                "Start-Sleep -Seconds 10",
            ]);
            c
        };
        #[cfg(not(windows))]
        let cmd = {
            let mut c = Command::new("sleep");
            c.arg("10");
            c
        };

        let started = Instant::now();
        let res = run_command_with_timeout(cmd, None, Duration::from_secs(1), 64 * 1024);
        assert!(res.is_err(), "expected timeout error");
        assert!(
            started.elapsed() < Duration::from_secs(6),
            "process should have been terminated promptly on timeout"
        );
    }
}
