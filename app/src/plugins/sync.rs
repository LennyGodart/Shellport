//! Plugins on all of a person's devices, through the account's sync.
//!
//! A plugin's folder travels as one item, encrypted like every other item. It
//! goes under a kind the server already takes, so no server has to be updated,
//! and what it really is stands inside the encrypted part: an older Shellport
//! cannot read it and leaves it alone. It is kept out of the vault file for
//! the same reason.
//!
//! What the person allowed does not travel. A plugin that arrives, or a new
//! version of one, does nothing until it was allowed on this device.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::model::now_ms;

/// The kind the server sees.
pub const WIRE_KIND: &str = shellport_proto::kinds::SNIPPET;

/// The most a plugin's folder may weigh to travel. A server takes items up to
/// 1 MB, and encoding and encryption make them larger.
const MAX_BYTES: u64 = 500 * 1024;
const MAX_FILES: usize = 64;
const MAX_DEPTH: usize = 4;
/// Replaced and removed versions of a plugin that are kept.
const KEEP_BACKUPS: usize = 5;

/// A plugin's folder.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Bundle {
    pub id: String,
    /// The files by their path in the folder (with `/`), as base64.
    pub files: BTreeMap<String, String>,
}

/// What is inside the encrypted part of a plugin's item.
#[derive(Serialize, Deserialize)]
#[serde(tag = "kind", content = "data")]
pub enum Payload {
    #[serde(rename = "plugin")]
    Plugin(Bundle),
}

/// Something to upload.
#[derive(Clone, Debug)]
pub struct Change {
    pub item: String,
    pub base_rev: u64,
    pub modified_at: i64,
    /// None: the plugin was removed here.
    pub bundle: Option<Bundle>,
}

/// A plugin's item as it came from the server.
#[derive(Clone, Debug)]
pub struct Incoming {
    pub item: String,
    pub rev: u64,
    pub bundle: Bundle,
}

/// Something that happened to the plugins here, to tell the person.
#[derive(Clone, Debug, PartialEq)]
pub enum News {
    /// A plugin this device did not have, by name.
    New(String),
    /// Another version of a plugin this device had.
    Updated(String),
    /// Removed on another device.
    Removed(String),
}

/// Where the plugins and what the sync notes about them live.
#[derive(Clone, Debug)]
pub struct Places {
    pub plugins: PathBuf,
    /// Replaced and removed folders are kept here.
    pub backups: PathBuf,
    pub state: PathBuf,
}

impl Places {
    pub fn here() -> Places {
        let data = crate::paths::data_dir();
        Places { plugins: super::dir(), backups: data.join("plugin-backups"), state: data.join("plugin-sync.json") }
    }
}

/// What this device knows about the plugins on the server.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct State {
    /// The account this belongs to.
    pub user: String,
    /// Everything on the server was looked at once. Only then does this device upload,
    /// so an old copy of a plugin lying here does not replace a newer one.
    pub pulled: bool,
    /// By plugin id.
    pub plugins: BTreeMap<String, Known>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Known {
    /// The server's revision of the plugin's item.
    pub rev: u64,
    /// The checksum of the folder when this device and the server last agreed.
    pub hash: String,
}

impl State {
    /// The state for this account; a fresh one after signing in somewhere else.
    pub fn load(places: &Places, user: &str) -> State {
        let read: Option<State> = std::fs::read(&places.state).ok().and_then(|b| serde_json::from_slice(&b).ok());
        match read {
            Some(s) if s.user == user => s,
            _ => State { user: user.to_string(), ..Default::default() },
        }
    }

    pub fn save(&self, places: &Places) {
        let Ok(bytes) = serde_json::to_vec_pretty(self) else { return };
        if let Err(e) = crate::paths::write_atomic(&places.state, &bytes) {
            crate::paths::log(&format!("plugin sync: the state could not be saved: {e}"));
        }
    }
}

/// The item a plugin is stored as: the same on every device of the account, and it
/// tells the server nothing about the plugin.
pub fn item_id(vault_key: &str, plugin: &str) -> String {
    let mut h = Sha256::new();
    h.update(b"shellport-plugin-item\0");
    h.update(vault_key.as_bytes());
    h.update(b"\0");
    h.update(plugin.as_bytes());
    let mut bytes = [0u8; 16];
    bytes.copy_from_slice(&h.finalize()[..16]);
    uuid::Builder::from_random_bytes(bytes).into_uuid().to_string()
}

