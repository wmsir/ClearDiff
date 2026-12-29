use std::collections::BTreeMap;
use std::path::Path;

use chrono::Utc;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::converter::{default_file_format_conversion_rules, FileFormatConversionRule};
use crate::CoreResult;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SessionKind {
    FolderCompare,
    FolderSync,
    TextCompare,
    TextMerge,
    TableCompare,
    HexCompare,
    PictureCompare,
    GitCompare,
    /// Apply a unified `.patch` / `.diff` file to a file or folder (v1.0.3).
    PatchApply,
    /// Three-way Folder Merge against a common ancestor directory (v1.0.3).
    FolderMerge,
    /// Windows Registry (`.reg` file or live hive) comparison (v1.9.0).
    RegistryCompare,
    /// Standalone single-file text editor session (v1.9.0).
    TextEdit,
}

fn default_session_folder() -> String {
    "默认分组".into()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SavedSession {
    pub id: String,
    pub name: String,
    pub kind: SessionKind,
    #[serde(default = "default_session_folder")]
    pub folder: String,
    #[serde(default)]
    pub left_path: String,
    #[serde(default)]
    pub right_path: String,
    #[serde(default)]
    pub base_path: Option<String>,
    #[serde(default)]
    pub output_path: Option<String>,
    #[serde(default)]
    pub pinned: bool,
    #[serde(default)]
    pub notes: String,
    #[serde(default)]
    pub updated_at: String,
    #[serde(default)]
    pub options_json: Option<serde_json::Value>,
}

impl SavedSession {
    pub fn new(name: String, kind: SessionKind, left_path: String, right_path: String) -> Self {
        Self {
            id: Uuid::new_v4().to_string(),
            name,
            kind,
            folder: default_session_folder(),
            left_path,
            right_path,
            base_path: None,
            output_path: None,
            pinned: false,
            notes: String::new(),
            updated_at: Utc::now().to_rfc3339(),
            options_json: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RecentComparison {
    pub id: String,
    pub kind: SessionKind,
    #[serde(default)]
    pub left_path: String,
    #[serde(default)]
    pub right_path: String,
    #[serde(default)]
    pub base_path: Option<String>,
    #[serde(default)]
    pub opened_at: String,
}

/// Optional custom diff highlight background color overrides (`None` = theme default).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct DiffColorPalette {
    pub added_bg: Option<String>,
    pub removed_bg: Option<String>,
    pub modified_bg: Option<String>,
    pub unimportant_bg: Option<String>,
    pub conflict_bg: Option<String>,
}

/// Persistent folder alignment override preference (`leftPattern` -> `rightPattern`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AlignmentOverridePref {
    pub left_pattern: String,
    pub right_pattern: String,
    pub enabled: bool,
}

impl Default for AlignmentOverridePref {
    fn default() -> Self {
        Self {
            left_pattern: String::new(),
            right_pattern: String::new(),
            enabled: true,
        }
    }
}

/// Application preferences persisted in `sessions.json`.
///
/// Every field falls back to [`AppPreferences::default`] when missing so files written by
/// older ClearDiff versions keep loading (`#[serde(default)]` on the struct).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AppPreferences {
    pub locale: String,
    pub theme: String,
    pub font_size: u16,
    pub tab_size: u8,
    pub show_line_numbers: bool,
    pub show_whitespace: bool,
    pub word_wrap: bool,
    pub confirm_before_delete: bool,
    pub timestamp_tolerance_secs: i64,
    /// Editor font family override (empty = theme default monospace stack).
    pub editor_font_family: String,
    /// Query domestic mirror (fwpt.cn) / release manifest for a newer version on startup.
    pub check_updates: bool,
    /// Preferred update channel (`"stable"` or `"beta"`).
    pub update_channel: String,
    /// Whether the user has acknowledged the Desktop first-launch privacy & EULA notice.
    pub desktop_privacy_ack: bool,
    /// Reload the active tab when its files change on disk.
    pub auto_refresh: bool,
    /// Per-view default options keyed by session kind (opaque JSON object owned by the UI).
    pub view_defaults: serde_json::Value,
    /// Release version the user chose to skip in the update banner.
    pub skipped_update_version: String,
    /// When `true`, deletions bypass the OS Recycle Bin / Trash and remove files permanently.
    pub permanent_delete: bool,
    /// When `true`, writes tamper-evident local operation audit entries (`audit.jsonl`).
    pub enable_audit_log: bool,
    /// Configurable max text/document file size in MB (16..=512, default 64).
    pub max_text_file_mb: u32,
    /// Opt-in anonymous version/OS heartbeat to `fwpt.cn/api/v1/inquiry/device-ping` on direct desktop builds.
    /// Defaults to `false` (strict opt-in for GDPR / international privacy compliance);
    /// never active on Mac App Store, HarmonyOS, or when enterprise policy disables update checks.
    pub allow_anonymous_telemetry: bool,
    /// Opt-in periodic online commercial license revocation check against `fwpt.cn/cleardiff-api`.
    /// Defaults to `false` to preserve strict offline-first operation.
    pub online_license_revocation_check: bool,
    /// Restore previously open workbench tabs automatically on startup when launched without CLI args.
    pub restore_last_tabs: bool,
    /// Reduce UI animations and transitions (also honors OS `prefers-reduced-motion`).
    pub reduce_motion: bool,
    /// Automatically write a `<filename>.bak` backup before overwriting files on save.
    #[serde(default)]
    pub create_bak_on_save: bool,
    /// Custom keyboard shortcut bindings (`actionId` -> shortcut string).
    #[serde(default)]
    pub custom_keybindings: BTreeMap<String, String>,
    /// Optional custom color palette overrides for diff highlight categories.
    #[serde(default)]
    pub diff_palette: DiffColorPalette,
    /// Built-in & user-configured external file format conversion rules.
    #[serde(default = "default_file_format_conversion_rules")]
    pub file_format_converters: Vec<FileFormatConversionRule>,
    /// Default folder alignment override patterns (`leftPattern` -> `rightPattern`).
    #[serde(default)]
    pub alignment_overrides: Vec<AlignmentOverridePref>,
    /// Optional custom external PDF rasterizer binary path (`pdftoppm` / `mutool` / `gs`).
    #[serde(default)]
    pub pdf_renderer_path: Option<String>,
}

/// Alias for [`AppPreferences`] kept for ergonomic session-store callers.
pub type SessionPreferences = AppPreferences;

impl Default for AppPreferences {
    fn default() -> Self {
        Self {
            locale: "auto".into(),
            theme: "auto".into(),
            font_size: 13,
            tab_size: 4,
            show_line_numbers: true,
            show_whitespace: false,
            word_wrap: false,
            confirm_before_delete: true,
            timestamp_tolerance_secs: 2,
            editor_font_family: String::new(),
            check_updates: true,
            update_channel: "stable".into(),
            desktop_privacy_ack: true,
            auto_refresh: true,
            view_defaults: serde_json::Value::Object(serde_json::Map::new()),
            skipped_update_version: String::new(),
            permanent_delete: false,
            enable_audit_log: false,
            max_text_file_mb: 64,
            allow_anonymous_telemetry: false,
            online_license_revocation_check: false,
            restore_last_tabs: true,
            reduce_motion: false,
            create_bak_on_save: false,
            custom_keybindings: BTreeMap::new(),
            diff_palette: DiffColorPalette::default(),
            file_format_converters: default_file_format_conversion_rules(),
            alignment_overrides: Vec::new(),
            pdf_renderer_path: None,
        }
    }
}

/// A named include/exclude mask preset for Folder Compare.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct FolderFilterPreset {
    pub name: String,
    pub include_masks: Vec<String>,
    pub exclude_masks: Vec<String>,
    pub updated_at: String,
}

