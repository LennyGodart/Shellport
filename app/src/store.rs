//! The local vault: all items, persisted encrypted at rest, with the
//! bookkeeping needed for account sync.

use std::collections::{BTreeMap, HashMap};

use serde::{Deserialize, Serialize};

use crate::backup::ExportedItem;
use crate::crypto;
use crate::model::*;

#[derive(Default, Serialize, Deserialize)]
struct VaultFile {
    version: u32,
    sync_rev: u64,
    items: Vec<Item>,
}

/// A change prepared for upload (plaintext; encrypted by the sync worker).
#[derive(Clone, Debug)]
pub struct OutgoingChange {
    pub id: Id,
    pub kind: String,
    pub base_rev: u64,
    pub modified_at: i64,
    pub deleted: bool,
    pub data: Option<ItemData>,
}

/// An item received from the server (already decrypted).
#[derive(Clone, Debug)]
pub struct IncomingItem {
    pub id: Id,
    pub rev: u64,
    pub modified_at: i64,
    pub deleted: bool,
    pub data: Option<ItemData>,
}

pub struct Vault {
    items: BTreeMap<Id, Item>,
    pub sync_rev: u64,
    /// Increases with every change (UI and autosave use it).
    pub revision: u64,
    saved_revision: u64,
    /// In-memory only (screenshot/demo mode).
    pub ephemeral: bool,
    local_key: Option<[u8; crypto::KEY_LEN]>,
}

impl Vault {
    /// A copy in memory for work beside the window (the assistant's tools):
    /// the same items; it is never saved.
    pub fn snapshot(&self) -> Vault {
        Vault {
            items: self.items.clone(),
            sync_rev: self.sync_rev,
            revision: self.revision,
            saved_revision: self.revision,
            ephemeral: true,
            local_key: None,
        }
    }

    pub fn empty() -> Vault {
        Vault {
            items: BTreeMap::new(),
            sync_rev: 0,
            revision: 0,
            saved_revision: 0,
            ephemeral: true,
            local_key: None,
        }
    }

    #[cfg(all(test, unix))]
    pub fn with_local_key(mut self, key: [u8; crypto::KEY_LEN]) -> Vault {
        self.local_key = Some(key);
        self
    }

    fn load_local_key() -> anyhow::Result<[u8; crypto::KEY_LEN]> {
        let path = crate::paths::local_key_file();
        if let Some(k) = crate::secure::load(&path) {
            if k.len() == crypto::KEY_LEN {
                let mut out = [0u8; crypto::KEY_LEN];
                out.copy_from_slice(&k);
                return Ok(out);
            }
        }
        if crate::paths::vault_file().exists() && path.exists() {
            anyhow::bail!(
                "The vault key of this device cannot be read (was the data copied from another Windows user?)."
            );
        }
        let k = crypto::random_key();
        crate::secure::save(&path, &k)?;
        Ok(k)
    }

    /// The key that encrypts the local vault (for the app password).
    pub fn local_key(&self) -> Option<[u8; crypto::KEY_LEN]> {
        self.local_key
    }

    /// Opens (or creates) the vault in the data folder. With an app password
    /// set it cannot be opened this way: `open_with_key` does it after unlocking.
    pub fn open() -> anyhow::Result<Vault> {
        if crate::lock::is_set() {
            anyhow::bail!("The vault is locked with an app password. Unlock it in Shellport; AI agent access (MCP) needs the app password removed.");
        }
        let key = Self::load_local_key()?;
        Self::open_with_key(key)
    }

    /// Opens the vault for the AI agent program (`--mcp`), which runs apart
    /// from the app. With an app password this works only while Shellport is
    /// open and unlocked and agents are allowed: the app then hands over the
    /// key for as long as it stays open. Locking or closing it ends that,
    /// unless the person let agents go on after closing (until the PC restarts).
    pub fn open_for_agent() -> anyhow::Result<Vault> {
        if !crate::lock::is_set() {
            return Self::open();
        }
        match crate::lock::agent_key() {
            Some(key) => {
                crate::secure::set_master(Some(key));
                Self::open_with_key(key)
            }
            None => anyhow::bail!(
                "The vault is locked with an app password. The agent can work while Shellport is open and unlocked and \"Allow AI agents\" is on (Settings, AI agents), or after the person unlocked it once when \"Let agents go on after Shellport is closed\" is on. Open Shellport and unlock it."
            ),
        }
    }