// ----- folders and bundles ---------------------------------------------------------------------

type Files = BTreeMap<String, Vec<u8>>;

fn checksum(files: &Files) -> String {
    let mut h = Sha256::new();
    for (name, bytes) in files {
        h.update((name.len() as u64).to_le_bytes());
        h.update(name.as_bytes());
        h.update((bytes.len() as u64).to_le_bytes());
        h.update(bytes);
    }
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

/// A file or folder name that is safe to create on Windows and on Linux, and that stays
/// where it is put.
fn safe_name(name: &str) -> bool {
    if name.is_empty() || name.len() > 128 || name.starts_with('.') || name.ends_with(['.', ' ']) {
        return false;
    }
    if name.chars().any(|c| c.is_control() || "/\\:*?\"<>|".contains(c)) {
        return false;
    }
    let stem = name.split('.').next().unwrap_or_default().trim().to_ascii_uppercase();
    let numbered = |p: &str| stem.strip_prefix(p).is_some_and(|n| n.len() == 1 && n.as_bytes()[0].is_ascii_digit());
    !(matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL") || numbered("COM") || numbered("LPT"))
}

/// What a plugin's folder on this device looks like.
enum Folder {
    /// It can travel: its files, their checksum, and when a file was last written.
    Ready { files: Files, hash: String, edited: i64 },
    TooLarge,
    /// Not a working plugin at the moment (broken, or in the middle of being written).
    Unreadable,
}

fn read_folder(dir: &Path, id: &str) -> Folder {
    fn walk(dir: &Path, prefix: &str, depth: usize, out: &mut Files, size: &mut u64, edited: &mut i64) -> Result<(), Folder> {
        let entries = std::fs::read_dir(dir).map_err(|_| Folder::Unreadable)?;
        for entry in entries {
            let entry = entry.map_err(|_| Folder::Unreadable)?;
            let name = entry.file_name().to_string_lossy().into_owned();
            let kind = entry.file_type().map_err(|_| Folder::Unreadable)?;
            // links could point anywhere; hidden files and caches are nobody's plugin
            if kind.is_symlink() || !safe_name(&name) || name == "__pycache__" {
                continue;
            }
            let rel = format!("{prefix}{name}");
            if kind.is_dir() {
                if depth + 1 >= MAX_DEPTH {
                    return Err(Folder::TooLarge);
                }
                walk(&entry.path(), &format!("{rel}/"), depth + 1, out, size, edited)?;
            } else if kind.is_file() {
                let meta = entry.metadata().map_err(|_| Folder::Unreadable)?;
                *size += meta.len();
                if *size > MAX_BYTES || out.len() >= MAX_FILES {
                    return Err(Folder::TooLarge);
                }
                if let Some(t) = meta.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()) {
                    *edited = (*edited).max(t.as_millis() as i64);
                }
                out.insert(rel, std::fs::read(entry.path()).map_err(|_| Folder::Unreadable)?);
            }
        }
        Ok(())
    }
    match super::load(dir) {
        Ok(p) if p.manifest.id == id => {}
        _ => return Folder::Unreadable,
    }
    let (mut files, mut size, mut edited) = (Files::new(), 0, 0);
    match walk(dir, "", 0, &mut files, &mut size, &mut edited) {
        Ok(()) => Folder::Ready { hash: checksum(&files), files, edited },
        Err(why) => why,
    }
}

fn pack(id: &str, files: &Files) -> Bundle {
    Bundle { id: id.to_string(), files: files.iter().map(|(name, bytes)| (name.clone(), crate::crypto::b64(bytes))).collect() }
}

/// The files of a bundle, when it is one this device is willing to write.
fn unpack(bundle: &Bundle) -> Option<Files> {
    if !bundle.files.contains_key("plugin.json") || bundle.files.len() > MAX_FILES {
        return None;
    }
    let mut files = Files::new();
    let mut seen = std::collections::HashSet::new();
    let mut size = 0u64;
    for (path, text) in &bundle.files {
        let parts: Vec<&str> = path.split('/').collect();
        if parts.len() > MAX_DEPTH || !parts.iter().all(|p| safe_name(p)) || !seen.insert(path.to_lowercase()) {
            return None;
        }
        let bytes = crate::crypto::unb64(text).ok()?;
        size += bytes.len() as u64;
        if size > MAX_BYTES {
            return None;
        }
        files.insert(path.clone(), bytes);
    }
    Some(files)
}

/// The version a plugin's `plugin.json` gives itself.
fn version_of(files: &Files) -> String {
    files.get("plugin.json").and_then(|b| serde_json::from_slice::<serde_json::Value>(b).ok()).and_then(|v| v["version"].as_str().map(str::to_string)).unwrap_or_default()
}

/// Whether version `a` is higher than version `b`. Only dotted numbers can be; anything else is not.
fn newer(a: &str, b: &str) -> bool {
    fn parse(v: &str) -> Option<Vec<u64>> {
        let mut out: Vec<u64> = v.trim().trim_start_matches('v').split('.').map(|p| p.parse().ok()).collect::<Option<_>>()?;
        while out.last() == Some(&0) {
            out.pop();
        }
        Some(out)
    }
    match (parse(a), parse(b)) {
        (Some(a), Some(b)) => a > b,
        _ => false,
    }
}

fn name_of(dir: &Path, id: &str) -> String {
    super::load(dir).map(|p| p.manifest.name).unwrap_or_else(|_| id.to_string())
}

// ----- upload ----------------------------------------------------------------------------------

/// What this device has to upload: plugins that are new or changed here, and those removed here.
pub fn outgoing(places: &Places, state: &State, vault_key: &str) -> Vec<Change> {
    if !state.pulled {
        return Vec::new();
    }
    // no plugins folder at all says nothing about what the person removed
    let Ok(entries) = std::fs::read_dir(&places.plugins) else { return Vec::new() };
    let mut out = Vec::new();
    for entry in entries.flatten() {
        let id = entry.file_name().to_string_lossy().into_owned();
        if !super::valid_id(&id, true) || !entry.path().is_dir() {
            continue;
        }
        let Folder::Ready { files, hash, edited } = read_folder(&entry.path(), &id) else { continue };
        let known = state.plugins.get(&id);
        if known.is_some_and(|k| k.hash == hash) {
            continue;
        }
        out.push(Change {
            item: item_id(vault_key, &id),
            base_rev: known.map_or(0, |k| k.rev),
            modified_at: if known.is_some() { edited } else { now_ms() },
            bundle: Some(pack(&id, &files)),
        });
    }
    for (id, known) in &state.plugins {
        if !known.hash.is_empty() && !places.plugins.join(id).exists() {
            out.push(Change { item: item_id(vault_key, id), base_rev: known.rev, modified_at: now_ms(), bundle: None });
        }
    }
    out
}

// ----- download --------------------------------------------------------------------------------

/// The answer of one sync round, as far as plugins care.
pub struct Answer<'a> {
    /// What this device uploaded in the round.
    pub sent: &'a [Change],
    /// The items of which the server kept its own version.
    pub conflicts: &'a [String],
    pub incoming: &'a [Incoming],
    /// Deleted items, of any kind.
    pub deleted: &'a [String],
    /// The round asked for everything the server has.
    pub full: bool,
}