/// A single tab entry captured inside a [`SavedWorkspace`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct WorkspaceTabSpec {
    pub kind: SessionKind,
    pub title: String,
    pub left_path: String,
    pub right_path: String,
    pub base_path: Option<String>,
    pub output_path: Option<String>,
}

impl Default for WorkspaceTabSpec {
    fn default() -> Self {
        Self {
            kind: SessionKind::FolderCompare,
            title: String::new(),
            left_path: String::new(),
            right_path: String::new(),
            base_path: None,
            output_path: None,
        }
    }
}

/// A named collection of open comparison tabs that can be restored together.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SavedWorkspace {
    pub id: String,
    pub name: String,
    pub tabs: Vec<WorkspaceTabSpec>,
    pub updated_at: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SessionStoreData {
    pub sessions: Vec<SavedSession>,
    pub recents: Vec<RecentComparison>,
    pub preferences: AppPreferences,
    /// Saved Folder Compare filter presets (kept outside `preferences` so that saving
    /// preferences from a stale UI copy never wipes them).
    pub folder_filter_presets: Vec<FolderFilterPreset>,
    /// Named multi-tab workspaces.
    pub workspaces: Vec<SavedWorkspace>,
}

fn clean_masks(masks: Vec<String>) -> Vec<String> {
    let mut out: Vec<String> = Vec::with_capacity(masks.len());
    for m in masks {
        let t = m.trim();
        if !t.is_empty() && !out.iter().any(|x| x == t) {
            out.push(t.to_string());
        }
    }
    out
}