    pub fn open_with_key(key: [u8; crypto::KEY_LEN]) -> anyhow::Result<Vault> {
        let mut v = Vault {
            items: BTreeMap::new(),
            sync_rev: 0,
            revision: 0,
            saved_revision: 0,
            ephemeral: false,
            local_key: Some(key),
        };
        let path = crate::paths::vault_file();
        // an empty file (left by a crash while saving) holds nothing: start
        // fresh, sync brings the items back
        let text = std::fs::read_to_string(&path).ok().filter(|t| !t.is_empty());
        if let Some(text) = text {
            let plain = crypto::open(&key, &text, b"shellport-local-vault")?;
            let file: VaultFile = serde_json::from_slice(&plain)?;
            v.sync_rev = file.sync_rev;
            for it in file.items {
                v.items.insert(it.id.clone(), it);
            }
        }
        Ok(v)
    }

    pub fn needs_save(&self) -> bool {
        !self.ephemeral && self.revision != self.saved_revision
    }

    pub fn save(&mut self) -> anyhow::Result<()> {
        if self.ephemeral {
            return Ok(());
        }
        let Some(key) = self.local_key else { return Ok(()) };
        let file = VaultFile {
            version: 1,
            sync_rev: self.sync_rev,
            items: self.items.values().cloned().collect(),
        };
        let plain = serde_json::to_vec(&file)?;
        let sealed = crypto::seal(&key, &plain, b"shellport-local-vault")?;
        crate::paths::write_atomic(&crate::paths::vault_file(), sealed.as_bytes())?;
        self.saved_revision = self.revision;
        Ok(())
    }

    fn touch(&mut self) {
        self.revision += 1;
    }

    // ----- generic access ------------------------------------------------

    pub fn get(&self, id: &str) -> Option<&ItemData> {
        self.items.get(id).filter(|i| !i.deleted).map(|i| &i.data)
    }

    #[cfg(test)]
    pub fn item(&self, id: &str) -> Option<&Item> {
        self.items.get(id).filter(|i| !i.deleted)
    }

    pub fn live(&self) -> impl Iterator<Item = &Item> {
        self.items.values().filter(|i| !i.deleted)
    }

    /// Creates or replaces an item; returns its id.
    pub fn put(&mut self, id: Option<Id>, data: ItemData) -> Id {
        let id = id.unwrap_or_else(new_id);
        let now = now_ms();
        match self.items.get_mut(&id) {
            Some(existing) => {
                existing.data = data;
                existing.modified_at = now.max(existing.modified_at + 1);
                existing.dirty = true;
                existing.deleted = false;
            }
            None => {
                self.items.insert(
                    id.clone(),
                    Item {
                        id: id.clone(),
                        data,
                        modified_at: now,
                        server_rev: 0,
                        dirty: true,
                        deleted: false,
                    },
                );
            }
        }
        self.touch();
        id
    }

    /// Deletes an item and fixes references to it.
    pub fn delete(&mut self, id: &str) {
        let Some(item) = self.items.get(id) else { return };
        let kind = item.data.kind();
        if item.server_rev == 0 {
            self.items.remove(id);
        } else if let Some(item) = self.items.get_mut(id) {
            item.deleted = true;
            item.dirty = true;
            item.modified_at = now_ms().max(item.modified_at + 1);
        }
        self.touch();
        self.remove_references(id, kind);
    }