/// Takes in the answer of one sync round: puts new versions in place, moves removed
/// plugins away, and notes what this device and the server agree on.
pub fn apply(places: &Places, state: &mut State, vault_key: &str, answer: &Answer) -> Vec<News> {
    let mut news = Vec::new();
    let mut again = false;
    for inc in answer.incoming {
        let id = inc.bundle.id.as_str();
        // the item must be the one this plugin id belongs to, or it could put files into another's folder
        if !super::valid_id(id, true) || item_id(vault_key, id) != inc.item {
            crate::paths::log(&format!("plugin sync: an item that does not fit its plugin id was left out ({id})"));
            continue;
        }
        let Some(remote) = unpack(&inc.bundle) else {
            crate::paths::log(&format!("plugin sync: \"{id}\" from the server is not a plugin folder this device writes"));
            continue;
        };
        let agreed = Known { rev: inc.rev, hash: checksum(&remote) };
        let dir = places.plugins.join(id);
        let known = state.plugins.get(id).cloned();

        // our own upload coming back; the folder may have changed again since, and that goes up next
        let echo = !answer.conflicts.contains(&inc.item)
            && answer.sent.iter().any(|c| c.item == inc.item && c.bundle.as_ref().and_then(unpack).is_some_and(|sent| checksum(&sent) == agreed.hash));
        if echo {
            state.plugins.insert(id.to_string(), agreed);
            continue;
        }

        let had = dir.exists();
        if had {
            match read_folder(&dir, id) {
                Folder::Ready { hash, .. } if hash == agreed.hash => {
                    state.plugins.insert(id.to_string(), agreed);
                    continue;
                }
                Folder::Ready { files, hash, .. } => {
                    // both sides have their own: a higher version here stays and goes up next
                    let changed_here = known.as_ref().is_none_or(|k| k.hash != hash);
                    if changed_here && newer(&version_of(&files), &version_of(&remote)) {
                        state.plugins.insert(id.to_string(), agreed);
                        continue;
                    }
                }
                // nobody's folder is replaced while it cannot be read or is too big to be kept in step
                Folder::TooLarge | Folder::Unreadable => continue,
            }
        } else if known.as_ref().is_some_and(|k| !k.hash.is_empty() && inc.rev <= k.rev) {
            // removed here, and the server has nothing newer: the removal goes up next
            continue;
        }

        match install(places, id, &remote) {
            Ok(name) => {
                state.plugins.insert(id.to_string(), agreed);
                news.push(if had { News::Updated(name) } else { News::New(name) });
            }
            Err(Refused::Invalid(why)) => crate::paths::log(&format!("plugin sync: \"{id}\" from the server was left out: {why}")),
            Err(Refused::Disk(e)) => {
                crate::paths::log(&format!("plugin sync: \"{id}\" could not be written: {e}"));
                again = true;
            }
        }
    }

    for item in answer.deleted {
        let Some(id) = state.plugins.keys().find(|id| item_id(vault_key, id) == *item).cloned() else { continue };
        let known = state.plugins.remove(&id).unwrap_or_default();
        let dir = places.plugins.join(&id);
        // a folder that was changed here since stays, and goes up again
        if let Folder::Ready { hash, .. } = read_folder(&dir, &id) {
            if hash == known.hash {
                let name = name_of(&dir, &id);
                match move_away(places, &id) {
                    Ok(_) => news.push(News::Removed(name)),
                    Err(e) => {
                        crate::paths::log(&format!("plugin sync: \"{id}\" could not be moved away: {e}"));
                        state.plugins.insert(id, known);
                        again = true;
                    }
                }
            }
        }
    }

    // uploads the server turned down without sending its version along: not tried again as they are
    for change in answer.sent.iter().filter(|c| answer.conflicts.contains(&c.item)) {
        if answer.incoming.iter().any(|i| i.item == change.item) || answer.deleted.contains(&change.item) {
            continue;
        }
        match &change.bundle {
            Some(bundle) => {
                if let Some(files) = unpack(bundle) {
                    state.plugins.entry(bundle.id.clone()).or_default().hash = checksum(&files);
                }
            }
            None => state.plugins.retain(|id, _| item_id(vault_key, id) != change.item),
        }
    }

    if again {
        // the next round asks for everything again
        state.pulled = false;
    } else if answer.full {
        state.pulled = true;
    }
    news
}