impl SessionStoreData {
    pub fn load(workspace_dir: &Path) -> Self {
        let path = workspace_dir.join("sessions.json");
        if let Ok(raw) = std::fs::read(&path) {
            match serde_json::from_slice::<Self>(&raw) {
                Ok(parsed) => return parsed,
                Err(_) => {
                    let secs = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map(|d| d.as_secs())
                        .unwrap_or(0);
                    let backup = workspace_dir.join(format!("sessions.json.corrupt.{secs}.bak"));
                    let _ = std::fs::copy(&path, &backup);
                }
            }
        }
        Self::default()
    }

    pub fn save(&self, workspace_dir: &Path) -> CoreResult<()> {
        std::fs::create_dir_all(workspace_dir)?;
        let path = workspace_dir.join("sessions.json");
        let json = serde_json::to_string_pretty(self)?;
        crate::atomic_write_bytes(&path, json.as_bytes())?;
        Ok(())
    }

    pub fn upsert_session(&mut self, mut session: SavedSession) -> SavedSession {
        if session.id.trim().is_empty() {
            session.id = Uuid::new_v4().to_string();
        }
        session.updated_at = Utc::now().to_rfc3339();
        if let Some(existing) = self.sessions.iter_mut().find(|s| s.id == session.id) {
            *existing = session.clone();
        } else {
            self.sessions.insert(0, session.clone());
        }
        session
    }

    pub fn delete_session(&mut self, id: &str) -> bool {
        let before = self.sessions.len();
        self.sessions.retain(|s| s.id != id);
        self.sessions.len() != before
    }

    /// Inserts or replaces (matched case-insensitively by trimmed name) a Folder Compare
    /// filter preset and returns the full, name-sorted preset list.
    pub fn upsert_filter_preset(
        &mut self,
        preset: FolderFilterPreset,
    ) -> CoreResult<Vec<FolderFilterPreset>> {
        let name = preset.name.trim().to_string();
        if name.is_empty() {
            return Err(crate::CoreError::InvalidInput(
                "预设名称不能为空 / Preset name cannot be empty".into(),
            ));
        }
        if name.chars().count() > 80 {
            return Err(crate::CoreError::InvalidInput(
                "预设名称过长 / Preset name too long (max 80)".into(),
            ));
        }
        let clean = FolderFilterPreset {
            name: name.clone(),
            include_masks: clean_masks(preset.include_masks),
            exclude_masks: clean_masks(preset.exclude_masks),
            updated_at: Utc::now().to_rfc3339(),
        };
        let lower = name.to_lowercase();
        if let Some(existing) = self
            .folder_filter_presets
            .iter_mut()
            .find(|p| p.name.trim().to_lowercase() == lower)
        {
            *existing = clean;
        } else {
            self.folder_filter_presets.push(clean);
        }
        self.folder_filter_presets
            .sort_by_key(|p| p.name.to_lowercase());
        Ok(self.folder_filter_presets.clone())
    }

