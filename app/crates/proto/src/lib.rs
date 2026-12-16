//! Wire types shared by the Shellport desktop client and the Shellport sync
//! server. Everything the server stores about vault contents is opaque
//! ciphertext: the client encrypts each item before upload, the server only
//! sees ids, kinds, revisions and timestamps.

use serde::{Deserialize, Serialize};

/// Version of the HTTP API described by this crate.
pub const API_VERSION: u32 = 1;

/// Paths of the HTTP API (all relative to the server's base URL).
pub mod paths {
    pub const INFO: &str = "/api/v1/info";
    pub const PRELOGIN: &str = "/api/v1/auth/prelogin";
    pub const REGISTER: &str = "/api/v1/auth/register";
    pub const LOGIN: &str = "/api/v1/auth/login";
    pub const LOGOUT: &str = "/api/v1/auth/logout";
    pub const SYNC: &str = "/api/v1/sync";
    pub const SYNC_WAIT: &str = "/api/v1/sync/wait";
    pub const ACCOUNT: &str = "/api/v1/account";
    pub const ACCOUNT_PASSWORD: &str = "/api/v1/account/password";
    pub const ACCOUNT_DELETE: &str = "/api/v1/account/delete";
    pub const DEVICES: &str = "/api/v1/devices";
    pub const UPDATES_LATEST: &str = "/api/v1/updates/latest";
    pub const RELEASES: &str = "/releases";
}

/// Kinds of synchronised vault items.
pub mod kinds {
    pub const HOST: &str = "host";
    pub const GROUP: &str = "group";
    pub const IDENTITY: &str = "identity";
    pub const KEY: &str = "key";
    pub const PORT_FORWARD: &str = "pfrule";
    pub const SNIPPET: &str = "snippet";
    pub const SNIPPET_PACKAGE: &str = "package";
    pub const KNOWN_HOST: &str = "knownhost";
    pub const ALL: &[&str] = &[
        HOST,
        GROUP,
        IDENTITY,
        KEY,
        PORT_FORWARD,
        SNIPPET,
        SNIPPET_PACKAGE,
        KNOWN_HOST,
    ];
}

/// How new accounts may be created on a server.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum SignupMode {
    Open,
    Invite,
    Closed,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct ServerInfo {
    pub name: String,
    pub version: String,
    pub api_version: u32,
    pub signup: SignupMode,
    /// What this server can do beyond sync, e.g. [`FEATURE_SHARE`]. Servers
    /// from before 1.1 send nothing here.
    #[serde(default)]
    pub features: Vec<String>,
}

/// The server relays console sharing.
pub const FEATURE_SHARE: &str = "share";

/// The server also serves the page that shows a shared session in any browser (`/join`).
pub const FEATURE_SHARE_WEB: &str = "share-web";

/// The server version that ships with this app (what "Update server" puts on
/// the host). A test in the server keeps it equal to the server's own version.
pub const CURRENT_SERVER_VERSION: &str = "1.4.0";

/// The page of a shared session for browsers, and what it needs. The server serves it, and so does
/// the app itself while it shares a session without any server. The page decrypts in the browser
/// (the key is the part of the link after the `#`, which no server ever sees).
pub mod web {
    /// One file of the page.
    pub struct Asset {
        pub content_type: &'static str,
        pub body: &'static [u8],
    }

    const HTML: &str = "text/html; charset=utf-8";
    const JS: &str = "application/javascript; charset=utf-8";
    const CSS: &str = "text/css; charset=utf-8";

    /// The file for a request path (`/join` and what it loads), or `None`.
    pub fn asset(path: &str) -> Option<Asset> {
        let (content_type, body): (&'static str, &'static [u8]) = match path.trim_end_matches('/') {
            "/join" => (HTML, include_bytes!("../web/join.html")),
            "/join/viewer.js" => (JS, include_bytes!("../web/viewer.js")),
            "/join/share-core.js" => (JS, include_bytes!("../web/share-core.js")),
            "/join/xterm.js" => (JS, include_bytes!("../web/xterm.js")),
            "/join/viewer.css" => (CSS, include_bytes!("../web/viewer.css")),
            "/join/xterm.css" => (CSS, include_bytes!("../web/xterm.css")),
            _ => return None,
        };
        Some(Asset { content_type, body })
    }