    fn remove_references(&mut self, id: &str, kind: &str) {
        let mut updates: Vec<(Id, ItemData)> = Vec::new();
        for it in self.items.values().filter(|i| !i.deleted) {
            let mut d = it.data.clone();
            let changed = match &mut d {
                ItemData::Host(h) => {
                    let mut c = false;
                    if kind == "group" && h.group_id.as_deref() == Some(id) {
                        h.group_id = None;
                        // its place belonged to the old group: at the end of the top level
                        h.position = None;
                        c = true;
                    }
                    c |= clear_config_refs(&mut h.ssh, id);
                    c
                }
                ItemData::Group(g) => {
                    let mut c = false;
                    if g.parent_id.as_deref() == Some(id) {
                        g.parent_id = None;
                        c = true;
                    }
                    c |= clear_config_refs(&mut g.ssh, id);
                    c
                }
                ItemData::Identity(i) => {
                    if i.key_id.as_deref() == Some(id) {
                        i.key_id = None;
                        true
                    } else {
                        false
                    }
                }
                ItemData::PortForward(r) => {
                    if r.host_id.as_deref() == Some(id) {
                        r.host_id = None;
                        true
                    } else {
                        false
                    }
                }
                ItemData::Snippet(s) => {
                    let mut c = false;
                    if s.package_id.as_deref() == Some(id) {
                        s.package_id = None;
                        c = true;
                    }
                    let before = s.run_on.len();
                    s.run_on.retain(|h| h != id);
                    c | (before != s.run_on.len())
                }
                _ => false,
            };
            if changed {
                updates.push((it.id.clone(), d));
            }
        }
        for (uid, d) in updates {
            self.put(Some(uid), d);
        }
    }

    // ----- typed views -----------------------------------------------------

    pub fn hosts(&self) -> Vec<(Id, Host)> {
        let mut v: Vec<(Id, Host)> = self
            .live()
            .filter_map(|i| match &i.data {
                ItemData::Host(h) => Some((i.id.clone(), h.clone())),
                _ => None,
            })
            .collect();
        v.sort_by_key(|a| a.1.display_label().to_lowercase());
        v
    }

    pub fn host(&self, id: &str) -> Option<&Host> {
        match self.get(id) {
            Some(ItemData::Host(h)) => Some(h),
            _ => None,
        }
    }

    pub fn groups(&self) -> Vec<(Id, Group)> {
        let mut v: Vec<(Id, Group)> = self
            .live()
            .filter_map(|i| match &i.data {
                ItemData::Group(g) => Some((i.id.clone(), g.clone())),
                _ => None,
            })
            .collect();
        v.sort_by_key(|a| a.1.label.to_lowercase());
        v
    }

    pub fn group(&self, id: &str) -> Option<&Group> {
        match self.get(id) {
            Some(ItemData::Group(g)) => Some(g),
            _ => None,
        }
    }

    pub fn identities(&self) -> Vec<(Id, Identity)> {
        let mut v: Vec<(Id, Identity)> = self
            .live()
            .filter_map(|i| match &i.data {
                ItemData::Identity(x) => Some((i.id.clone(), x.clone())),
                _ => None,
            })
            .collect();
        v.sort_by_key(|a| a.1.display_label().to_lowercase());
        v
    }

    pub fn identity(&self, id: &str) -> Option<&Identity> {
        match self.get(id) {
            Some(ItemData::Identity(x)) => Some(x),
            _ => None,
        }
    }

    pub fn keys(&self) -> Vec<(Id, SshKey)> {
        let mut v: Vec<(Id, SshKey)> = self
            .live()
            .filter_map(|i| match &i.data {
                ItemData::Key(x) => Some((i.id.clone(), x.clone())),
                _ => None,
            })
            .collect();
        v.sort_by_key(|a| a.1.label.to_lowercase());
        v
    }

    pub fn key(&self, id: &str) -> Option<&SshKey> {
        match self.get(id) {
            Some(ItemData::Key(x)) => Some(x),
            _ => None,
        }
    }

    pub fn rules(&self) -> Vec<(Id, PortForward)> {
        let mut v: Vec<(Id, PortForward)> = self
            .live()
            .filter_map(|i| match &i.data {
                ItemData::PortForward(x) => Some((i.id.clone(), x.clone())),
                _ => None,
            })
            .collect();
        v.sort_by_key(|(_, r)| (r.label.to_lowercase(), r.local_port));
        v
    }

    pub fn snippets(&self) -> Vec<(Id, Snippet)> {
        let mut v: Vec<(Id, Snippet)> = self
            .live()
            .filter_map(|i| match &i.data {
                ItemData::Snippet(x) => Some((i.id.clone(), x.clone())),
                _ => None,
            })
            .collect();
        v.sort_by_key(|(_, s)| s.display_label().to_lowercase());
        v
    }