    /// Removes a filter preset by name (case-insensitive). Returns `true` when removed.
    pub fn delete_filter_preset(&mut self, name: &str) -> bool {
        let lower = name.trim().to_lowercase();
        let before = self.folder_filter_presets.len();
        self.folder_filter_presets
            .retain(|p| p.name.trim().to_lowercase() != lower);
        self.folder_filter_presets.len() != before
    }

    pub fn record_recent(
        &mut self,
        kind: SessionKind,
        left_path: String,
        right_path: String,
        base_path: Option<String>,
    ) {
        if left_path.trim().is_empty() && right_path.trim().is_empty() {
            return;
        }
        self.recents.retain(|r| {
            !(r.kind == kind
                && r.left_path == left_path
                && r.right_path == right_path
                && r.base_path == base_path)
        });
        self.recents.insert(
            0,
            RecentComparison {
                id: Uuid::new_v4().to_string(),
                kind,
                left_path,
                right_path,
                base_path,
                opened_at: Utc::now().to_rfc3339(),
            },
        );
        self.recents.truncate(40);
    }

    pub fn delete_recent(&mut self, id: &str) -> bool {
        let before = self.recents.len();
        self.recents.retain(|r| r.id != id);
        self.recents.len() != before
    }

    pub fn clear_recents(&mut self) {
        self.recents.clear();
    }

    /// Inserts or updates a named multi-tab workspace (matched by id or case-insensitive name).
    pub fn upsert_workspace(&mut self, mut ws: SavedWorkspace) -> CoreResult<SavedWorkspace> {
        let name = ws.name.trim().to_string();
        if name.is_empty() {
            return Err(crate::CoreError::InvalidInput(
                "工作区名称不能为空 / Workspace name cannot be empty".into(),
            ));
        }
        if name.chars().count() > 80 {
            return Err(crate::CoreError::InvalidInput(
                "工作区名称过长 / Workspace name too long (max 80)".into(),
            ));
        }
        if ws.tabs.is_empty() {
            return Err(crate::CoreError::InvalidInput(
                "工作区至少需要一个标签页 / Workspace must contain at least one tab".into(),
            ));
        }
        ws.tabs.truncate(32);
        ws.name = name;
        ws.updated_at = Utc::now().to_rfc3339();
        if ws.id.trim().is_empty() {
            ws.id = Uuid::new_v4().to_string();
        }
        let lower = ws.name.to_lowercase();
        if let Some(existing) = self
            .workspaces
            .iter_mut()
            .find(|w| w.id == ws.id || w.name.trim().to_lowercase() == lower)
        {
            ws.id = existing.id.clone();
            *existing = ws.clone();
        } else {
            self.workspaces.insert(0, ws.clone());
            self.workspaces.truncate(50);
        }
        Ok(ws)
    }

