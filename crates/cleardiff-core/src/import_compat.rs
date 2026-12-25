//! Migration importers for legacy Beyond Compare (`BCSessions.xml`) and WinMerge (`.WinMerge` / `.flt`)
//! session & filter rule files. Pure local offline parsing with zero external dependencies.

use chrono::Utc;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::session::{FolderFilterPreset, SavedSession, SessionKind};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExternalImportReport {
    pub source_format: String,
    pub sessions: Vec<SavedSession>,
    pub filter_presets: Vec<FolderFilterPreset>,
    pub warnings: Vec<String>,
}

fn unescape_xml(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let bytes = raw.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'&' {
            let win_end = raw.len().min(i + 16);
            if let Some(semi) = raw[i..win_end].find(';') {
                let ent = &raw[i + 1..i + semi];
                let decoded = match ent {
                    "amp" => Some('&'),
                    "lt" => Some('<'),
                    "gt" => Some('>'),
                    "quot" => Some('"'),
                    "apos" => Some('\''),
                    _ if ent.starts_with("#x") || ent.starts_with("#X") => {
                        u32::from_str_radix(&ent[2..], 16)
                            .ok()
                            .and_then(char::from_u32)
                    }
                    _ if ent.starts_with('#') => {
                        ent[1..].parse::<u32>().ok().and_then(char::from_u32)
                    }
                    _ => None,
                };
                if let Some(ch) = decoded {
                    out.push(ch);
                    i += semi + 1;
                    continue;
                }
            }
        }
        let ch = raw[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn extract_attr(tag: &str, name: &str) -> Option<String> {
    let needle = format!("{name}=");
    let pos = tag.find(&needle)?;
    let after = &tag[pos + needle.len()..];
    let quote = after.as_bytes().first().copied()?;
    if quote != b'"' && quote != b'\'' {
        return None;
    }
    let rest = &after[1..];
    let end = rest.find(quote as char)?;
    Some(unescape_xml(&rest[..end]))
}

fn extract_tag_text(xml: &str, tag: &str) -> Option<String> {
    let open = format!("<{tag}");
    let start = xml.find(&open)?;
    let after_open = &xml[start + open.len()..];
    let gt = after_open.find('>')?;
    if after_open[..gt].trim_end().ends_with('/') {
        return Some(String::new());
    }
    let body = &after_open[gt + 1..];
    let close = format!("</{tag}>");
    let end = body.find(&close)?;
    Some(unescape_xml(body[..end].trim()))
}

fn parse_bc_filter_list(spec: &str) -> (Vec<String>, Vec<String>) {
    let mut include = Vec::new();
    let mut exclude = Vec::new();
    for raw in spec.split([';', ',']) {
        let token = raw.trim();
        if token.is_empty() {
            continue;
        }
        if let Some(neg) = token.strip_prefix('-') {
            let clean = neg
                .trim()
                .trim_start_matches(".\\")
                .trim_start_matches("./");
            if !clean.is_empty() {
                exclude.push(clean.to_string());
            }
        } else {
            let clean = token
                .strip_prefix('+')
                .unwrap_or(token)
                .trim()
                .trim_start_matches(".\\")
                .trim_start_matches("./");
            if !clean.is_empty() && clean != "*.*" && clean != "*" {
                include.push(clean.to_string());
            }
        }
    }
    (include, exclude)
}

fn map_bc_session_kind(tag_name: &str) -> Option<SessionKind> {
    match tag_name {
        "TDirCompareSession" => Some(SessionKind::FolderCompare),
        "TDirSyncSession" => Some(SessionKind::FolderSync),
        "TDirMergeSession" => Some(SessionKind::FolderMerge),
        "TTextCompareSession" => Some(SessionKind::TextCompare),
        "TTextMergeSession" => Some(SessionKind::TextMerge),
        "TDataCompareSession" => Some(SessionKind::TableCompare),
        "THexCompareSession" => Some(SessionKind::HexCompare),
        "TPixCompareSession" => Some(SessionKind::PictureCompare),
        _ => None,
    }
}

/// Parses a Beyond Compare `BCSessions.xml` export into ClearDiff sessions and filter presets.
pub fn import_beyond_compare_xml(raw: &str) -> ExternalImportReport {
    let mut report = ExternalImportReport {
        source_format: "beyond-compare-xml".into(),
        ..Default::default()
    };
    let now = Utc::now().to_rfc3339();
    let session_tags = [
        "TDirCompareSession",
        "TDirSyncSession",
        "TDirMergeSession",
        "TTextCompareSession",
        "TTextMergeSession",
        "TDataCompareSession",
        "THexCompareSession",
        "TPixCompareSession",
    ];

    for tag in session_tags {
        let Some(kind) = map_bc_session_kind(tag) else {
            continue;
        };
        let open_needle = format!("<{tag}");
        let close_needle = format!("</{tag}>");
        let mut cursor = 0usize;
        while let Some(rel_start) = raw[cursor..].find(&open_needle) {
            let abs_start = cursor + rel_start;
            let rest = &raw[abs_start..];
            let Some(head_end) = rest.find('>') else {
                break;
            };
            let open_tag = &rest[..=head_end];
            let Some(rel_close) = rest.find(&close_needle) else {
                cursor = abs_start + head_end + 1;
                continue;
            };
            let block = &rest[head_end + 1..rel_close];
            cursor = abs_start + rel_close + close_needle.len();

            let name = extract_attr(open_tag, "Value")
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| format!("BC {tag}"));

            let mut left = String::new();
            let mut right = String::new();
            let mut base = None;
            let mut output = None;

            // BC stores sides under `<Specs><Left Value="..."/> <Right Value="..."/> <Center Value="..."/> <Output Value="..."/></Specs>`
            for (slot, key) in [
                ("left", "<Left "),
                ("right", "<Right "),
                ("base", "<Center "),
                ("output", "<Output "),
            ] {
                if let Some(pos) = block.find(key) {
                    if let Some(gt) = block[pos..].find('>') {
                        let sub_tag = &block[pos..pos + gt + 1];
                        if let Some(val) = extract_attr(sub_tag, "Value") {
                            let v = val.trim().to_string();
                            if !v.is_empty() {
                                match slot {
                                    "left" => left = v,
                                    "right" => right = v,
                                    "base" => base = Some(v),
                                    "output" => output = Some(v),
                                    _ => {}
                                }
                            }
                        }
                    }
                }
            }

            if left.is_empty() && right.is_empty() {
                continue;
            }

            // Extract filter masks if present
            if let Some(pos) = block.find("<FileMasks ") {
                if let Some(gt) = block[pos..].find('>') {
                    if let Some(val) = extract_attr(&block[pos..pos + gt + 1], "Value") {
                        let (inc, exc) = parse_bc_filter_list(&val);
                        if !inc.is_empty() || !exc.is_empty() {
                            report.filter_presets.push(FolderFilterPreset {
                                name: format!("BC: {name}"),
                                include_masks: inc,
                                exclude_masks: exc,
                                updated_at: now.clone(),
                            });
                        }
                    }
                }
            }

            report.sessions.push(SavedSession {
                id: Uuid::new_v4().to_string(),
                name,
                kind,
                folder: "BC 导入 / Beyond Compare".into(),
                left_path: left,
                right_path: right,
                base_path: base,
                output_path: output,
                pinned: false,
                notes: "Imported from BCSessions.xml".into(),
                updated_at: now.clone(),
                options_json: None,
            });
        }
    }

    if report.sessions.is_empty() && report.filter_presets.is_empty() {
        report.warnings.push(
            "未在 XML 中识别到 Beyond Compare 会话节点 / No Beyond Compare session nodes found"
                .into(),
        );
    }
    report
}

/// Parses a WinMerge `.WinMerge` project XML or `.flt` filter rule file into ClearDiff items.
pub fn import_winmerge_content(file_name: &str, raw: &str) -> ExternalImportReport {
    let now = Utc::now().to_rfc3339();
    let lower = file_name.to_ascii_lowercase();
    if lower.ends_with(".flt")
        || raw.contains("## This is a directory/file filter")
        || raw.contains("def:")
    {
        let mut report = ExternalImportReport {
            source_format: "winmerge-filter".into(),
            ..Default::default()
        };
        let mut name = file_name
            .trim_end_matches(".flt")
            .trim_end_matches(".FLT")
            .to_string();
        let mut def_include = true;
        let mut include = Vec::new();
        let mut exclude = Vec::new();
        for line in raw.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with("##") {
                continue;
            }
            if let Some(rest) = trimmed.strip_prefix("name:") {
                let n = rest.trim();
                if !n.is_empty() {
                    name = n.to_string();
                }
            } else if let Some(rest) = trimmed.strip_prefix("def:") {
                def_include = rest.trim().eq_ignore_ascii_case("include");
            } else if let Some(rest) = trimmed
                .strip_prefix("f:")
                .or_else(|| trimmed.strip_prefix("d:"))
            {
                let pat = rest
                    .split("##")
                    .next()
                    .unwrap_or("")
                    .trim()
                    .trim_start_matches('^')
                    .trim_end_matches('$')
                    .replace("\\.", ".")
                    .replace(".*", "*");
                if !pat.is_empty() {
                    if def_include {
                        exclude.push(pat);
                    } else {
                        include.push(pat);
                    }
                }
            }
        }
        if !include.is_empty() || !exclude.is_empty() {
            report.filter_presets.push(FolderFilterPreset {
                name: format!("WinMerge: {name}"),
                include_masks: include,
                exclude_masks: exclude,
                updated_at: now,
            });
        } else {
            report.warnings.push(
                "未在 .flt 文件中解析出有效 f:/d: 规则 / No f:/d: filter patterns parsed".into(),
            );
        }
        return report;
    }

    // WinMerge `.WinMerge` XML project
    let mut report = ExternalImportReport {
        source_format: "winmerge-project".into(),
        ..Default::default()
    };
    let left = extract_tag_text(raw, "left").unwrap_or_default();
    let middle = extract_tag_text(raw, "middle").filter(|s| !s.is_empty());
    let right = extract_tag_text(raw, "right").unwrap_or_default();
    let filter = extract_tag_text(raw, "filter").unwrap_or_default();

    let session_name = file_name
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or("WinMerge Project")
        .trim_end_matches(".WinMerge")
        .trim_end_matches(".winmerge")
        .to_string();

    if !left.is_empty() || !right.is_empty() {
        let kind = if middle.is_some() {
            SessionKind::TextMerge
        } else if left.ends_with('/')
            || left.ends_with('\\')
            || (!left.contains('.') && !right.contains('.'))
        {
            SessionKind::FolderCompare
        } else {
            SessionKind::TextCompare
        };
        report.sessions.push(SavedSession {
            id: Uuid::new_v4().to_string(),
            name: session_name.clone(),
            kind,
            folder: "WinMerge 导入".into(),
            left_path: left,
            right_path: right,
            base_path: middle,
            output_path: None,
            pinned: false,
            notes: "Imported from .WinMerge project".into(),
            updated_at: now.clone(),
            options_json: None,
        });
    }

    if !filter.is_empty() && filter != "*.*" {
        let (inc, exc) = parse_bc_filter_list(&filter);
        if !inc.is_empty() || !exc.is_empty() {
            report.filter_presets.push(FolderFilterPreset {
                name: format!("WinMerge: {session_name}"),
                include_masks: inc,
                exclude_masks: exc,
                updated_at: now,
            });
        }
    }

    if report.sessions.is_empty() && report.filter_presets.is_empty() {
        report.warnings.push(
            "未在 WinMerge 文件中识别到路径或过滤规则 / No paths or filters found in WinMerge file"
                .into(),
        );
    }
    report
}

