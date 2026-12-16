//! Storage on top of redb (a pure-Rust embedded, transactional key-value
//! store). All vault contents are opaque ciphertext produced by clients.

use std::path::Path;

use redb::{Database, ReadableTable, TableDefinition};
use serde::{Deserialize, Serialize};
use shellport_proto::{KdfParams, SyncChange, SyncItem};

/// user id -> UserRecord (JSON)
const USERS: TableDefinition<&str, &[u8]> = TableDefinition::new("users");
/// lower-case email -> user id
const EMAILS: TableDefinition<&str, &str> = TableDefinition::new("emails");
/// sha256(token) hex -> SessionRecord (JSON)
const SESSIONS: TableDefinition<&str, &[u8]> = TableDefinition::new("sessions");
/// (user id, sha256(token) hex) -> ()
const USER_SESSIONS: TableDefinition<(&str, &str), ()> = TableDefinition::new("user_sessions");
/// (user id, item id) -> ItemRecord (JSON)
const ITEMS: TableDefinition<(&str, &str), &[u8]> = TableDefinition::new("items");
/// (user id, revision) -> item id
const REVS: TableDefinition<(&str, u64), &str> = TableDefinition::new("revs");

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct UserRecord {
    pub id: String,
    pub email: String,
    pub kdf: KdfParams,
    /// Argon2id PHC string of the client's authentication key.
    pub auth_hash: String,
    pub wrapped_vault_key: String,
    pub created_at: i64,
    pub rev: u64,
    #[serde(default)]
    pub item_count: u64,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct SessionRecord {
    pub user_id: String,
    pub device_name: String,
    pub created_at: i64,
    pub last_seen: i64,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
struct ItemRecord {
    kind: String,
    rev: u64,
    modified_at: i64,
    deleted: bool,
    data: String,
}

pub struct Store {
    db: Database,
}

pub type DbResult<T> = Result<T, anyhow::Error>;

/// Result of applying a push.
pub struct SyncOutcome {
    pub rev: u64,
    pub items: Vec<SyncItem>,
    pub conflicts: Vec<String>,
    pub changed: bool,
}

#[derive(Debug)]
pub enum SyncError {
    TooManyItems,
    Db(anyhow::Error),
}

impl From<anyhow::Error> for SyncError {
    fn from(e: anyhow::Error) -> Self {
        SyncError::Db(e)
    }
}

fn to_json<T: Serialize>(v: &T) -> Vec<u8> {
    serde_json::to_vec(v).unwrap_or_default()
}

fn from_json<T: for<'de> Deserialize<'de>>(b: &[u8]) -> DbResult<T> {
    Ok(serde_json::from_slice(b)?)
}

impl Store {
    pub fn open(path: &Path) -> DbResult<Store> {
        let db = Database::create(path)?;
        let txn = db.begin_write()?;
        {
            txn.open_table(USERS)?;
            txn.open_table(EMAILS)?;
            txn.open_table(SESSIONS)?;
            txn.open_table(USER_SESSIONS)?;
            txn.open_table(ITEMS)?;
            txn.open_table(REVS)?;
        }
        txn.commit()?;
        Ok(Store { db })
    }

    // ----- users ---------------------------------------------------------

    pub fn user_by_email(&self, email: &str) -> DbResult<Option<UserRecord>> {
        let r = self.db.begin_read()?;
        let emails = r.open_table(EMAILS)?;
        let Some(id) = emails.get(email)? else {
            return Ok(None);
        };
        let id = id.value().to_string();
        let users = r.open_table(USERS)?;
        match users.get(id.as_str())? {
            Some(v) => Ok(Some(from_json(v.value())?)),
            None => Ok(None),
        }
    }

    pub fn user_by_id(&self, id: &str) -> DbResult<Option<UserRecord>> {
        let r = self.db.begin_read()?;
        let users = r.open_table(USERS)?;
        match users.get(id)? {
            Some(v) => Ok(Some(from_json(v.value())?)),
            None => Ok(None),
        }
    }

    /// Creates a user; returns false when the email is taken.
    pub fn create_user(&self, user: &UserRecord) -> DbResult<bool> {
        let txn = self.db.begin_write()?;
        {
            let mut emails = txn.open_table(EMAILS)?;
            if emails.get(user.email.as_str())?.is_some() {
                return Ok(false);
            }
            emails.insert(user.email.as_str(), user.id.as_str())?;
            let mut users = txn.open_table(USERS)?;
            users.insert(user.id.as_str(), to_json(user).as_slice())?;
        }
        txn.commit()?;
        Ok(true)
    }

    pub fn update_user(&self, user: &UserRecord) -> DbResult<()> {
        let txn = self.db.begin_write()?;
        {
            let mut users = txn.open_table(USERS)?;
            users.insert(user.id.as_str(), to_json(user).as_slice())?;
        }
        txn.commit()?;
        Ok(())
    }

    pub fn list_users(&self) -> DbResult<Vec<UserRecord>> {
        let r = self.db.begin_read()?;
        let users = r.open_table(USERS)?;
        let mut out = Vec::new();
        for row in users.iter()? {
            let (_, v) = row?;
            out.push(from_json::<UserRecord>(v.value())?);
        }
        out.sort_by(|a, b| a.email.cmp(&b.email));
        Ok(out)
    }

    /// Removes a user with every item and session.
    pub fn delete_user(&self, user_id: &str) -> DbResult<bool> {
        let txn = self.db.begin_write()?;
        {
            let mut users = txn.open_table(USERS)?;
            let Some(rec) = users.remove(user_id)? else {
                return Ok(false);
            };
            let rec: UserRecord = from_json(rec.value())?;
            let mut emails = txn.open_table(EMAILS)?;
            emails.remove(rec.email.as_str())?;

            let mut items = txn.open_table(ITEMS)?;
            let item_ids: Vec<String> = items
                .range((user_id, "")..)?
                .map_while(|row| {
                    let (k, _) = row.ok()?;
                    let (u, i) = k.value();
                    (u == user_id).then(|| i.to_string())
                })
                .collect();
            for id in &item_ids {
                items.remove((user_id, id.as_str()))?;
            }
            let mut revs = txn.open_table(REVS)?;
            let rev_keys: Vec<u64> = revs
                .range((user_id, 0u64)..=(user_id, u64::MAX))?
                .filter_map(|row| row.ok().map(|(k, _)| k.value().1))
                .collect();
            for r in rev_keys {
                revs.remove((user_id, r))?;
            }
            let mut us = txn.open_table(USER_SESSIONS)?;
            let tokens: Vec<String> = us
                .range((user_id, "")..)?
                .map_while(|row| {
                    let (k, _) = row.ok()?;
                    let (u, t) = k.value();
                    (u == user_id).then(|| t.to_string())
                })
                .collect();
            let mut sessions = txn.open_table(SESSIONS)?;
            for t in &tokens {
                us.remove((user_id, t.as_str()))?;
                sessions.remove(t.as_str())?;
            }
        }
        txn.commit()?;
        Ok(true)
    }

    // ----- sessions ------------------------------------------------------

    pub fn create_session(&self, token_hash: &str, session: &SessionRecord) -> DbResult<()> {
        let txn = self.db.begin_write()?;
        {
            let mut sessions = txn.open_table(SESSIONS)?;
            sessions.insert(token_hash, to_json(session).as_slice())?;
            let mut us = txn.open_table(USER_SESSIONS)?;
            us.insert((session.user_id.as_str(), token_hash), ())?;
        }
        txn.commit()?;
        Ok(())
    }

    pub fn session(&self, token_hash: &str) -> DbResult<Option<SessionRecord>> {
        let r = self.db.begin_read()?;
        let sessions = r.open_table(SESSIONS)?;
        match sessions.get(token_hash)? {
            Some(v) => Ok(Some(from_json(v.value())?)),
            None => Ok(None),
        }
    }

    pub fn touch_session(&self, token_hash: &str, now: i64) -> DbResult<()> {
        let txn = self.db.begin_write()?;
        {
            let mut sessions = txn.open_table(SESSIONS)?;
            let current = sessions
                .get(token_hash)?
                .map(|v| from_json::<SessionRecord>(v.value()));
            if let Some(Ok(mut s)) = current {
                s.last_seen = now;
                sessions.insert(token_hash, to_json(&s).as_slice())?;
            }
        }
        txn.commit()?;
        Ok(())
    }

    pub fn sessions_of(&self, user_id: &str) -> DbResult<Vec<(String, SessionRecord)>> {
        let r = self.db.begin_read()?;
        let us = r.open_table(USER_SESSIONS)?;
        let sessions = r.open_table(SESSIONS)?;
        let mut out = Vec::new();
        for row in us.range((user_id, "")..)? {
            let (k, _) = row?;
            let (u, t) = k.value();
            if u != user_id {
                break;
            }
            if let Some(v) = sessions.get(t)? {
                out.push((t.to_string(), from_json::<SessionRecord>(v.value())?));
            }
        }
        out.sort_by_key(|(_, s)| -s.last_seen);
        Ok(out)
    }

    pub fn delete_session(&self, user_id: &str, token_hash: &str) -> DbResult<bool> {
        let txn = self.db.begin_write()?;
        let existed;
        {
            let mut us = txn.open_table(USER_SESSIONS)?;
            existed = us.remove((user_id, token_hash))?.is_some();
            let mut sessions = txn.open_table(SESSIONS)?;
            sessions.remove(token_hash)?;
        }
        txn.commit()?;
        Ok(existed)
    }

    // ----- items -----------------------------------------------------------

    /// Applies pushed changes and returns everything newer than `since`.
    ///
    /// Conflict rule: a change based on an older revision than the server's
    /// still wins when its modification time is newer (last writer wins);
    /// otherwise the server keeps its version and reports a conflict.
    pub fn sync(
        &self,
        user_id: &str,
        since: u64,
        changes: &[SyncChange],
        max_items: u64,
    ) -> Result<SyncOutcome, SyncError> {
        let txn = self.db.begin_write().map_err(anyhow::Error::from)?;
        let mut conflicts = Vec::new();
        let mut changed = false;
        let rev;
        {
            let mut users = txn.open_table(USERS).map_err(anyhow::Error::from)?;
            let mut user: UserRecord = match users.get(user_id).map_err(anyhow::Error::from)? {
                Some(v) => from_json(v.value())?,
                None => return Err(SyncError::Db(anyhow::anyhow!("unknown user"))),
            };
            let mut items = txn.open_table(ITEMS).map_err(anyhow::Error::from)?;
            let mut revs = txn.open_table(REVS).map_err(anyhow::Error::from)?;
            for ch in changes {
                let existing: Option<ItemRecord> = match items
                    .get((user_id, ch.id.as_str()))
                    .map_err(anyhow::Error::from)?
                {
                    Some(v) => Some(from_json(v.value())?),
                    None => None,
                };
                let accept = match &existing {
                    None => true,
                    Some(e) if e.rev <= ch.base_rev => true,
                    Some(e) => ch.modified_at > e.modified_at,
                };
                if !accept {
                    conflicts.push(ch.id.clone());
                    continue;
                }
                if existing.is_none() {
                    if ch.deleted {
                        // Deleting something the server never had: remember the
                        // tombstone anyway so other devices drop their copies.
                    }
                    if user.item_count >= max_items {
                        return Err(SyncError::TooManyItems);
                    }
                    user.item_count += 1;
                }
                user.rev += 1;
                if let Some(e) = &existing {
                    revs.remove((user_id, e.rev)).map_err(anyhow::Error::from)?;
                }
                let rec = ItemRecord {
                    kind: ch.kind.clone(),
                    rev: user.rev,
                    modified_at: ch.modified_at,
                    deleted: ch.deleted,
                    data: if ch.deleted { String::new() } else { ch.data.clone() },
                };
                items
                    .insert((user_id, ch.id.as_str()), to_json(&rec).as_slice())
                    .map_err(anyhow::Error::from)?;
                revs.insert((user_id, user.rev), ch.id.as_str())
                    .map_err(anyhow::Error::from)?;
                changed = true;
            }
            rev = user.rev;
            if changed {
                users
                    .insert(user_id, to_json(&user).as_slice())
                    .map_err(anyhow::Error::from)?;
            }
        }
        txn.commit().map_err(anyhow::Error::from)?;
        let items = self.items_since(user_id, since)?;
        Ok(SyncOutcome {
            rev,
            items,
            conflicts,
            changed,
        })
    }

    pub fn items_since(&self, user_id: &str, since: u64) -> DbResult<Vec<SyncItem>> {
        let r = self.db.begin_read()?;
        let revs = r.open_table(REVS)?;
        let items = r.open_table(ITEMS)?;
        let mut out = Vec::new();
        if since == u64::MAX {
            return Ok(out);
        }
        for row in revs.range((user_id, since + 1)..=(user_id, u64::MAX))? {
            let (_, id) = row?;
            let id = id.value().to_string();
            if let Some(v) = items.get((user_id, id.as_str()))? {
                let rec: ItemRecord = from_json(v.value())?;
                out.push(SyncItem {
                    id,
                    kind: rec.kind,
                    rev: rec.rev,
                    modified_at: rec.modified_at,
                    deleted: rec.deleted,
                    data: rec.data,
                });
            }
        }
        Ok(out)
    }

    pub fn current_rev(&self, user_id: &str) -> DbResult<u64> {
        Ok(self.user_by_id(user_id)?.map(|u| u.rev).unwrap_or(0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kdf() -> KdfParams {
        KdfParams {
            algorithm: "argon2id".into(),
            salt: "c2FsdA==".into(),
            memory_kib: 1024,
            iterations: 1,
            parallelism: 1,
        }
    }

    fn change(id: &str, base: u64, at: i64, data: &str) -> SyncChange {
        SyncChange {
            id: id.into(),
            kind: "host".into(),
            base_rev: base,
            modified_at: at,
            deleted: false,
            data: data.into(),
        }
    }

    #[test]
    fn sync_and_conflicts() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("t.redb")).unwrap();
        let user = UserRecord {
            id: "u1".into(),
            email: "a@b.c".into(),
            kdf: kdf(),
            auth_hash: String::new(),
            wrapped_vault_key: String::new(),
            created_at: 0,
            rev: 0,
            item_count: 0,
        };
        assert!(store.create_user(&user).unwrap());
        assert!(!store.create_user(&user).unwrap());

        // device A pushes two items
        let out = store
            .sync("u1", 0, &[change("h1", 0, 10, "A1"), change("h2", 0, 10, "A2")], 100)
            .unwrap();
        assert_eq!(out.rev, 2);
        assert_eq!(out.items.len(), 2);

        // device B (seen nothing) pulls everything
        let pulled = store.items_since("u1", 0).unwrap();
        assert_eq!(pulled.len(), 2);

        // B edits h1 based on rev 1 -> accepted
        let out = store.sync("u1", 2, &[change("h1", 1, 20, "B1")], 100).unwrap();
        assert_eq!(out.rev, 3);
        assert!(out.conflicts.is_empty());

        // A edits h1 based on stale rev 1 with an older timestamp -> conflict
        let out = store.sync("u1", 2, &[change("h1", 1, 15, "A1b")], 100).unwrap();
        assert_eq!(out.conflicts, vec!["h1".to_string()]);
        assert_eq!(out.items.len(), 1);
        assert_eq!(out.items[0].data, "B1");

        // delete h2
        let mut del = change("h2", 2, 30, "");
        del.deleted = true;
        let out = store.sync("u1", 3, &[del], 100).unwrap();
        assert_eq!(out.items.len(), 1);
        assert!(out.items[0].deleted);
        assert!(out.items[0].data.is_empty());

        // limits
        let err = store.sync("u1", 0, &[change("h3", 0, 1, "x")], 2);
        assert!(matches!(err, Err(SyncError::TooManyItems)));

        assert!(store.delete_user("u1").unwrap());
        assert!(store.user_by_email("a@b.c").unwrap().is_none());
        assert!(store.items_since("u1", 0).unwrap().is_empty());
    }
}