enum Refused {
    /// Not a working plugin: there is no point in trying again.
    Invalid(String),
    Disk(std::io::Error),
}

/// Writes a plugin's folder: completely beside its place first, checked, and only then in its place.
fn install(places: &Places, id: &str, files: &Files) -> Result<String, Refused> {
    std::fs::create_dir_all(&places.backups).map_err(Refused::Disk)?;
    let staging = places.backups.join(format!(".incoming-{id}"));
    if staging.exists() {
        std::fs::remove_dir_all(&staging).map_err(Refused::Disk)?;
    }
    for (name, bytes) in files {
        let path = name.split('/').fold(staging.clone(), |p, part| p.join(part));
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(Refused::Disk)?;
        }
        std::fs::write(&path, bytes).map_err(Refused::Disk)?;
    }
    let checked = super::load(&staging).and_then(|p| if p.manifest.id == id { Ok(p.manifest.name) } else { Err(format!("its id is \"{}\"", p.manifest.id)) });
    let name = match checked {
        Ok(name) => name,
        Err(why) => {
            let _ = std::fs::remove_dir_all(&staging);
            return Err(Refused::Invalid(why));
        }
    };
    std::fs::create_dir_all(&places.plugins).map_err(Refused::Disk)?;
    let target = places.plugins.join(id);
    let old = if target.exists() { Some(move_away(places, id).map_err(Refused::Disk)?) } else { None };
    if let Err(e) = std::fs::rename(&staging, &target) {
        if let Some(old) = old {
            let _ = std::fs::rename(old, &target);
        }
        return Err(Refused::Disk(e));
    }
    Ok(name)
}