    pub fn snippet(&self, id: &str) -> Option<&Snippet> {
        match self.get(id) {
            Some(ItemData::Snippet(x)) => Some(x),
            _ => None,
        }
    }

    pub fn packages(&self) -> Vec<(Id, SnippetPackage)> {
        let mut v: Vec<(Id, SnippetPackage)> = self
            .live()
            .filter_map(|i| match &i.data {
                ItemData::Package(x) => Some((i.id.clone(), x.clone())),
                _ => None,
            })
            .collect();
        v.sort_by_key(|(_, p)| p.label.to_lowercase());
        v
    }

    pub fn known_hosts(&self) -> Vec<(Id, KnownHost)> {
        let mut v: Vec<(Id, KnownHost)> = self
            .live()
            .filter_map(|i| match &i.data {
                ItemData::KnownHost(x) => Some((i.id.clone(), x.clone())),
                _ => None,
            })
            .collect();
        v.sort_by_key(|(_, k)| k.hostnames.to_lowercase());
        v
    }

    /// Group chain from the given group up to the root (cycle-safe).
    pub fn group_chain(&self, group_id: Option<&str>) -> Vec<(Id, Group)> {
        let mut out = Vec::new();
        let mut cur = group_id.map(str::to_string);
        while let Some(id) = cur {
            if out.iter().any(|(g, _): &(Id, Group)| *g == id) || out.len() > 32 {
                break;
            }
            match self.group(&id) {
                Some(g) => {
                    cur = g.parent_id.clone();
                    out.push((id, g.clone()));
                }
                None => break,
            }
        }
        out
    }

    /// Effective SSH settings of a host: host values, then each parent group.
    pub fn effective_ssh(&self, host: &Host) -> SshConfig {
        let mut cfg = host.ssh.clone();
        for (_, g) in self.group_chain(host.group_id.as_deref()) {
            cfg.inherit_from(&g.ssh);
        }
        cfg
    }

    /// The hosts directly or indirectly inside a group.
    pub fn hosts_in_group(&self, group_id: &str) -> Vec<(Id, Host)> {
        self.hosts()
            .into_iter()
            .filter(|(_, h)| {
                self.group_chain(h.group_id.as_deref())
                    .iter()
                    .any(|(g, _)| g == group_id)
            })
            .collect()
    }

    // ----- sync bookkeeping --------------------------------------------------

    pub fn dirty_count(&self) -> usize {
        self.items.values().filter(|i| i.dirty).count()
    }

    /// Collects local changes to push.
    pub fn outgoing(&self, include_secrets: bool) -> Vec<OutgoingChange> {
        self.items
            .values()
            .filter(|i| i.dirty)
            .filter(|i| include_secrets || !i.data.is_secret_kind())
            .map(|i| {
                let data = if i.deleted {
                    None
                } else {
                    let mut d = i.data.clone();
                    if !include_secrets {
                        d.strip_inline_secrets();
                    }
                    Some(d)
                };
                OutgoingChange {
                    id: i.id.clone(),
                    kind: i.data.kind().to_string(),
                    base_rev: i.server_rev,
                    modified_at: i.modified_at,
                    deleted: i.deleted,
                    data,
                }
            })
            .collect()
    }

    /// Applies a sync result. `pushed` maps each uploaded id to the
    /// modification time it had when the upload was prepared.
    pub fn apply_sync(
        &mut self,
        rev: u64,
        incoming: Vec<IncomingItem>,
        pushed: &HashMap<Id, i64>,
        conflicts: &[Id],
        include_secrets: bool,
    ) -> usize {
        let mut applied = 0;
        for inc in incoming {
            let local = self.items.get(&inc.id).cloned();
            let was_pushed = pushed.get(&inc.id).copied();
            let conflicted = conflicts.contains(&inc.id);
            // Edited again while the request was in flight: keep the local
            // edit, but base it on the new server revision.
            if let Some(l) = &local {
                let changed_since_push = match was_pushed {
                    Some(at) => l.modified_at != at,
                    None => l.dirty,
                };
                if l.dirty && changed_since_push && !conflicted {
                    if let Some(it) = self.items.get_mut(&inc.id) {
                        it.server_rev = inc.rev;
                    }
                    continue;
                }
            }
            if inc.deleted {
                if self.items.remove(&inc.id).is_some() {
                    applied += 1;
                }
                continue;
            }
            let Some(mut data) = inc.data else { continue };
            if !include_secrets {
                if let Some(l) = &local {
                    data.keep_inline_secrets_from(&l.data);
                }
            }
            self.items.insert(
                inc.id.clone(),
                Item {
                    id: inc.id.clone(),
                    data,
                    modified_at: inc.modified_at,
                    server_rev: inc.rev,
                    dirty: false,
                    deleted: false,
                },
            );
            applied += 1;
        }
        // Pushed items that are not in the response (should not happen) stay
        // dirty and are retried next time.
        self.sync_rev = rev;
        self.touch();
        applied
    }

