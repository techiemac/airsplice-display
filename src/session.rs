//! What is kept between launches: which source each display shows, where
//! the sound comes from, the audio device, and the outputs' switch.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Session {
    /// Display (by its stable id) to source (by `SourceId`).
    pub routes: BTreeMap<String, String>,
    /// The source whose sound plays; `None` for none.
    pub sound: Option<String>,
    /// Stable id of the audio device; `None` for the system default.
    pub audio_device: Option<String>,
    pub outputs_on: bool,
}

impl Default for Session {
    fn default() -> Self {
        Session { routes: BTreeMap::new(), sound: None, audio_device: None, outputs_on: true }
    }
}

/// Where the session is kept.
pub struct Store(PathBuf);

impl Store {
    pub fn new(path: PathBuf) -> Store {
        Store(path)
    }

    /// In the platform's config folder.
    pub fn default_location() -> Option<Store> {
        dirs::config_dir().map(|d| Store(d.join("airsplice-display").join("session.json")))
    }

    pub fn path(&self) -> &Path {
        &self.0
    }

    /// The saved session, or the default if there is none (or it cannot be
    /// read).
    pub fn load(&self) -> Session {
        std::fs::read(&self.0).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }

    /// Save, through a temporary file, so a crash never leaves half a file.
    pub fn save(&self, s: &Session) -> std::io::Result<()> {
        if let Some(dir) = self.0.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = self.0.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(s)?)?;
        std::fs::rename(tmp, &self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_session_round_trips_and_a_missing_one_is_the_default() {
        let dir = std::env::temp_dir().join(format!("airsplice-display-session-{}", std::process::id()));
        let store = Store::new(dir.join("session.json"));
        assert_eq!(store.load(), Session::default());
        let mut s = Session::default();
        s.routes.insert("display-1".into(), "omt:MAC (Show)".into());
        s.sound = Some("omt:MAC (Show)".into());
        s.outputs_on = false;
        store.save(&s).unwrap();
        assert_eq!(store.load(), s);
        assert!(!store.path().with_extension("json.tmp").exists());
        let _ = std::fs::remove_dir_all(dir);
    }
}