    /// Sent with every file: nothing is cached or leaked, and the page can only load its own files
    /// and talk to the address it came from.
    pub const SECURITY_HEADERS: &[(&str, &str)] = &[
        ("cache-control", "no-store"),
        ("x-content-type-options", "nosniff"),
        ("referrer-policy", "no-referrer"),
        ("x-frame-options", "DENY"),
        (
            "content-security-policy",
            "default-src 'none'; script-src 'self'; style-src 'self' 'unsafe-inline'; connect-src 'self'; img-src 'self' data:; base-uri 'none'; form-action 'none'; frame-ancestors 'none'",
        ),
    ];

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn the_page_and_its_files_are_there() {
            for p in ["/join", "/join/", "/join/viewer.js", "/join/share-core.js", "/join/xterm.js", "/join/viewer.css", "/join/xterm.css"] {
                let a = asset(p).unwrap_or_else(|| panic!("{p}"));
                assert!(!a.body.is_empty(), "{p}");
            }
            assert!(asset("/join/other.js").is_none());
            assert!(asset("/").is_none());
            let page = String::from_utf8(asset("/join").unwrap().body.to_vec()).unwrap();
            assert!(page.contains("/join/viewer.js") && !page.contains("<script>"), "no inline script: the policy forbids it");
        }
    }
}

/// Password-stretching parameters. The client derives its keys with these;
/// the server only stores them so other devices can derive the same keys.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct KdfParams {
    /// Always "argon2id" for now.
    pub algorithm: String,
    /// Base64 (standard, padded) random salt.
    pub salt: String,
    pub memory_kib: u32,
    pub iterations: u32,
    pub parallelism: u32,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct PreloginRequest {
    pub email: String,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct PreloginResponse {
    pub kdf: KdfParams,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct RegisterRequest {
    pub email: String,
    /// Base64 of the 32-byte authentication key derived from the password.
    /// It proves knowledge of the password but cannot decrypt anything.
    pub auth_key: String,
    pub kdf: KdfParams,
    /// The random vault key, encrypted with the password-derived key.
    pub wrapped_vault_key: String,
    #[serde(default)]
    pub invite_code: Option<String>,
    pub device_name: String,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct LoginRequest {
    pub email: String,
    pub auth_key: String,
    pub device_name: String,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct LoginResponse {
    pub token: String,
    pub user_id: String,
    pub email: String,
    pub wrapped_vault_key: String,
    pub kdf: KdfParams,
}

/// One item as stored on the server.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct SyncItem {
    pub id: String,
    pub kind: String,
    /// Server revision of the last change (monotonic per account).
    pub rev: u64,
    /// Client-side modification time (ms since the Unix epoch).
    pub modified_at: i64,
    pub deleted: bool,
    /// Base64 ciphertext (nonce || ciphertext || tag); empty for deletions.
    pub data: String,
}

/// One change pushed by a client.
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct SyncChange {
    pub id: String,
    pub kind: String,
    /// The server revision the client last saw for this item (0 = new).
    pub base_rev: u64,
    pub modified_at: i64,
    pub deleted: bool,
    pub data: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct SyncRequest {
    /// Highest server revision the client already has.
    pub since: u64,
    pub changes: Vec<SyncChange>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
pub struct SyncResponse {
    /// The account's revision after this request.
    pub rev: u64,
    /// Every item changed after `since`, including the pushed ones with their
    /// new revisions.
    pub items: Vec<SyncItem>,
    /// Ids of pushed changes the server rejected because a newer version
    /// already existed (the newer version is in `items`).
    pub conflicts: Vec<String>,
    pub server_time: i64,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct WaitResponse {
    pub rev: u64,
    pub changed: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct DeviceInfo {
    pub id: String,
    pub name: String,
    pub created_at: i64,
    pub last_seen: i64,
    pub current: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct AccountInfo {
    pub user_id: String,
    pub email: String,
    pub created_at: i64,
    pub item_count: u64,
    pub rev: u64,
    pub devices: Vec<DeviceInfo>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct ChangePasswordRequest {
    pub current_auth_key: String,
    pub new_auth_key: String,
    pub new_kdf: KdfParams,
    pub new_wrapped_vault_key: String,
    #[serde(default)]
    pub revoke_other_devices: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct DeleteAccountRequest {
    pub auth_key: String,
}

/// Description of the newest release the server offers.
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct UpdateManifest {
    pub version: String,
    /// Absolute URL, or a path relative to the server.
    pub url: String,
    /// Lower-case hex SHA-256 of the installer.
    pub sha256: String,
    pub size: u64,
    #[serde(default)]
    pub notes: String,
    /// Optional base64 Ed25519 signature over the ASCII `sha256` string.
    #[serde(default)]
    pub signature: Option<String>,
    #[serde(default)]
    pub published_at: i64,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct ApiError {
    pub error: String,
    pub message: String,
}