    /// Forget all server state (after signing out or switching accounts).
    pub fn reset_sync_state(&mut self) {
        let tombstones: Vec<Id> = self
            .items
            .values()
            .filter(|i| i.deleted)
            .map(|i| i.id.clone())
            .collect();
        for id in tombstones {
            self.items.remove(&id);
        }
        for it in self.items.values_mut() {
            it.server_rev = 0;
            it.dirty = true;
        }
        self.sync_rev = 0;
        self.touch();
    }

    // ----- export / import -------------------------------------------------

    /// Every live item, secrets included, for an export file.
    pub fn export_items(&self) -> Vec<ExportedItem> {
        self.live()
            .map(|i| ExportedItem { id: i.id.clone(), modified_at: i.modified_at, data: i.data.clone() })
            .collect()
    }

    /// Takes items from an export file. Ids are kept, so references between
    /// items (groups, jump hosts, keys, snippets) stay intact. Imported items
    /// are marked as changed and reach the sync server like any edit.
    pub fn import_items(&mut self, items: Vec<ExportedItem>, mode: ImportMode) -> ImportReport {
        let mut report = ImportReport::default();
        if mode == ImportMode::Replace {
            let keep: std::collections::HashSet<&str> = items.iter().map(|i| i.id.as_str()).collect();
            let gone: Vec<Id> = self
                .live()
                .filter(|i| !keep.contains(i.id.as_str()))
                .map(|i| i.id.clone())
                .collect();
            let now = now_ms();
            for id in gone {
                let Some(item) = self.items.get_mut(&id) else { continue };
                if item.server_rev == 0 {
                    self.items.remove(&id);
                } else {
                    // tombstone: the deletion is pushed on the next sync
                    item.deleted = true;
                    item.dirty = true;
                    item.modified_at = now.max(item.modified_at + 1);
                }
                report.removed += 1;
            }
        }
        for it in items {
            match self.items.get(&it.id) {
                Some(existing) if !existing.deleted && existing.data == it.data => report.unchanged += 1,
                Some(existing) if !existing.deleted => {
                    report.updated += 1;
                    self.put(Some(it.id), it.data);
                }
                // new, or revives a deleted item (keeping its server revision)
                _ => {
                    report.added += 1;
                    self.put(Some(it.id), it.data);
                }
            }
        }
        self.touch();
        report
    }
}

/// How an import treats what is already in the vault.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum ImportMode {
    /// Add new items, update items with the same id, keep everything else.
    #[default]
    Merge,
    /// Afterwards the vault holds exactly the imported items.
    Replace,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ImportReport {
    pub added: usize,
    pub updated: usize,
    pub unchanged: usize,
    pub removed: usize,
}

impl ImportReport {
    pub fn describe(&self) -> String {
        let mut s = format!("{} new, {} updated, {} unchanged", self.added, self.updated, self.unchanged);
        if self.removed > 0 {
            s.push_str(&format!(", {} removed", self.removed));
        }
        s
    }
}

