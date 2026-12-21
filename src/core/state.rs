use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

use super::config::state_dir;

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct BuildState {
    pub build_id: String,
    pub repository: String,
    pub run_id: Option<u64>,
    pub run_url: Option<String>,
    pub branch: String,
    pub language: String,
    pub build_system: String,
    pub profile: String,
    pub target: Option<String>,
    pub runner: Option<String>,
    pub artifact_name: String,
    pub project_name: String,
    pub status: String,
    pub conclusion: Option<String>,
    pub output_dir: String,
    pub created_at: String,
    pub downloaded: bool,
    pub files: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct State {
    pub last_build: Option<BuildState>,
}

impl State {
    pub fn path() -> PathBuf { state_dir().join("state.json") }

    pub fn load() -> Self {
        std::fs::read_to_string(Self::path()).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
    }

    pub fn save(&self) -> Result<()> {
        let p = Self::path();
        std::fs::create_dir_all(p.parent().unwrap())?;
        std::fs::write(p, serde_json::to_string_pretty(self)?)?;
        Ok(())
    }
}

pub fn now_rfc3339() -> String {
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    // Civil date conversion (UTC) without extra dependencies.
    let days = (secs / 86400) as i64;
    let rem = secs % 86400;
    let (h, m, s) = (rem / 3600, (rem % 3600) / 60, rem % 60);
    let z = days + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = (z - era * 146097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let mo = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if mo <= 2 { y + 1 } else { y };
    format!("{y:04}-{mo:02}-{d:02}T{h:02}:{m:02}:{s:02}Z")
}
