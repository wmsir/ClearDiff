//! External & built-in file format conversion pipeline (B10).
//!
//! Converts structured or binary formats (such as `.ipynb` notebooks via the built-in
//! converter, or user-enabled local CLI converters such as `plutil`, `javap`, `sqlite3`,
//! `protoc`) into diffable text with strict command validation, zero shell interpolation,
//! bounded execution timeout, and bounded output capture.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::encoding::decode_bytes;
use crate::ocr::run_command_with_timeout;
use crate::{trim_incomplete_trailing_utf8, validate_path, CoreError, CoreResult};

/// Minimum allowed converter timeout in seconds.
pub const MIN_CONVERTER_TIMEOUT_SECS: u64 = 1;
/// Maximum allowed converter timeout in seconds.
pub const MAX_CONVERTER_TIMEOUT_SECS: u64 = 30;
/// Default converter timeout in seconds.
pub const DEFAULT_CONVERTER_TIMEOUT_SECS: u64 = 10;
/// Maximum captured stdout bytes from an external converter (16 MiB).
pub const MAX_CONVERTER_STDOUT_BYTES: usize = 16 * 1024 * 1024;
/// Maximum `.ipynb` input file size for built-in conversion (32 MiB).
pub const MAX_IPYNB_INPUT_BYTES: u64 = 32 * 1024 * 1024;

/// Built-in converter identifier for Jupyter Notebook (`.ipynb`) cell extraction.
pub const BUILTIN_IPYNB_CODE: &str = "ipynb_code";

/// Rule mapping one or more file extensions to a built-in or external CLI converter.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct FileFormatConversionRule {
    pub id: String,
    pub name: String,
    pub extensions: Vec<String>,
    pub builtin: Option<String>,
    pub command: String,
    pub args: Vec<String>,
    pub timeout_secs: u64,
    pub enabled: bool,
}

impl Default for FileFormatConversionRule {
    fn default() -> Self {
        Self {
            id: String::new(),
            name: String::new(),
            extensions: Vec::new(),
            builtin: None,
            command: String::new(),
            args: Vec::new(),
            timeout_secs: DEFAULT_CONVERTER_TIMEOUT_SECS,
            enabled: false,
        }
    }
}

/// Result produced by converting a file into comparable text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConvertedFileResult {
    pub rule_id: String,
    pub rule_name: String,
    pub content: String,
    pub suggested_language: String,
    pub truncated: bool,
    pub elapsed_ms: u64,
}

/// Returns the default set of file format conversion rules:
/// - Built-in `.ipynb` cell extractor (enabled by default, runs locally with zero external tools)
/// - Preset external templates for `.plist` (`plutil`), `.class` (`javap`), `.sqlite`/`.db`
///   (`sqlite3`), and `.pb` (`protoc`), all disabled by default until explicitly enabled.
pub fn default_file_format_conversion_rules() -> Vec<FileFormatConversionRule> {
    vec![
        FileFormatConversionRule {
            id: "builtin-ipynb".into(),
            name: "Jupyter Notebook (.ipynb)".into(),
            extensions: vec!["ipynb".into()],
            builtin: Some(BUILTIN_IPYNB_CODE.into()),
            command: String::new(),
            args: Vec::new(),
            timeout_secs: DEFAULT_CONVERTER_TIMEOUT_SECS,
            enabled: true,
        },
        FileFormatConversionRule {
            id: "preset-plist".into(),
            name: "Property List (.plist -> XML)".into(),
            extensions: vec!["plist".into()],
            builtin: None,
            command: "plutil".into(),
            args: vec![
                "-convert".into(),
                "xml1".into(),
                "-o".into(),
                "-".into(),
                "{input}".into(),
            ],
            timeout_secs: DEFAULT_CONVERTER_TIMEOUT_SECS,
            enabled: false,
        },
        FileFormatConversionRule {
            id: "preset-java-class".into(),
            name: "Java Class Disassembly (.class)".into(),
            extensions: vec!["class".into()],
            builtin: None,
            command: "javap".into(),
            args: vec!["-c".into(), "-p".into(), "{input}".into()],
            timeout_secs: 15,
            enabled: false,
        },
        FileFormatConversionRule {
            id: "preset-sqlite".into(),
            name: "SQLite Schema & Dump (.sqlite/.db)".into(),
            extensions: vec!["sqlite".into(), "db".into()],
            builtin: None,
            command: "sqlite3".into(),
            args: vec!["-readonly".into(), "{input}".into(), ".dump".into()],
            timeout_secs: 20,
            enabled: false,
        },
        FileFormatConversionRule {
            id: "preset-protobuf".into(),
            name: "Protobuf Wire Decode (.pb)".into(),
            extensions: vec!["pb".into()],
            builtin: None,
            command: "protoc".into(),
            args: vec!["--decode_raw".into()],
            timeout_secs: DEFAULT_CONVERTER_TIMEOUT_SECS,
            enabled: false,
        },
    ]
}