    pub fn delete_workspace(&mut self, id: &str) -> bool {
        let before = self.workspaces.len();
        self.workspaces.retain(|w| w.id != id);
        self.workspaces.len() != before
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loads_legacy_v102_json_with_defaults() {
        let legacy = r#"{
            "sessions": [{
                "id": "a", "name": "n", "kind": "folderCompare", "folder": "默认分组",
                "leftPath": "/l", "rightPath": "/r", "basePath": null, "outputPath": null,
                "pinned": false, "notes": "", "updatedAt": "2026-01-01T00:00:00Z", "optionsJson": null
            }],
            "recents": [],
            "preferences": {
                "locale": "en-US", "theme": "dark", "fontSize": 14, "tabSize": 2,
                "showLineNumbers": true, "showWhitespace": false, "wordWrap": true,
                "confirmBeforeDelete": true, "timestampToleranceSecs": 3
            }
        }"#;
        let data: SessionStoreData = serde_json::from_str(legacy).unwrap();
        assert_eq!(data.sessions.len(), 1);
        assert_eq!(data.preferences.locale, "en-US");
        assert_eq!(data.preferences.font_size, 14);
        assert!(data.preferences.check_updates);
        assert!(data.preferences.auto_refresh);
        assert!(!data.preferences.permanent_delete);
        assert!(!data.preferences.create_bak_on_save);
        assert!(data.preferences.custom_keybindings.is_empty());
        assert_eq!(data.preferences.diff_palette, DiffColorPalette::default());
        assert_eq!(data.preferences.file_format_converters.len(), 5);
        assert!(data.preferences.alignment_overrides.is_empty());
        assert_eq!(data.preferences.pdf_renderer_path, None);
        assert!(data.preferences.view_defaults.is_object());
        assert!(data.folder_filter_presets.is_empty());

        // Minimal / partial documents also load.
        let partial: SessionStoreData =
            serde_json::from_str(r#"{"preferences":{"theme":"eyecare"}}"#).unwrap();
        assert_eq!(partial.preferences.theme, "eyecare");
        assert_eq!(partial.preferences.locale, "auto");
        assert!(!partial.preferences.create_bak_on_save);

        // Explicit v1.9.0 preferences fields round-trip cleanly in camelCase.
        let v19_json = r##"{
            "preferences": {
                "createBakOnSave": true,
                "customKeybindings": { "nextDiff": "Alt+Down" },
                "diffPalette": { "addedBg": "#16a34a33", "conflictBg": "#dc262633" },
                "fileFormatConverters": [],
                "alignmentOverrides": [{ "leftPattern": "*.gif", "rightPattern": "*.png", "enabled": true }],
                "pdfRendererPath": "/usr/local/bin/pdftoppm"
            }
        }"##;
        let v19: SessionStoreData = serde_json::from_str(v19_json).unwrap();
        assert!(v19.preferences.create_bak_on_save);
        assert_eq!(
            v19.preferences.custom_keybindings.get("nextDiff").map(String::as_str),
            Some("Alt+Down")
        );
        assert_eq!(
            v19.preferences.diff_palette.added_bg.as_deref(),
            Some("#16a34a33")
        );
        assert_eq!(v19.preferences.diff_palette.removed_bg, None);
        assert!(v19.preferences.file_format_converters.is_empty());
        assert_eq!(v19.preferences.alignment_overrides.len(), 1);
        assert_eq!(v19.preferences.alignment_overrides[0].left_pattern, "*.gif");
        assert_eq!(v19.preferences.alignment_overrides[0].right_pattern, "*.png");
        assert!(v19.preferences.alignment_overrides[0].enabled);
        assert_eq!(
            v19.preferences.pdf_renderer_path.as_deref(),
            Some("/usr/local/bin/pdftoppm")
        );

        let kind: SessionKind = serde_json::from_str("\"folderMerge\"").unwrap();
        assert_eq!(kind, SessionKind::FolderMerge);
        let kind: SessionKind = serde_json::from_str("\"patchApply\"").unwrap();
        assert_eq!(kind, SessionKind::PatchApply);
        let kind: SessionKind = serde_json::from_str("\"registryCompare\"").unwrap();
        assert_eq!(kind, SessionKind::RegistryCompare);
        assert_eq!(
            serde_json::to_string(&SessionKind::RegistryCompare).unwrap(),
            "\"registryCompare\""
        );
        let kind: SessionKind = serde_json::from_str("\"textEdit\"").unwrap();
        assert_eq!(kind, SessionKind::TextEdit);
        assert_eq!(
            serde_json::to_string(&SessionKind::TextEdit).unwrap(),
            "\"textEdit\""
        );
    }