/// Moves a plugin's folder to the kept versions; returns where it is now.
fn move_away(places: &Places, id: &str) -> std::io::Result<PathBuf> {
    std::fs::create_dir_all(&places.backups)?;
    let mut stamp = now_ms();
    let mut to = places.backups.join(format!("{id}@{stamp}"));
    while to.exists() {
        stamp += 1;
        to = places.backups.join(format!("{id}@{stamp}"));
    }
    std::fs::rename(places.plugins.join(id), &to)?;
    // only the last few of this plugin stay
    let prefix = format!("{id}@");
    if let Ok(entries) = std::fs::read_dir(&places.backups) {
        let mut kept: Vec<(i64, PathBuf)> = entries.flatten().filter_map(|e| Some((e.file_name().to_str()?.strip_prefix(&prefix)?.parse().ok()?, e.path()))).collect();
        kept.sort();
        let extra = kept.len().saturating_sub(KEEP_BACKUPS);
        for (_, path) in kept.into_iter().take(extra) {
            let _ = std::fs::remove_dir_all(path);
        }
    }
    Ok(to)
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: &str = "test-vault-key";

    struct Device {
        places: Places,
        state: State,
        root: PathBuf,
    }

    impl Drop for Device {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    impl Device {
        fn new(name: &str) -> Device {
            let root = std::env::temp_dir().join(format!("shellport-plugin-sync-{}-{name}", std::process::id()));
            let _ = std::fs::remove_dir_all(&root);
            let places = Places { plugins: root.join("plugins"), backups: root.join("backups"), state: root.join("state.json") };
            std::fs::create_dir_all(&places.plugins).unwrap();
            Device { places, state: State { user: "u".into(), pulled: true, ..Default::default() }, root }
        }

        fn write(&self, id: &str, version: &str, script: &str) {
            let dir = self.places.plugins.join(id);
            std::fs::create_dir_all(&dir).unwrap();
            let manifest = serde_json::json!({"id": id, "name": format!("Plugin {id}"), "version": version, "actions": [{"id": "run", "title": "Run", "script": "run.sh"}]});
            std::fs::write(dir.join("plugin.json"), serde_json::to_vec_pretty(&manifest).unwrap()).unwrap();
            std::fs::write(dir.join("run.sh"), script).unwrap();
        }

        fn script(&self, id: &str) -> String {
            std::fs::read_to_string(self.places.plugins.join(id).join("run.sh")).unwrap_or_default()
        }

        fn take(&mut self, answer: Answer) -> Vec<News> {
            apply(&self.places, &mut self.state, KEY, &answer)
        }

        fn receive(&mut self, incoming: &[Incoming]) -> Vec<News> {
            self.take(Answer { sent: &[], conflicts: &[], incoming, deleted: &[], full: false })
        }
    }

    fn from_server(device: &Device, id: &str, rev: u64) -> Incoming {
        let Folder::Ready { files, .. } = read_folder(&device.places.plugins.join(id), id) else { panic!("{id} cannot be read") };
        Incoming { item: item_id(KEY, id), rev, bundle: pack(id, &files) }
    }

    #[test]
    fn a_new_plugin_goes_up_once_and_arrives_on_the_other_device() {
        let mut a = Device::new("new-a");
        let mut b = Device::new("new-b");
        a.write("wiz", "1.0", "du");
        let up = outgoing(&a.places, &a.state, KEY);
        assert_eq!(up.len(), 1);
        assert_eq!((up[0].base_rev, up[0].item.clone()), (0, item_id(KEY, "wiz")));

        // the server sends it back to A with its revision, and to B
        let inc = Incoming { item: up[0].item.clone(), rev: 7, bundle: up[0].bundle.clone().unwrap() };
        assert!(a.take(Answer { sent: &up, conflicts: &[], incoming: std::slice::from_ref(&inc), deleted: &[], full: false }).is_empty());
        assert!(outgoing(&a.places, &a.state, KEY).is_empty(), "nothing left to do");

        assert_eq!(b.receive(std::slice::from_ref(&inc)), [News::New("Plugin wiz".into())]);
        assert_eq!(b.script("wiz"), "du");
        assert!(outgoing(&b.places, &b.state, KEY).is_empty(), "what arrived is not sent back");
    }

    #[test]
    fn nothing_goes_up_before_the_server_was_looked_at() {
        let mut a = Device::new("first");
        a.state.pulled = false;
        a.write("wiz", "1.0", "old copy");
        assert!(outgoing(&a.places, &a.state, KEY).is_empty());
        a.take(Answer { sent: &[], conflicts: &[], incoming: &[], deleted: &[], full: true });
        assert_eq!(outgoing(&a.places, &a.state, KEY).len(), 1);
    }

    #[test]
    fn a_new_version_replaces_the_old_one_and_the_old_one_is_kept() {
        let mut b = Device::new("update-b");
        let src = Device::new("update-src");
        src.write("wiz", "1.0", "v1");
        b.receive(&[from_server(&src, "wiz", 1)]);
        src.write("wiz", "1.1", "v2");
        assert_eq!(b.receive(&[from_server(&src, "wiz", 2)]), [News::Updated("Plugin wiz".into())]);
        assert_eq!(b.script("wiz"), "v2");
        assert_eq!(b.state.plugins["wiz"].rev, 2);
        let kept: Vec<_> = std::fs::read_dir(&b.places.backups).unwrap().flatten().collect();
        assert_eq!(kept.len(), 1);
        assert_eq!(std::fs::read_to_string(kept[0].path().join("run.sh")).unwrap(), "v1");
    }

    #[test]
    fn on_first_contact_the_higher_version_wins() {
        let src = Device::new("contact-src");
        src.write("wiz", "2.0", "server");
        // an older copy lies here
        let mut old = Device::new("contact-old");
        old.write("wiz", "1.9", "old copy");
        assert_eq!(old.receive(&[from_server(&src, "wiz", 4)]).len(), 1);
        assert_eq!(old.script("wiz"), "server");
        assert!(outgoing(&old.places, &old.state, KEY).is_empty());
        // a newer copy lies here
        let mut fresh = Device::new("contact-new");
        fresh.write("wiz", "2.1", "newer copy");
        assert!(fresh.receive(&[from_server(&src, "wiz", 4)]).is_empty());
        assert_eq!(fresh.script("wiz"), "newer copy");
        let up = outgoing(&fresh.places, &fresh.state, KEY);
        assert_eq!((up.len(), up[0].base_rev), (1, 4), "and it goes up on top of the server's");
    }

    #[test]
    fn an_edit_during_the_upload_is_not_undone_by_the_echo() {
        let mut a = Device::new("echo");
        a.write("wiz", "1.0", "first");
        let up = outgoing(&a.places, &a.state, KEY);
        a.write("wiz", "1.0", "edited while uploading");
        let inc = Incoming { item: up[0].item.clone(), rev: 3, bundle: up[0].bundle.clone().unwrap() };
        assert!(a.take(Answer { sent: &up, conflicts: &[], incoming: &[inc], deleted: &[], full: false }).is_empty());
        assert_eq!(a.script("wiz"), "edited while uploading");
        assert_eq!(outgoing(&a.places, &a.state, KEY).len(), 1);
    }

    #[test]
    fn a_removal_travels_and_the_folder_is_kept() {
        let mut a = Device::new("remove-a");
        let mut b = Device::new("remove-b");
        let src = Device::new("remove-src");
        src.write("wiz", "1.0", "du");
        let inc = from_server(&src, "wiz", 1);
        a.receive(std::slice::from_ref(&inc));
        b.receive(std::slice::from_ref(&inc));
        std::fs::remove_dir_all(a.places.plugins.join("wiz")).unwrap();
        let up = outgoing(&a.places, &a.state, KEY);
        assert_eq!(up.len(), 1);
        assert!(up[0].bundle.is_none() && up[0].base_rev == 1);
        let gone = vec![up[0].item.clone()];
        assert!(a.take(Answer { sent: &up, conflicts: &[], incoming: &[], deleted: &gone, full: false }).is_empty());
        assert!(outgoing(&a.places, &a.state, KEY).is_empty());

        assert_eq!(b.take(Answer { sent: &[], conflicts: &[], incoming: &[], deleted: &gone, full: false }), [News::Removed("Plugin wiz".into())]);
        assert!(!b.places.plugins.join("wiz").exists());
        assert_eq!(std::fs::read_dir(&b.places.backups).unwrap().count(), 1);
    }

    #[test]
    fn a_plugin_changed_here_survives_a_removal_elsewhere() {
        let mut b = Device::new("survive");
        let src = Device::new("survive-src");
        src.write("wiz", "1.0", "du");
        b.receive(&[from_server(&src, "wiz", 1)]);
        b.write("wiz", "1.1", "du -x");
        assert!(b.take(Answer { sent: &[], conflicts: &[], incoming: &[], deleted: &[item_id(KEY, "wiz")], full: false }).is_empty());
        assert_eq!(b.script("wiz"), "du -x");
        assert_eq!(outgoing(&b.places, &b.state, KEY).len(), 1);
    }

    #[test]
    fn no_plugins_folder_is_not_a_removal() {
        let mut a = Device::new("nofolder");
        a.state.plugins.insert("wiz".into(), Known { rev: 1, hash: "abc".into() });
        std::fs::remove_dir_all(&a.places.plugins).unwrap();
        assert!(outgoing(&a.places, &a.state, KEY).is_empty());
    }

    #[test]
    fn an_upload_that_was_turned_down_is_not_repeated_forever() {
        let mut a = Device::new("turned");
        a.write("wiz", "1.0", "du");
        let up = outgoing(&a.places, &a.state, KEY);
        let conflicts = vec![up[0].item.clone()];
        a.take(Answer { sent: &up, conflicts: &conflicts, incoming: &[], deleted: &[], full: false });
        assert!(outgoing(&a.places, &a.state, KEY).is_empty());
        a.write("wiz", "1.1", "du -x");
        assert_eq!(outgoing(&a.places, &a.state, KEY).len(), 1, "a new edit tries again");
    }

    #[test]
    fn what_comes_from_the_server_stays_inside_its_folder() {
        let mut b = Device::new("hostile");
        let src = Device::new("hostile-src");
        src.write("wiz", "1.0", "du");
        for bad in ["../evil.sh", "..\\evil.sh", "/etc/evil", "C:evil.sh", "a/../../evil", "con", "a/nul.txt", ".hidden", "x."] {
            let mut inc = from_server(&src, "wiz", 1);
            inc.bundle.files.insert(bad.to_string(), crate::crypto::b64(b"boom"));
            assert!(unpack(&inc.bundle).is_none(), "{bad}");
            assert!(b.receive(&[inc]).is_empty());
            assert!(!b.places.plugins.join("wiz").exists(), "{bad}");
        }
        // an item that names another plugin's folder
        let mut inc = from_server(&src, "wiz", 1);
        inc.item = item_id(KEY, "other");
        assert!(b.receive(&[inc]).is_empty());
        // a folder that is not a working plugin
        let mut inc = from_server(&src, "wiz", 1);
        inc.bundle.files.insert("plugin.json".into(), crate::crypto::b64(b"{}"));
        assert!(b.receive(&[inc]).is_empty());
        assert!(!b.places.plugins.join("wiz").exists());
        assert!(b.state.pulled, "a plugin that will never work is not asked for again");
    }

    #[test]
    fn a_folder_too_big_to_travel_stays_here() {
        let mut a = Device::new("big");
        a.write("wiz", "1.0", "du");
        std::fs::write(a.places.plugins.join("wiz").join("data.bin"), vec![7u8; MAX_BYTES as usize + 1]).unwrap();
        assert!(outgoing(&a.places, &a.state, KEY).is_empty());
        let src = Device::new("big-src");
        src.write("wiz", "9.0", "server");
        assert!(a.receive(&[from_server(&src, "wiz", 1)]).is_empty());
        assert_eq!(a.script("wiz"), "du", "and it is not replaced");
    }

    #[test]
    fn an_older_shellport_cannot_take_it_for_one_of_its_items() {
        let src = Device::new("older");
        src.write("wiz", "1.0", "du");
        let plain = serde_json::to_vec(&Payload::Plugin(from_server(&src, "wiz", 1).bundle)).unwrap();
        assert!(serde_json::from_slice::<crate::model::ItemData>(&plain).is_err());
    }

    #[test]
    fn versions() {
        assert!(newer("1.10", "1.9") && newer("2.0", "1.99.9") && newer("1.0.1", "1"));
        assert!(!newer("1.0", "1.0.0") && !newer("1.9", "1.10") && !newer("", "1.0") && !newer("beta", "1.0"));
    }
}
