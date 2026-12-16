//! Shellport sync server: accounts, end-to-end encrypted vault sync with
//! long-poll change notifications, and update distribution.

mod api;
mod auth;
mod config;
mod db;
mod guard;
mod share;
mod updates;

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use rand::RngCore;

use crate::api::AppState;
use crate::auth::RateLimiter;
use crate::config::Config;

const USAGE: &str = "Shellport sync server

USAGE:
    shellport-server                 run the server (settings come from environment variables)
    shellport-server healthcheck     exit 0 when the local server answers
    shellport-server admin users     list accounts (needs SHELLPORT_ADMIN_TOKEN)
    shellport-server admin delete <email>
    shellport-server version

ENVIRONMENT:
    SHELLPORT_BIND           listen address (default 0.0.0.0:8080)
    SHELLPORT_DATA_DIR       database folder (default ./data)
    SHELLPORT_RELEASES_DIR   installers offered as updates (default ./releases)
    SHELLPORT_SIGNUP         open | invite | closed
    SHELLPORT_INVITE_CODE    code needed for new accounts when signup is invite
    SHELLPORT_ADMIN_TOKEN    enables the admin API
    SHELLPORT_SERVER_NAME    name shown to clients
    SHELLPORT_TRUST_PROXY    true when running behind a reverse proxy
";

fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("help") | Some("--help") | Some("-h") => {
            print!("{USAGE}");
            Ok(())
        }
        Some("version") | Some("--version") | Some("-V") => {
            println!("shellport-server {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        Some("healthcheck") => healthcheck(),
        Some("admin") => admin(&args[1..]),
        Some(other) if other != "serve" => {
            eprint!("unknown command '{other}'\n\n{USAGE}");
            std::process::exit(2);
        }
        _ => serve(),
    }
}

fn local_url(cfg: &Config) -> String {
    let port = cfg.bind.port();
    format!("http://127.0.0.1:{port}")
}

fn healthcheck() -> anyhow::Result<()> {
    let cfg = Config::from_env()?;
    let resp = ureq::get(&format!("{}/healthz", local_url(&cfg)))
        .timeout(Duration::from_secs(5))
        .call();
    match resp {
        Ok(r) if r.status() == 200 => Ok(()),
        _ => std::process::exit(1),
    }
}

fn admin(args: &[String]) -> anyhow::Result<()> {
    let cfg = Config::from_env()?;
    let token = cfg
        .admin_token
        .clone()
        .ok_or_else(|| anyhow::anyhow!("set SHELLPORT_ADMIN_TOKEN to use admin commands"))?;
    let base = local_url(&cfg);
    match args.first().map(String::as_str) {
        Some("users") => {
            let users: serde_json::Value = ureq::get(&format!("{base}/api/v1/admin/users"))
                .set("Authorization", &format!("Bearer {token}"))
                .call()?
                .into_json()?;
            let list = users.as_array().cloned().unwrap_or_default();
            println!("{:<40} {:>8} {:>8}  created", "email", "items", "devices");
            for u in list {
                let created = u["created_at"].as_i64().unwrap_or(0) / 1000;
                println!(
                    "{:<40} {:>8} {:>8}  {}",
                    u["email"].as_str().unwrap_or("?"),
                    u["items"].as_u64().unwrap_or(0),
                    u["devices"].as_u64().unwrap_or(0),
                    created
                );
            }
            Ok(())
        }
        Some("delete") => {
            let email = args.get(1).ok_or_else(|| anyhow::anyhow!("usage: admin delete <email>"))?;
            ureq::post(&format!("{base}/api/v1/admin/users/delete"))
                .set("Authorization", &format!("Bearer {token}"))
                .send_json(serde_json::json!({ "email": email }))?;
            println!("deleted {email}");
            Ok(())
        }
        _ => {
            eprint!("{USAGE}");
            std::process::exit(2);
        }
    }
}

fn load_secret(cfg: &Config) -> anyhow::Result<Vec<u8>> {
    let path = cfg.data_dir.join("server.secret");
    if let Ok(s) = std::fs::read_to_string(&path) {
        if let Ok(b) = hex::decode(s.trim()) {
            if b.len() == 32 {
                return Ok(b);
            }
        }
    }
    let mut b = vec![0u8; 32];
    rand::rngs::OsRng.fill_bytes(&mut b);
    std::fs::write(&path, hex::encode(&b))?;
    Ok(b)
}

fn serve() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .init();
    let cfg = Config::from_env()?;
    std::fs::create_dir_all(&cfg.data_dir)?;
    std::fs::create_dir_all(cfg.releases_dir.join("windows-x86_64")).ok();
    match cfg.signup {
        shellport_proto::SignupMode::Open => tracing::warn!(
            "sign-up is OPEN: anyone who can reach this server can create an account. Use SHELLPORT_SIGNUP=invite (or closed) on a public server."
        ),
        shellport_proto::SignupMode::Invite if cfg.invite_code.as_deref().is_some_and(|c| c.len() < 12) => tracing::warn!(
            "the invite code is short; use at least 12 random characters on a public server."
        ),
        _ => {}
    }
    let store = db::Store::open(&cfg.data_dir.join("shellport.redb"))?;
    let secret = load_secret(&cfg)?;
    tracing::info!(
        "Shellport sync server {} listening on {} (signup: {:?})",
        env!("CARGO_PKG_VERSION"),
        cfg.bind,
        cfg.signup
    );
    let state = Arc::new(AppState {
        store: Arc::new(store),
        secret,
        auth_limiter: RateLimiter::new(30, Duration::from_secs(60)),
        login_limiter: RateLimiter::new(10, Duration::from_secs(60)),
        // wrong passwords for one account, from anywhere: 10 per 15 minutes
        fail_limiter: RateLimiter::new(10, Duration::from_secs(15 * 60)),
        global_limiter: RateLimiter::new(600, Duration::from_secs(60)),
        download_limiter: RateLimiter::new(20, Duration::from_secs(60)),
        share_limiter: RateLimiter::new(6000, Duration::from_secs(60)),
        notifier: Default::default(),
        releases: Default::default(),
        shares: Default::default(),
        cfg: cfg.clone(),
    });
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build()?;
    rt.block_on(async move {
        let listener = tokio::net::TcpListener::bind(cfg.bind).await?;
        let app = api::router(state);
        axum::serve(listener, app.into_make_service_with_connect_info::<SocketAddr>())
            .with_graceful_shutdown(shutdown_signal())
            .await?;
        tracing::info!("stopped");
        Ok(())
    })
}

async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let term = async {
        if let Ok(mut s) = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            s.recv().await;
        }
    };
    #[cfg(not(unix))]
    let term = std::future::pending::<()>();
    tokio::select! {
        _ = ctrl_c => {},
        _ = term => {},
    }
}