/// Auto-detects Beyond Compare XML vs WinMerge `.WinMerge`/`.flt` content and parses it.
pub fn import_external_config(file_name: &str, raw: &str) -> ExternalImportReport {
    let lower = file_name.to_ascii_lowercase();
    if lower.ends_with(".flt") || lower.ends_with(".winmerge") || raw.contains("<project>") {
        import_winmerge_content(file_name, raw)
    } else if raw.contains("<BCSessions")
        || raw.contains("TDirCompareSession")
        || raw.contains("TTextCompareSession")
    {
        import_beyond_compare_xml(raw)
    } else {
        import_winmerge_content(file_name, raw)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn imports_beyond_compare_sessions_and_filters() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<BCSessions Version="1" MinVersion="1">
  <TDirCompareSession Value="Prod vs Staging">
    <Specs>
      <Left Value="C:\work\prod"/>
      <Right Value="C:\work\staging"/>
    </Specs>
    <State>
      <FileMasks Value="*.rs;*.ts;-target\;-node_modules\"/>
    </State>
  </TDirCompareSession>
  <TTextMergeSession Value="Config Merge">
    <Specs>
      <Left Value="/tmp/ours.toml"/>
      <Right Value="/tmp/theirs.toml"/>
      <Center Value="/tmp/base.toml"/>
      <Output Value="/tmp/merged.toml"/>
    </Specs>
  </TTextMergeSession>
</BCSessions>"#;
        let rep = import_external_config("BCSessions.xml", xml);
        assert_eq!(rep.sessions.len(), 2);
        assert_eq!(rep.sessions[0].kind, SessionKind::FolderCompare);
        assert_eq!(rep.sessions[0].left_path, r"C:\work\prod");
        assert_eq!(rep.sessions[1].kind, SessionKind::TextMerge);
        assert_eq!(rep.sessions[1].base_path.as_deref(), Some("/tmp/base.toml"));
        assert_eq!(rep.filter_presets.len(), 1);
        assert!(rep.filter_presets[0]
            .include_masks
            .contains(&"*.rs".to_string()));
        assert!(rep.filter_presets[0]
            .exclude_masks
            .contains(&"target\\".to_string()));
    }

    #[test]
    fn imports_winmerge_project_and_flt_rules() {
        let wm = r#"<?xml version="1.0" encoding="UTF-8"?>
<project>
  <paths>
    <left>D:\repo\a</left>
    <right>D:\repo\b</right>
    <filter>*.cpp;*.h;-*.obj</filter>
  </paths>
</project>"#;
        let rep = import_external_config("ReleaseCheck.WinMerge", wm);
        assert_eq!(rep.sessions.len(), 1);
        assert_eq!(rep.sessions[0].name, "ReleaseCheck");
        assert_eq!(rep.filter_presets.len(), 1);

        let flt = "name: Rust Exclude\ndef: include\nd: ^target$\nf: \\.log$\n";
        let flt_rep = import_external_config("rust.flt", flt);
        assert_eq!(flt_rep.filter_presets.len(), 1);
        assert_eq!(flt_rep.filter_presets[0].name, "WinMerge: Rust Exclude");
        assert!(flt_rep.filter_presets[0]
            .exclude_masks
            .contains(&"target".to_string()));
        assert!(flt_rep.filter_presets[0]
            .exclude_masks
            .contains(&".log".to_string()));
    }
}