fn is_forbidden_command_char(ch: char) -> bool {
    matches!(
        ch,
        '\0' | '\r'
            | '\n'
            | '|'
            | '&'
            | ';'
            | '<'
            | '>'
            | '`'
            | '$'
            | '('
            | ')'
            | '{'
            | '}'
            | '\''
            | '"'
            | '*'
            | '?'
            | '!'
            | '%'
            | '^'
    )
}

/// Validates an external converter executable name or path, rejecting shell metacharacters,
/// control characters, empty strings, and `..` path traversal.
pub fn validate_conversion_command(command: &str) -> CoreResult<String> {
    let trimmed = command.trim();
    if trimmed.is_empty() {
        return Err(CoreError::InvalidInput(
            "转换器命令不能为空 / Converter command cannot be empty".into(),
        ));
    }
    if trimmed.len() > 512 {
        return Err(CoreError::InvalidInput(
            "转换器命令路径过长 / Converter command path is too long (max 512 chars)".into(),
        ));
    }
    if trimmed.chars().any(is_forbidden_command_char) {
        return Err(CoreError::PermissionDenied(
            "转换器命令包含非法元字符 / Converter command contains forbidden shell metacharacters"
                .into(),
        ));
    }
    // Reject bare whitespace-separated command lines (arguments must be in `args`, never in `command`)
    // unless `command` is an existing executable file path (e.g. `C:\Program Files\Tool\tool.exe`).
    let path = Path::new(trimmed);
    validate_path(path)?;
    if trimmed.contains(char::is_whitespace) && !path.is_file() {
        return Err(CoreError::InvalidInput(
            "转换器命令不能包含内联参数，请将参数放入 args 列表 / Pass arguments in `args` rather than inline in `command`".into(),
        ));
    }
    Ok(trimmed.to_string())
}

/// Finds the first enabled conversion rule matching `path`'s extension.
pub fn find_matching_conversion_rule<'a>(
    path: &Path,
    rules: &'a [FileFormatConversionRule],
) -> Option<&'a FileFormatConversionRule> {
    let file_name = path.file_name()?.to_str()?.to_ascii_lowercase();
    let single_ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase());

    for rule in rules {
        if !rule.enabled {
            continue;
        }
        for raw_ext in &rule.extensions {
            let norm = raw_ext
                .trim()
                .trim_start_matches('.')
                .trim_start_matches("*.")
                .to_ascii_lowercase();
            if norm.is_empty() {
                continue;
            }
            if norm.contains('.') {
                let suffix = format!(".{norm}");
                if file_name.ends_with(&suffix) && file_name.len() > suffix.len() {
                    return Some(rule);
                }
            } else if single_ext.as_deref() == Some(norm.as_str()) {
                return Some(rule);
            }
        }
    }
    None
}