fn clear_config_refs(c: &mut SshConfig, id: &str) -> bool {
    let mut changed = false;
    for f in [&mut c.key_id, &mut c.identity_id, &mut c.startup_snippet_id] {
        if f.as_deref() == Some(id) {
            *f = None;
            changed = true;
        }
    }
    let before = c.jump_hosts.len();
    c.jump_hosts.retain(|h| h != id);
    changed | (before != c.jump_hosts.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn host(label: &str) -> ItemData {
        ItemData::Host(Host {
            label: label.into(),
            address: format!("{label}.example"),
            ..Default::default()
        })
    }

    /// A crash while saving could leave `vault.dat` empty; the app and the AI
    /// agent program must still open the vault and be able to save again.
    #[test]
    fn an_empty_vault_file_does_not_lock_the_vault() {
        let path = crate::paths::vault_file();
        std::fs::write(&path, b"").unwrap();
        let key = crypto::random_key();
        let mut v = Vault::open_with_key(key).expect("opens");
        let id = v.put(None, ItemData::Host(Host { label: "web".into(), ..Default::default() }));
        v.save().unwrap();
        assert!(Vault::open_with_key(key).unwrap().host(&id).is_some());
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn put_delete_and_references() {
        let mut v = Vault::empty();
        let g = v.put(None, ItemData::Group(Group { label: "G".into(), ..Default::default() }));
        let mut h = Host { label: "a".into(), group_id: Some(g.clone()), ..Default::default() };
        h.ssh.jump_hosts = vec!["x".into()];
        let hid = v.put(None, ItemData::Host(h));
        assert_eq!(v.hosts_in_group(&g).len(), 1);
        v.delete(&g);
        assert!(v.host(&hid).unwrap().group_id.is_none());
        // never-synced items vanish immediately
        assert!(v.group(&g).is_none());
        assert_eq!(v.dirty_count(), 1);
    }

    #[test]
    fn a_hosts_place_is_kept_and_reset_with_its_group() {
        // saved without a place, a host is written exactly as before
        let plain = serde_json::to_string(&Host { label: "a".into(), ..Default::default() }).unwrap();
        assert!(!plain.contains("position"));
        // an older file (no place) reads as not placed; a placed one keeps it
        let old: Host = serde_json::from_str(r#"{"label":"a","address":"a.example"}"#).unwrap();
        assert_eq!(old.position, None);
        let placed: Host = serde_json::from_str(&serde_json::to_string(&Host { position: Some(2.5), ..Default::default() }).unwrap()).unwrap();
        assert_eq!(placed.position, Some(2.5));
        // its group deleted: the host moves to the top level, at the end
        let mut v = Vault::empty();
        let g = v.put(None, ItemData::Group(Group { label: "G".into(), ..Default::default() }));
        let hid = v.put(None, ItemData::Host(Host { label: "a".into(), group_id: Some(g.clone()), position: Some(3.0), ..Default::default() }));
        v.delete(&g);
        assert_eq!(v.host(&hid).unwrap().position, None);
    }

    #[test]
    fn sync_apply_rules() {
        let mut v = Vault::empty();
        let a = v.put(None, host("a"));
        let out = v.outgoing(true);
        assert_eq!(out.len(), 1);
        let pushed: HashMap<Id, i64> = out.iter().map(|c| (c.id.clone(), c.modified_at)).collect();
        // server echoes our item at rev 1 and sends a new remote item
        let incoming = vec![
            IncomingItem { id: a.clone(), rev: 1, modified_at: out[0].modified_at, deleted: false, data: out[0].data.clone() },
            IncomingItem { id: "remote".into(), rev: 2, modified_at: 5, deleted: false, data: Some(host("b")) },
        ];
        v.apply_sync(2, incoming, &pushed, &[], true);
        assert_eq!(v.sync_rev, 2);
        assert_eq!(v.dirty_count(), 0);
        assert_eq!(v.hosts().len(), 2);
        assert_eq!(v.item(&a).unwrap().server_rev, 1);

        // remote deletion
        v.apply_sync(3, vec![IncomingItem { id: "remote".into(), rev: 3, modified_at: 6, deleted: true, data: None }], &HashMap::new(), &[], true);
        assert_eq!(v.hosts().len(), 1);

        // local delete of a synced item becomes a tombstone
        v.delete(&a);
        let out = v.outgoing(true);
        assert_eq!(out.len(), 1);
        assert!(out[0].deleted);
        assert_eq!(out[0].base_rev, 1);
    }

    /// Marks everything as synced at revision `rev` (as after a sync).
    fn mark_synced(v: &mut Vault, rev: u64) {
        for it in v.items.values_mut() {
            it.server_rev = rev;
            it.dirty = false;
        }
    }

    #[test]
    fn export_and_merge_import() {
        let mut src = Vault::empty();
        let g = src.put(None, ItemData::Group(Group { label: "G".into(), ..Default::default() }));
        let mut h = Host { label: "a".into(), group_id: Some(g.clone()), ..Default::default() };
        h.ssh.password = Some("pw".into());
        let hid = src.put(None, ItemData::Host(h));
        src.put(None, ItemData::Key(SshKey { label: "k".into(), private_key: "secret".into(), ..Default::default() }));
        let exported = src.export_items();
        assert_eq!(exported.len(), 3);

        let mut dst = Vault::empty();
        let other = dst.put(None, host("local-only"));
        let r = dst.import_items(exported.clone(), ImportMode::Merge);
        assert_eq!(r, ImportReport { added: 3, updated: 0, unchanged: 0, removed: 0 });
        assert!(dst.host(&other).is_some());
        let imported = dst.host(&hid).unwrap();
        assert_eq!(imported.group_id.as_deref(), Some(g.as_str()));
        assert_eq!(imported.ssh.password.as_deref(), Some("pw"));
        assert_eq!(dst.keys()[0].1.private_key, "secret");

        // same file again: nothing changes, nothing becomes dirty
        mark_synced(&mut dst, 1);
        let r = dst.import_items(exported.clone(), ImportMode::Merge);
        assert_eq!(r.unchanged, 3);
        assert_eq!(dst.dirty_count(), 0);

        // a changed host in the file updates the local one
        let mut changed = exported;
        if let ItemData::Host(h) = &mut changed.iter_mut().find(|i| i.id == hid).unwrap().data {
            h.address = "new.example".into();
        }
        let r = dst.import_items(changed, ImportMode::Merge);
        assert_eq!(r.updated, 1);
        assert_eq!(dst.host(&hid).unwrap().address, "new.example");
        assert_eq!(dst.item(&hid).unwrap().server_rev, 1);
        assert_eq!(dst.dirty_count(), 1);
    }

    #[test]
    fn replace_import() {
        let mut v = Vault::empty();
        let synced = v.put(None, host("synced"));
        let shared = v.put(None, host("shared"));
        mark_synced(&mut v, 4);
        let fresh = v.put(None, host("never-synced"));
        v.delete(&shared);

        let file = vec![
            ExportedItem { id: shared.clone(), modified_at: 1, data: host("shared-from-file") },
            ExportedItem { id: "new".into(), modified_at: 1, data: host("new") },
        ];
        let r = v.import_items(file, ImportMode::Replace);
        assert_eq!(r, ImportReport { added: 2, updated: 0, unchanged: 0, removed: 2 });
        let labels: Vec<String> = v.hosts().into_iter().map(|(_, h)| h.label).collect();
        assert_eq!(labels, vec!["new".to_string(), "shared-from-file".to_string()]);
        // the synced item becomes a tombstone for the server, the other is gone
        assert!(v.items.get(&synced).unwrap().deleted);
        assert!(!v.items.contains_key(&fresh));
        // the revived item keeps its server revision, so sync sends an update
        let out = v.outgoing(true);
        let revived = out.iter().find(|c| c.id == shared).unwrap();
        assert_eq!(revived.base_rev, 4);
        assert!(!revived.deleted);
        assert!(out.iter().any(|c| c.id == synced && c.deleted));
    }

    #[test]
    fn secrets_are_held_back() {
        let mut v = Vault::empty();
        let mut h = Host { label: "a".into(), ..Default::default() };
        h.ssh.password = Some("pw".into());
        v.put(None, ItemData::Host(h));
        v.put(None, ItemData::Identity(Identity { username: "u".into(), ..Default::default() }));
        let out = v.outgoing(false);
        assert_eq!(out.len(), 1);
        match out[0].data.as_ref().unwrap() {
            ItemData::Host(h) => assert!(h.ssh.password.is_none()),
            _ => panic!(),
        }
    }
}
