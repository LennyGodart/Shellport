//! Connection history ("Logs"), kept on this device.

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct HistoryEntry {
    pub id: u64,
    pub host_id: Option<String>,
    pub label: String,
    pub address: String,
    pub username: String,
    pub protocol: String,
    pub started_at: i64,
    pub ended_at: Option<i64>,
    /// None while running, Some("") on a clean end, else the error.
    pub error: Option<String>,
    pub transcript: Option<String>,
}

#[derive(Default, Serialize, Deserialize)]
pub struct History {
    pub entries: Vec<HistoryEntry>,
    #[serde(skip)]
    pub dirty: bool,
    #[serde(skip)]
    pub ephemeral: bool,
}

const MAX_ENTRIES: usize = 500;

impl History {
    pub fn load() -> History {
        std::fs::read_to_string(crate::paths::history_file())
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default()
    }

    pub fn save(&mut self) {
        if self.ephemeral || !self.dirty {
            return;
        }
        if let Ok(t) = serde_json::to_string(&self) {
            let _ = crate::paths::write_atomic(&crate::paths::history_file(), t.as_bytes());
        }
        self.dirty = false;
    }

    pub fn start(&mut self, mut e: HistoryEntry) -> u64 {
        let id = self.entries.iter().map(|e| e.id).max().unwrap_or(0) + 1;
        e.id = id;
        self.entries.push(e);
        if self.entries.len() > MAX_ENTRIES {
            let excess = self.entries.len() - MAX_ENTRIES;
            self.entries.drain(0..excess);
        }
        self.dirty = true;
        id
    }

    pub fn finish(&mut self, id: u64, error: Option<String>) {
        if let Some(e) = self.entries.iter_mut().find(|e| e.id == id) {
            if e.ended_at.is_none() {
                e.ended_at = Some(crate::model::now_ms());
                e.error = Some(error.unwrap_or_default());
                self.dirty = true;
            }
        }
    }

    pub fn clear(&mut self) {
        self.entries.clear();
        self.dirty = true;
    }

    /// When each saved host was last connected to on this device.
    pub fn last_used(&self) -> std::collections::HashMap<String, i64> {
        let mut used = std::collections::HashMap::new();
        for e in &self.entries {
            if let Some(h) = &e.host_id {
                let at = used.entry(h.clone()).or_insert(e.started_at);
                *at = (*at).max(e.started_at);
            }
        }
        used
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(host: Option<&str>, started_at: i64) -> HistoryEntry {
        HistoryEntry {
            id: 0,
            host_id: host.map(str::to_string),
            label: String::new(),
            address: String::new(),
            username: String::new(),
            protocol: "ssh".into(),
            started_at,
            ended_at: None,
            error: None,
            transcript: None,
        }
    }

    #[test]
    fn the_latest_connection_of_each_host_counts() {
        let mut h = History::default();
        for (host, at) in [(Some("a"), 10), (Some("b"), 20), (Some("a"), 30), (None, 40), (Some("b"), 5)] {
            h.start(entry(host, at));
        }
        let used = h.last_used();
        assert_eq!(used.get("a"), Some(&30));
        assert_eq!(used.get("b"), Some(&20));
        assert_eq!(used.len(), 2, "quick connections without a saved host are left out");
    }
}