fn read_file_bounded(path: &Path, max_bytes: u64) -> CoreResult<Vec<u8>> {
    let meta = std::fs::metadata(path).map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            CoreError::NotFound(path.display().to_string())
        } else {
            CoreError::Io(e)
        }
    })?;
    if !meta.is_file() {
        return Err(CoreError::NotFound(path.display().to_string()));
    }
    if meta.len() > max_bytes {
        return Err(CoreError::FileTooLarge(format!(
            "待转换文件超过大小限制 ({} > {} 字节) / File exceeds conversion size limit",
            meta.len(),
            max_bytes
        )));
    }
    let mut file = std::fs::File::open(path)?;
    let mut buf = Vec::with_capacity(meta.len().min(1024 * 1024) as usize);
    file.by_ref()
        .take(max_bytes.saturating_add(1))
        .read_to_end(&mut buf)?;
    if buf.len() as u64 > max_bytes {
        return Err(CoreError::FileTooLarge(format!(
            "待转换文件超过大小限制 ({} 字节) / File exceeds conversion size limit",
            max_bytes
        )));
    }
    Ok(buf)
}

fn extract_cell_source(val: &serde_json::Value) -> String {
    match val {
        serde_json::Value::String(s) => s.replace("\r\n", "\n").replace('\r', "\n"),
        serde_json::Value::Array(items) => {
            let mut out = String::new();
            for item in items {
                if let Some(s) = item.as_str() {
                    out.push_str(s);
                }
            }
            out.replace("\r\n", "\n").replace('\r', "\n")
        }
        _ => String::new(),
    }
}

fn detect_ipynb_language(root: &serde_json::Value) -> String {
    let raw = root
        .pointer("/metadata/kernelspec/language")
        .or_else(|| root.pointer("/metadata/language_info/name"))
        .and_then(|v| v.as_str())
        .unwrap_or("python")
        .trim()
        .to_ascii_lowercase();
    match raw.as_str() {
        "python" | "python3" | "py" => "python",
        "typescript" | "ts" => "typescript",
        "javascript" | "js" | "node" => "javascript",
        "sql" => "sql",
        "bash" | "sh" | "shell" => "shell",
        "c" | "cpp" | "c++" => "cpp",
        "java" => "java",
        "go" | "golang" => "go",
        "csharp" | "c#" => "csharp",
        other if !other.is_empty() && other.bytes().all(|b| b.is_ascii_alphanumeric()) => {
            return other.to_string();
        }
        _ => "python",
    }
    .to_string()
}

/// Converts raw Jupyter Notebook (`.ipynb`) JSON bytes into clean `# %% [markdown]` /
/// `# %% [code]` cell text, omitting noisy binary cell outputs.
pub fn convert_ipynb_bytes(bytes: &[u8]) -> CoreResult<(String, String)> {
    let stripped = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    let root: serde_json::Value = serde_json::from_slice(stripped).map_err(|e| {
        CoreError::ParseError(format!(
            "无法解析 Jupyter Notebook (.ipynb) JSON: {e} / Failed to parse .ipynb JSON: {e}"
        ))
    })?;
    let cells = root
        .get("cells")
        .and_then(|v| v.as_array())
        .ok_or_else(|| {
            CoreError::ParseError(
                "无效的 .ipynb 文件：缺少 cells 数组 / Invalid .ipynb: missing `cells` array"
                    .into(),
            )
        })?;

    let lang = detect_ipynb_language(&root);
    let mut out = String::new();
    for (idx, cell) in cells.iter().enumerate() {
        if idx > 0 {
            out.push('\n');
        }
        let cell_type = cell
            .get("cell_type")
            .and_then(|v| v.as_str())
            .unwrap_or("code")
            .trim()
            .to_ascii_lowercase();
        let header = match cell_type.as_str() {
            "markdown" => "# %% [markdown]",
            "code" => "# %% [code]",
            "raw" => "# %% [raw]",
            _ => "# %% [cell]",
        };
        out.push_str(header);
        out.push('\n');

        let source = cell
            .get("source")
            .map(extract_cell_source)
            .unwrap_or_default();
        if !source.is_empty() {
            out.push_str(&source);
            if !source.ends_with('\n') {
                out.push('\n');
            }
        }
    }
    Ok((out, lang))
}

