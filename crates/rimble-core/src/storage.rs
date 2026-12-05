//! Saving and loading projects as JSON in Application Support.

use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::model::Project;

const APP_DIR: &str = "Rimble DB Client";
const FILE_NAME: &str = "projects.json";
const FORMAT_VERSION: u32 = 1;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Workspace {
    pub version: u32,
    pub projects: Vec<Project>,
}

impl Default for Workspace {
    fn default() -> Self {
        Self { version: FORMAT_VERSION, projects: Vec::new() }
    }
}

/// `~/Library/Application Support/Rimble DB Client/projects.json`
pub fn default_path() -> Option<PathBuf> {
    dirs::config_dir().map(|d| d.join(APP_DIR).join(FILE_NAME))
}

/// Loads the workspace. A missing file is an empty workspace, not an error.
pub fn load(path: &Path) -> Result<Workspace, String> {
    let text = match fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Workspace::default()),
        Err(e) => return Err(format!("{} を読み込めません: {e}", path.display())),
    };
    serde_json::from_str(&text).map_err(|e| format!("{} の形式が不正です: {e}", path.display()))
}

/// Moves an unreadable projects file aside so the next save cannot overwrite it.
/// Returns where it was moved.
pub fn back_up_unreadable(path: &Path) -> Result<PathBuf, String> {
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let backup = path.with_extension(format!("json.broken-{stamp}"));
    fs::rename(path, &backup).map_err(|e| format!("{} を退避できません: {e}", path.display()))?;
    Ok(backup)
}

/// Saves atomically: writes a temporary file, then renames it over the old one.
pub fn save(path: &Path, workspace: &Workspace) -> Result<(), String> {
    write_json(path, workspace)
}

/// Writes `value` as JSON atomically (temporary file, then rename), creating the folder.
pub(crate) fn write_json(path: &Path, value: &impl Serialize) -> Result<(), String> {
    let dir = path.parent().ok_or_else(|| format!("保存先が不正です: {}", path.display()))?;
    fs::create_dir_all(dir).map_err(|e| format!("{} を作成できません: {e}", dir.display()))?;
    let json = serde_json::to_string_pretty(value).map_err(|e| format!("保存データを作れません: {e}"))?;
    let tmp = path.with_extension("json.tmp");
    fs::write(&tmp, json).map_err(|e| format!("{} に書き込めません: {e}", tmp.display()))?;
    fs::rename(&tmp, path).map_err(|e| format!("{} に保存できません: {e}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{ConnectionConfig, DbKind};

    #[test]
    fn save_then_load_round_trips() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nested").join(FILE_NAME);
        let project = Project::new("p").with_connection(ConnectionConfig::new(DbKind::Postgres));
        let ws = Workspace { projects: vec![project], ..Default::default() };

        save(&path, &ws).unwrap();

        assert_eq!(load(&path).unwrap(), ws);
        assert!(!path.with_extension("json.tmp").exists());
    }

    #[test]
    fn missing_file_loads_empty_workspace() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(load(&dir.path().join("none.json")).unwrap(), Workspace::default());
    }

    #[test]
    fn back_up_unreadable_moves_file_aside() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE_NAME);
        fs::write(&path, "{broken").unwrap();
        let backup = back_up_unreadable(&path).unwrap();
        assert!(!path.exists());
        assert_eq!(fs::read_to_string(backup).unwrap(), "{broken");
    }

    #[test]
    fn corrupt_file_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE_NAME);
        fs::write(&path, "{not json").unwrap();
        assert!(load(&path).is_err());
    }
}
