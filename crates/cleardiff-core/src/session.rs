use std::path::Path;

use chrono::Utc;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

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
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SavedSession {
    pub id: String,
    pub name: String,
    pub kind: SessionKind,
    pub folder: String,
    pub left_path: String,
    pub right_path: String,
    pub base_path: Option<String>,
    pub output_path: Option<String>,
    pub pinned: bool,
    pub notes: String,
    pub updated_at: String,
    pub options_json: Option<serde_json::Value>,
}

impl SavedSession {
    pub fn new(name: String, kind: SessionKind, left_path: String, right_path: String) -> Self {
        Self {
            id: Uuid::new_v4().to_string(),
            name,
            kind,
            folder: "默认分组".into(),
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
    pub left_path: String,
    pub right_path: String,
    pub base_path: Option<String>,
    pub opened_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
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
}

impl Default for AppPreferences {
    fn default() -> Self {
        Self {
            locale: "zh-CN".into(),
            theme: "light".into(),
            font_size: 13,
            tab_size: 4,
            show_line_numbers: true,
            show_whitespace: false,
            word_wrap: false,
            confirm_before_delete: true,
            timestamp_tolerance_secs: 2,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionStoreData {
    pub sessions: Vec<SavedSession>,
    pub recents: Vec<RecentComparison>,
    pub preferences: AppPreferences,
}

impl SessionStoreData {
    pub fn load(workspace_dir: &Path) -> Self {
        let path = workspace_dir.join("sessions.json");
        if let Ok(raw) = std::fs::read_to_string(path) {
            if let Ok(parsed) = serde_json::from_str::<Self>(&raw) {
                return parsed;
            }
        }
        Self::default()
    }

    pub fn save(&self, workspace_dir: &Path) -> CoreResult<()> {
        std::fs::create_dir_all(workspace_dir)?;
        let path = workspace_dir.join("sessions.json");
        let tmp = workspace_dir.join("sessions.json.tmp");
        let json = serde_json::to_string_pretty(self)?;
        std::fs::write(&tmp, json.as_bytes())?;
        std::fs::rename(tmp, path)?;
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
}
