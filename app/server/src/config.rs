//! Server settings, read from environment variables (docker compose passes
//! them through `.env`).

use std::net::SocketAddr;
use std::path::PathBuf;

use shellport_proto::SignupMode;

#[derive(Clone, Debug)]
pub struct Config {
    /// Address to listen on (`SHELLPORT_BIND`, default 0.0.0.0:8080).
    pub bind: SocketAddr,
    /// Where the database and the server secret live (`SHELLPORT_DATA_DIR`).
    pub data_dir: PathBuf,
    /// Folder with installers offered as updates (`SHELLPORT_RELEASES_DIR`).
    pub releases_dir: PathBuf,
    /// open / invite / closed (`SHELLPORT_SIGNUP`).
    pub signup: SignupMode,
    /// Invite code needed when signup is `invite` (`SHELLPORT_INVITE_CODE`).
    pub invite_code: Option<String>,
    /// Shown to clients (`SHELLPORT_SERVER_NAME`).
    pub server_name: String,
    /// Token for the admin endpoints; admin API is off when empty
    /// (`SHELLPORT_ADMIN_TOKEN`).
    pub admin_token: Option<String>,
    /// Trust X-Forwarded-For from a reverse proxy (`SHELLPORT_TRUST_PROXY`).
    pub trust_proxy: bool,
    /// Largest single encrypted item in bytes (`SHELLPORT_MAX_ITEM_KB`).
    pub max_item_bytes: usize,
    /// Most items per account (`SHELLPORT_MAX_ITEMS`).
    pub max_items: u64,
    /// When set, every request must carry it in `x-shellport-key`, or the
    /// server answers a bare 404 (`SHELLPORT_ACCESS_KEY`, at least 24 characters).
    pub access_key: Option<String>,
}

fn env(name: &str) -> Option<String> {
    std::env::var(name).ok().map(|v| v.trim().to_string()).filter(|v| !v.is_empty())
}

impl Config {
    pub fn from_env() -> anyhow::Result<Config> {
        let bind = env("SHELLPORT_BIND").unwrap_or_else(|| "0.0.0.0:8080".into());
        let bind: SocketAddr = bind
            .parse()
            .map_err(|e| anyhow::anyhow!("SHELLPORT_BIND '{bind}' is not an address: {e}"))?;
        let data_dir = PathBuf::from(env("SHELLPORT_DATA_DIR").unwrap_or_else(|| "./data".into()));
        let releases_dir =
            PathBuf::from(env("SHELLPORT_RELEASES_DIR").unwrap_or_else(|| "./releases".into()));
        let invite_code = env("SHELLPORT_INVITE_CODE");
        let signup = match env("SHELLPORT_SIGNUP").as_deref().map(str::to_ascii_lowercase) {
            Some(ref s) if s == "closed" => SignupMode::Closed,
            Some(ref s) if s == "invite" => SignupMode::Invite,
            Some(ref s) if s == "open" => SignupMode::Open,
            Some(other) => anyhow::bail!("SHELLPORT_SIGNUP must be open, invite or closed (got '{other}')"),
            None => {
                if invite_code.is_some() {
                    SignupMode::Invite
                } else {
                    SignupMode::Open
                }
            }
        };
        if signup == SignupMode::Invite && invite_code.is_none() {
            anyhow::bail!("SHELLPORT_SIGNUP=invite needs SHELLPORT_INVITE_CODE");
        }
        let admin_token = env("SHELLPORT_ADMIN_TOKEN");
        if admin_token.as_deref().is_some_and(|t| t.len() < 24) {
            anyhow::bail!(
                "SHELLPORT_ADMIN_TOKEN is too short: it protects the admin functions and must have at least 24 characters (make one with: openssl rand -hex 24)"
            );
        }
        let access_key = env("SHELLPORT_ACCESS_KEY");
        if access_key.as_deref().is_some_and(|k| k.len() < 24) {
            anyhow::bail!("SHELLPORT_ACCESS_KEY is too short: use at least 24 characters (make one with: openssl rand -hex 24)");
        }
        let max_item_kb: usize = env("SHELLPORT_MAX_ITEM_KB")
            .and_then(|v| v.parse().ok())
            .unwrap_or(1024);
        let max_items: u64 = env("SHELLPORT_MAX_ITEMS")
            .and_then(|v| v.parse().ok())
            .unwrap_or(100_000);
        Ok(Config {
            bind,
            data_dir,
            releases_dir,
            signup,
            invite_code,
            server_name: env("SHELLPORT_SERVER_NAME").unwrap_or_else(|| "Shellport Sync".into()),
            admin_token,
            trust_proxy: matches!(
                env("SHELLPORT_TRUST_PROXY").as_deref(),
                Some("1") | Some("true") | Some("yes")
            ),
            max_item_bytes: max_item_kb * 1024,
            max_items,
            access_key,
        })
    }
}