fn suggested_language_for_rule(rule: &FileFormatConversionRule, path: &Path) -> String {
    let id_lower = rule.id.to_ascii_lowercase();
    if id_lower.contains("plist") {
        return "xml".into();
    }
    if id_lower.contains("sqlite") {
        return "sql".into();
    }
    if id_lower.contains("java") {
        return "java".into();
    }
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    match ext.as_str() {
        "plist" => "xml".into(),
        "sqlite" | "db" => "sql".into(),
        "class" => "java".into(),
        "ipynb" => "python".into(),
        _ => "plaintext".into(),
    }
}

fn sanitize_path_for_arg(path: &Path) -> String {
    let raw = path.to_string_lossy();
    if raw.starts_with('-') {
        PathBuf::from(".").join(path).to_string_lossy().into_owned()
    } else {
        raw.into_owned()
    }
}

/// Converts `path` for comparison using the first matching enabled rule in `rules`.
///
/// Returns `Ok(None)` when no enabled rule matches `path`.
/// External commands are executed directly without a shell, with `{input}` / `{file}`
/// substituted per-argument, strict metacharacter rejection on the command path,
/// timeout clamped to `1..=30` seconds, and stdout capped at 16 MiB.
pub fn convert_file_for_compare(
    path: &Path,
    rules: &[FileFormatConversionRule],
) -> CoreResult<Option<ConvertedFileResult>> {
    validate_path(path)?;
    let Some(rule) = find_matching_conversion_rule(path, rules) else {
        return Ok(None);
    };
    if !path.is_file() {
        return Err(CoreError::NotFound(path.display().to_string()));
    }

    let started = Instant::now();

    if let Some(builtin_id) = rule
        .builtin
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return match builtin_id.to_ascii_lowercase().as_str() {
            BUILTIN_IPYNB_CODE => {
                let bytes = read_file_bounded(path, MAX_IPYNB_INPUT_BYTES)?;
                let (content, lang) = convert_ipynb_bytes(&bytes)?;
                Ok(Some(ConvertedFileResult {
                    rule_id: rule.id.clone(),
                    rule_name: rule.name.clone(),
                    content,
                    suggested_language: lang,
                    truncated: false,
                    elapsed_ms: started.elapsed().as_millis() as u64,
                }))
            }
            other => Err(CoreError::Unsupported(format!(
                "不支持的内置格式转换器: {other} / Unsupported built-in format converter: {other}"
            ))),
        };
    }

    let command = validate_conversion_command(&rule.command)?;
    let timeout_secs = rule
        .timeout_secs
        .clamp(MIN_CONVERTER_TIMEOUT_SECS, MAX_CONVERTER_TIMEOUT_SECS);
    let safe_input = sanitize_path_for_arg(path);

    let mut cmd = Command::new(&command);
    let mut uses_input_placeholder = false;
    for raw_arg in &rule.args {
        if raw_arg.contains('\0') {
            return Err(CoreError::InvalidInput(
                "转换器参数包含非法空字符 / Converter argument contains NUL byte".into(),
            ));
        }
        if raw_arg.contains("{input}") || raw_arg.contains("{file}") {
            uses_input_placeholder = true;
            let substituted = raw_arg
                .replace("{input}", &safe_input)
                .replace("{file}", &safe_input);
            cmd.arg(substituted);
        } else {
            cmd.arg(raw_arg);
        }
    }

    let stdin_payload = if uses_input_placeholder {
        None
    } else {
        Some(read_file_bounded(path, MAX_CONVERTER_STDOUT_BYTES as u64)?)
    };

    let output = run_command_with_timeout(
        cmd,
        stdin_payload.as_deref(),
        Duration::from_secs(timeout_secs),
        MAX_CONVERTER_STDOUT_BYTES + 1,
    )?;

    if !output.success {
        let stderr_text = String::from_utf8_lossy(&output.stderr);
        let snippet: String = stderr_text.trim().chars().take(400).collect();
        return Err(CoreError::ParseError(format!(
            "格式转换命令执行失败 (exit={:?}): {} / Format converter failed: {}",
            output.exit_code, snippet, snippet
        )));
    }

    let truncated = output.stdout.len() > MAX_CONVERTER_STDOUT_BYTES;
    let raw_slice = if truncated {
        trim_incomplete_trailing_utf8(&output.stdout[..MAX_CONVERTER_STDOUT_BYTES])
    } else {
        &output.stdout[..]
    };

    let (decoded, _, _, _) = decode_bytes(raw_slice, None);
    Ok(Some(ConvertedFileResult {
        rule_id: rule.id.clone(),
        rule_name: rule.name.clone(),
        content: decoded,
        suggested_language: suggested_language_for_rule(rule, path),
        truncated,
        elapsed_ms: started.elapsed().as_millis() as u64,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_rules_enable_only_builtin_ipynb() {
        let rules = default_file_format_conversion_rules();
        assert_eq!(rules.len(), 5);
        let ipynb = rules
            .iter()
            .find(|r| r.builtin.as_deref() == Some(BUILTIN_IPYNB_CODE))
            .expect("built-in ipynb rule must exist");
        assert!(ipynb.enabled);
        assert_eq!(ipynb.extensions, vec!["ipynb".to_string()]);

        for external in rules.iter().filter(|r| r.builtin.is_none()) {
            assert!(
                !external.enabled,
                "external preset {} must be disabled by default",
                external.id
            );
            assert!(validate_conversion_command(&external.command).is_ok());
        }
    }

    #[test]
    fn converts_ipynb_markdown_and_code_cells_cleanly() {
        let nb = r##"{
            "nbformat": 4,
            "nbformat_minor": 5,
            "metadata": { "kernelspec": { "language": "python" } },
            "cells": [
                {
                    "cell_type": "markdown",
                    "source": ["# Title\n", "Summary paragraph"]
                },
                {
                    "cell_type": "code",
                    "execution_count": 1,
                    "source": ["import math\n", "print(math.pi)\n"],
                    "outputs": [{ "output_type": "stream", "text": ["3.14159\n"] }]
                },
                {
                    "cell_type": "raw",
                    "source": "raw block"
                }
            ]
        }"##;
        let (text, lang) = convert_ipynb_bytes(nb.as_bytes()).unwrap();
        assert_eq!(lang, "python");
        assert!(text.contains("# %% [markdown]\n# Title\nSummary paragraph\n"));
        assert!(text.contains("# %% [code]\nimport math\nprint(math.pi)\n"));
        assert!(text.contains("# %% [raw]\nraw block\n"));
        assert!(!text.contains("3.14159"), "noisy outputs must be omitted");
    }

    #[test]
    fn convert_file_for_compare_handles_ipynb_and_skips_unmatched() {
        let tmp =
            std::env::temp_dir().join(format!("cleardiff_conv_ipynb_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();

        let nb_path = tmp.join("analysis.ipynb");
        let txt_path = tmp.join("plain.txt");
        std::fs::write(
            &nb_path,
            br#"{"cells":[{"cell_type":"code","source":["x = 42"]}]}"#,
        )
        .unwrap();
        std::fs::write(&txt_path, b"hello").unwrap();

        let rules = default_file_format_conversion_rules();
        let res = convert_file_for_compare(&nb_path, &rules)
            .unwrap()
            .expect("ipynb should convert");
        assert_eq!(res.rule_id, "builtin-ipynb");
        assert_eq!(res.suggested_language, "python");
        assert_eq!(res.content, "# %% [code]\nx = 42\n");
        assert!(!res.truncated);

        assert!(convert_file_for_compare(&txt_path, &rules)
            .unwrap()
            .is_none());

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn rejects_shell_metacharacters_and_traversal_in_command() {
        assert!(validate_conversion_command("").is_err());
        assert!(validate_conversion_command("cat; rm -rf /").is_err());
        assert!(validate_conversion_command("tool | evil").is_err());
        assert!(validate_conversion_command("tool && evil").is_err());
        assert!(validate_conversion_command("$(whoami)").is_err());
        assert!(validate_conversion_command("`whoami`").is_err());
        assert!(validate_conversion_command("../../../bin/sh").is_err());
        assert!(validate_conversion_command("plutil -convert xml1").is_err());
        assert!(validate_conversion_command("plutil").is_ok());
        assert!(validate_conversion_command("sqlite3").is_ok());
    }

    #[test]
    fn rejects_external_rule_with_metacharacters_during_execution() {
        let tmp =
            std::env::temp_dir().join(format!("cleardiff_conv_sec_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        let file = tmp.join("sample.dat");
        std::fs::write(&file, b"payload").unwrap();

        let rules = vec![FileFormatConversionRule {
            id: "evil".into(),
            name: "Evil".into(),
            extensions: vec!["dat".into()],
            builtin: None,
            command: "echo;whoami".into(),
            args: vec!["{input}".into()],
            timeout_secs: 5,
            enabled: true,
        }];
        let err = convert_file_for_compare(&file, &rules).unwrap_err();
        assert!(matches!(err, CoreError::PermissionDenied(_)));

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn executes_safe_external_command_with_input_placeholder() {
        let tmp =
            std::env::temp_dir().join(format!("cleardiff_conv_ext_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        let file = tmp.join("sample.custom");
        std::fs::write(&file, b"converted-ok").unwrap();

        #[cfg(windows)]
        let rule = FileFormatConversionRule {
            id: "win-findstr".into(),
            name: "Windows Test Reader".into(),
            extensions: vec![".custom".into()],
            builtin: None,
            command: "findstr".into(),
            args: vec![".*".into(), "{file}".into()],
            timeout_secs: 5,
            enabled: true,
        };
        #[cfg(not(windows))]
        let rule = FileFormatConversionRule {
            id: "unix-cat".into(),
            name: "Unix Test Reader".into(),
            extensions: vec![".custom".into()],
            builtin: None,
            command: "cat".into(),
            args: vec!["{file}".into()],
            timeout_secs: 5,
            enabled: true,
        };

        let res = convert_file_for_compare(&file, &[rule])
            .unwrap()
            .expect("rule should match");
        assert!(res.content.contains("converted-ok"));
        assert!(!res.truncated);

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn rule_serde_round_trip_uses_camel_case() {
        let rules = default_file_format_conversion_rules();
        let json = serde_json::to_string(&rules).unwrap();
        assert!(json.contains("timeoutSecs"));
        let decoded: Vec<FileFormatConversionRule> = serde_json::from_str(&json).unwrap();
        assert_eq!(decoded, rules);
    }

    #[test]
    fn handles_disabled_rules_unknown_builtin_and_invalid_ipynb() {
        let tmp =
            std::env::temp_dir().join(format!("cleardiff_conv_edge_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();

        let bad_nb = tmp.join("broken.IPYNB");
        let mut with_bom = vec![0xEF, 0xBB, 0xBF];
        with_bom.extend_from_slice(br#"{"not_cells":[]}"#);
        std::fs::write(&bad_nb, &with_bom).unwrap();

        let rules = default_file_format_conversion_rules();
        assert!(matches!(
            convert_file_for_compare(&bad_nb, &rules),
            Err(CoreError::ParseError(_))
        ));

        let unknown_builtin = vec![FileFormatConversionRule {
            id: "bad-builtin".into(),
            name: "Bad".into(),
            extensions: vec!["ipynb".into()],
            builtin: Some("does_not_exist".into()),
            enabled: true,
            ..Default::default()
        }];
        assert!(matches!(
            convert_file_for_compare(&bad_nb, &unknown_builtin),
            Err(CoreError::Unsupported(_))
        ));

        let disabled = vec![FileFormatConversionRule {
            id: "disabled-rule".into(),
            name: "Disabled".into(),
            extensions: vec!["ipynb".into()],
            builtin: Some(BUILTIN_IPYNB_CODE.into()),
            enabled: false,
            ..Default::default()
        }];
        assert!(convert_file_for_compare(&bad_nb, &disabled)
            .unwrap()
            .is_none());

        let _ = std::fs::remove_dir_all(&tmp);
    }
}