    #[test]
    fn filter_presets_upsert_sort_and_delete() {
        let mut data = SessionStoreData::default();
        assert!(data
            .upsert_filter_preset(FolderFilterPreset {
                name: "   ".into(),
                ..Default::default()
            })
            .is_err());

        let list = data
            .upsert_filter_preset(FolderFilterPreset {
                name: " Rust ".into(),
                include_masks: vec!["*.rs".into(), " *.rs ".into(), "".into()],
                exclude_masks: vec!["target".into()],
                updated_at: String::new(),
            })
            .unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].name, "Rust");
        assert_eq!(list[0].include_masks, vec!["*.rs".to_string()]);

        let list = data
            .upsert_filter_preset(FolderFilterPreset {
                name: "android".into(),
                include_masks: vec!["*.kt".into()],
                ..Default::default()
            })
            .unwrap();
        assert_eq!(list[0].name, "android");

        // Same name (case-insensitive) replaces instead of duplicating.
        let list = data
            .upsert_filter_preset(FolderFilterPreset {
                name: "RUST".into(),
                include_masks: vec!["*.toml".into()],
                ..Default::default()
            })
            .unwrap();
        assert_eq!(list.len(), 2);
        assert_eq!(list[1].include_masks, vec!["*.toml".to_string()]);

        let json = serde_json::to_string(&data).unwrap();
        assert!(json.contains("folderFilterPresets"));
        assert!(json.contains("includeMasks"));

        assert!(data.delete_filter_preset("rust"));
        assert!(!data.delete_filter_preset("rust"));
        assert_eq!(data.folder_filter_presets.len(), 1);
    }

    #[test]
    fn recents_record_delete_and_clear() {
        let mut data = SessionStoreData::default();
        data.record_recent(
            SessionKind::TextCompare,
            "/a.txt".into(),
            "/b.txt".into(),
            None,
        );
        data.record_recent(SessionKind::FolderCompare, "/d1".into(), "/d2".into(), None);
        assert_eq!(data.recents.len(), 2);
        let first_id = data.recents[0].id.clone();
        assert!(data.delete_recent(&first_id));
        assert!(!data.delete_recent(&first_id));
        assert_eq!(data.recents.len(), 1);
        data.clear_recents();
        assert!(data.recents.is_empty());
    }

    #[test]
    fn corrupt_sessions_json_is_backed_up_before_reset() {
        let tmp =
            std::env::temp_dir().join(format!("cleardiff_corrupt_session_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        std::fs::write(tmp.join("sessions.json"), b"{ not valid json").unwrap();

        let loaded = SessionStoreData::load(&tmp);
        assert!(loaded.sessions.is_empty());

        let backups: Vec<_> = std::fs::read_dir(&tmp)
            .unwrap()
            .flatten()
            .filter(|e| {
                let name = e.file_name().to_string_lossy().to_string();
                name.starts_with("sessions.json.corrupt.") && name.ends_with(".bak")
            })
            .collect();
        assert_eq!(backups.len(), 1);
        assert_eq!(
            std::fs::read(backups[0].path()).unwrap(),
            b"{ not valid json"
        );

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn workspaces_upsert_update_and_delete() {
        let mut data = SessionStoreData::default();
        assert!(data
            .upsert_workspace(SavedWorkspace {
                name: "  ".into(),
                tabs: vec![WorkspaceTabSpec::default()],
                ..Default::default()
            })
            .is_err());
        assert!(data
            .upsert_workspace(SavedWorkspace {
                name: "Empty".into(),
                tabs: vec![],
                ..Default::default()
            })
            .is_err());

        let saved = data
            .upsert_workspace(SavedWorkspace {
                id: String::new(),
                name: "Release Check".into(),
                tabs: vec![WorkspaceTabSpec {
                    kind: SessionKind::FolderCompare,
                    title: "Dist".into(),
                    left_path: "/a".into(),
                    right_path: "/b".into(),
                    base_path: None,
                    output_path: None,
                }],
                updated_at: String::new(),
            })
            .unwrap();
        assert!(!saved.id.is_empty());
        assert_eq!(data.workspaces.len(), 1);

        // Updating by case-insensitive name preserves id and updates tabs.
        let updated = data
            .upsert_workspace(SavedWorkspace {
                id: String::new(),
                name: "release check".into(),
                tabs: vec![
                    WorkspaceTabSpec {
                        kind: SessionKind::TextCompare,
                        title: "Config".into(),
                        left_path: "/c1".into(),
                        right_path: "/c2".into(),
                        ..Default::default()
                    },
                ],
                updated_at: String::new(),
            })
            .unwrap();
        assert_eq!(updated.id, saved.id);
        assert_eq!(data.workspaces.len(), 1);
        assert_eq!(data.workspaces[0].tabs[0].kind, SessionKind::TextCompare);

        assert!(data.delete_workspace(&saved.id));
        assert!(!data.delete_workspace(&saved.id));
        assert!(data.workspaces.is_empty());
    }
}
