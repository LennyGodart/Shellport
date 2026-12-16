//! SFTP sessions: listing, folders, rename/delete and file transfers with
//! progress (folders are transferred recursively).

use std::path::{Path, PathBuf};
use std::sync::Arc;

use russh_sftp::client::SftpSession;
use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use super::{connect, ConnectPlan, Event, UiBridge};

#[derive(Clone, Debug)]
pub struct RemoteEntry {
    pub name: String,
    pub is_dir: bool,
    pub size: u64,
    pub modified: Option<i64>,
}

pub enum SftpCmd {
    List(String),
    Mkdir(String),
    Remove { path: String, is_dir: bool },
    Rename { from: String, to: String },
    /// `cancel` stops it at once (also while it waits for its turn).
    Upload { id: u64, local: PathBuf, remote_dir: String, cancel: CancellationToken },
    Download { id: u64, remote: String, is_dir: bool, local_dir: PathBuf, cancel: CancellationToken },
    /// A copy on the host (SFTP cannot copy: `cp -a` over the same SSH
    /// connection), into `to_dir` under a name not taken there yet
    /// (`copy_word` makes "name (copy)").
    /// Afterwards the folder `refresh` is listed (the one on screen).
    Copy { from: String, to_dir: String, copy_word: String, refresh: String },
    Close,
}

pub enum SftpEvent {
    Status { session: u64, message: String },
    Connected { session: u64, home: String },
    Listing { session: u64, path: String, entries: Vec<RemoteEntry> },
    Error { session: u64, message: String },
    Progress { session: u64, id: u64, done: u64, total: u64, name: String },
    TransferDone { session: u64, id: u64, error: Option<String> },
    Closed { session: u64, reason: String },
}

impl SftpEvent {
    /// The SFTP session the event belongs to.
    pub fn session(&self) -> u64 {
        match self {
            SftpEvent::Status { session, .. }
            | SftpEvent::Connected { session, .. }
            | SftpEvent::Listing { session, .. }
            | SftpEvent::Error { session, .. }
            | SftpEvent::Progress { session, .. }
            | SftpEvent::TransferDone { session, .. }
            | SftpEvent::Closed { session, .. } => *session,
        }
    }
}

pub fn join_remote(dir: &str, name: &str) -> String {
    if dir.ends_with('/') {
        format!("{dir}{name}")
    } else {
        format!("{dir}/{name}")
    }
}

pub fn parent_remote(path: &str) -> String {
    let trimmed = path.trim_end_matches('/');
    match trimmed.rfind('/') {
        Some(0) => "/".into(),
        Some(i) => trimmed[..i].to_string(),
        None => "/".into(),
    }
}

/// Starts an SFTP session; commands go through the returned sender.
pub fn start(rt: &tokio::runtime::Handle, session: u64, plan: ConnectPlan, bridge: UiBridge) -> mpsc::UnboundedSender<SftpCmd> {
    let (tx, mut rx) = mpsc::unbounded_channel::<SftpCmd>();
    rt.spawn(async move {
        let send = |e: SftpEvent| bridge.send(Event::Sftp(e));
        let b2 = bridge.clone();
        let progress: super::Progress = Arc::new(move |m: String| {
            b2.send(Event::Sftp(SftpEvent::Status { session, message: m }));
        });
        let conn = match connect(&plan, &bridge, progress).await {
            Ok(c) => c,
            Err(e) => {
                send(SftpEvent::Closed { session, reason: e.0 });
                return;
            }
        };
        let sftp = async {
            let ch = conn.handle.channel_open_session().await.map_err(|e| e.to_string())?;
            ch.request_subsystem(true, "sftp").await.map_err(|e| e.to_string())?;
            SftpSession::new(ch.into_stream()).await.map_err(|e| e.to_string())
        }
        .await;
        let sftp = match sftp {
            Ok(s) => Arc::new(s),
            Err(e) => {
                send(SftpEvent::Closed { session, reason: format!("SFTP is not available: {e}") });
                conn.close().await;
                return;
            }
        };
        // the start folder is where the server puts us (usually the home
        // folder); some servers refuse to name it, then "/" is used
        let home = match tokio::time::timeout(LIST_TIMEOUT, sftp.canonicalize(".")).await {
            Ok(Ok(h)) if !h.trim().is_empty() => h,
            other => {
                crate::paths::log(&format!("sftp: start folder unknown ({other:?}), using /"));
                "/".into()
            }
        };
        send(SftpEvent::Connected { session, home: home.clone() });
        list(&sftp, session, &home, &bridge).await;

        while let Some(cmd) = rx.recv().await {
            match cmd {
                SftpCmd::Close => break,
                SftpCmd::List(p) => list(&sftp, session, &p, &bridge).await,
                SftpCmd::Mkdir(p) => {
                    if let Err(e) = sftp.create_dir(p.clone()).await {
                        send(SftpEvent::Error { session, message: format!("Cannot create {p}: {e}") });
                    }
                    list(&sftp, session, &parent_remote(&p), &bridge).await;
                }
                SftpCmd::Remove { path, is_dir } => {
                    let r = if is_dir {
                        remove_tree(&sftp, &path).await
                    } else {
                        sftp.remove_file(path.clone()).await.map_err(|e| e.to_string())
                    };
                    if let Err(e) = r {
                        send(SftpEvent::Error { session, message: format!("Cannot delete {path}: {e}") });
                    }
                    list(&sftp, session, &parent_remote(&path), &bridge).await;
                }
                SftpCmd::Rename { from, to } => {
                    if let Err(e) = sftp.rename(from.clone(), to.clone()).await {
                        send(SftpEvent::Error { session, message: format!("Cannot rename {from}: {e}") });
                    }
                    list(&sftp, session, &parent_remote(&to), &bridge).await;
                }
                SftpCmd::Upload { id, local, remote_dir, cancel } => {
                    let r = if cancel.is_cancelled() {
                        Err(CANCELLED.to_string())
                    } else {
                        let total = local_size(&local);
                        let mut done = 0u64;
                        upload(&sftp, session, id, &local, &remote_dir, total, &mut done, &bridge, &cancel).await
                    };
                    let error = if cancel.is_cancelled() { Some(CANCELLED.to_string()) } else { r.err() };
                    send(SftpEvent::TransferDone { session, id, error });
                    list(&sftp, session, &remote_dir, &bridge).await;
                }
                SftpCmd::Copy { from, to_dir, copy_word, refresh } => {
                    let name = from.trim_end_matches('/').rsplit('/').next().unwrap_or_default().to_string();
                    let to = free_remote_name(&sftp, &to_dir, &name, &copy_word).await;
                    let command = format!("cp -a -- {} {}", shell_quote(&from), shell_quote(&to));
                    if let Err(e) = conn.exec_status(&command, std::time::Duration::from_secs(1800)).await {
                        send(SftpEvent::Error { session, message: format!("Cannot copy {from}: {e}") });
                    }
                    list(&sftp, session, &refresh, &bridge).await;
                }
                SftpCmd::Download { id, remote, is_dir, local_dir, cancel } => {
                    let r = match unless_cancelled(&cancel, async { Ok(remote_size(&sftp, &remote, is_dir).await) }).await {
                        Ok(total) => {
                            let mut done = 0u64;
                            download(&sftp, session, id, &remote, is_dir, &local_dir, total, &mut done, &bridge, &cancel).await
                        }
                        Err(e) => Err(e),
                    };
                    // stopped: said so, whatever error stopping it caused
                    let error = if cancel.is_cancelled() { Some(CANCELLED.to_string()) } else { r.err() };
                    send(SftpEvent::TransferDone { session, id, error });
                }
            }
        }
        let _ = sftp.close().await;
        conn.close().await;
        send(SftpEvent::Closed { session, reason: "Disconnected".into() });
    });
    tx
}

/// Longest wait for one folder listing before it is reported as failed.
const LIST_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

async fn list(sftp: &SftpSession, session: u64, path: &str, bridge: &UiBridge) {
    let result = match tokio::time::timeout(LIST_TIMEOUT, sftp.read_dir(path.to_string())).await {
        Ok(r) => r.map_err(|e| e.to_string()),
        Err(_) => Err(format!("the server did not answer within {} s", LIST_TIMEOUT.as_secs())),
    };
    match result {
        Ok(rd) => {
            let mut entries: Vec<RemoteEntry> = rd
                .filter(|e| e.file_name() != "." && e.file_name() != "..")
                .map(|e| {
                    let m = e.metadata();
                    let ft = e.file_type();
                    RemoteEntry {
                        name: e.file_name(),
                        is_dir: ft.is_dir(),
                        size: m.size.unwrap_or(0),
                        modified: m.mtime.map(|t| t as i64 * 1000),
                    }
                })
                .collect();
            entries.sort_by(|a, b| b.is_dir.cmp(&a.is_dir).then(a.name.to_lowercase().cmp(&b.name.to_lowercase())));
            bridge.send(Event::Sftp(SftpEvent::Listing { session, path: path.to_string(), entries }));
        }
        Err(e) => {
            crate::paths::log(&format!("sftp: listing {path} failed: {e}"));
            bridge.send(Event::Sftp(SftpEvent::Error {
                session,
                message: format!("Cannot open {path}: {e}"),
            }))
        }
    }
}

fn local_size(p: &Path) -> u64 {
    if p.is_dir() {
        std::fs::read_dir(p)
            .map(|rd| rd.flatten().map(|e| local_size(&e.path())).sum())
            .unwrap_or(0)
    } else {
        std::fs::metadata(p).map(|m| m.len()).unwrap_or(0)
    }
}

async fn remote_size(sftp: &SftpSession, path: &str, is_dir: bool) -> u64 {
    if !is_dir {
        return sftp.metadata(path.to_string()).await.ok().and_then(|m| m.size).unwrap_or(0);
    }
    let mut total = 0u64;
    let mut stack = vec![path.to_string()];
    let mut visited = 0;
    while let Some(dir) = stack.pop() {
        visited += 1;
        if visited > 10_000 {
            break;
        }
        if let Ok(rd) = sftp.read_dir(dir.clone()).await {
            for e in rd {
                let name = e.file_name();
                if name == "." || name == ".." {
                    continue;
                }
                if e.file_type().is_dir() {
                    stack.push(join_remote(&dir, &name));
                } else {
                    total += e.metadata().size.unwrap_or(0);
                }
            }
        }
    }
    total
}

/// Bytes asked for per request: a whole SFTP packet (servers may answer
/// with less). Uploads keep several requests in flight on their own.
const CHUNK: usize = 256 * 1024;
/// Files at least this large are downloaded in parts at the same time: one
/// read request at a time would wait a round trip for every block.
const PARALLEL_FROM: u64 = 2 * 1024 * 1024;
/// How many parts, each through its own handle on the server.
const PARTS: u64 = 4;

/// The error of a transfer that was stopped (it is shown as stopped, not
/// as failed).
pub const CANCELLED: &str = "cancelled";

/// Waits for `f`, or gives up at once when the transfer is cancelled.
async fn unless_cancelled<T>(cancel: &CancellationToken, f: impl std::future::Future<Output = Result<T, String>>) -> Result<T, String> {
    tokio::select! {
        biased;
        _ = cancel.cancelled() => Err(CANCELLED.to_string()),
        r = f => r,
    }
}

#[allow(clippy::too_many_arguments)]
fn upload<'a>(
    sftp: &'a SftpSession,
    session: u64,
    id: u64,
    local: &'a Path,
    remote_dir: &'a str,
    total: u64,
    done: &'a mut u64,
    bridge: &'a UiBridge,
    cancel: &'a CancellationToken,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<(), String>> + Send + 'a>> {
    Box::pin(async move {
        let name = local
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .ok_or_else(|| "invalid file".to_string())?;
        let target = join_remote(remote_dir, &name);
        if local.is_dir() {
            let _ = sftp.create_dir(target.clone()).await;
            let mut children: Vec<PathBuf> = std::fs::read_dir(local)
                .map_err(|e| e.to_string())?
                .flatten()
                .map(|e| e.path())
                .collect();
            children.sort();
            for c in children {
                if cancel.is_cancelled() {
                    return Err(CANCELLED.to_string());
                }
                upload(sftp, session, id, &c, &target, total, done, bridge, cancel).await?;
            }
            return Ok(());
        }
        let mut src = tokio::fs::File::open(local).await.map_err(|e| e.to_string())?;
        // written under a temporary name and put in place when it is complete, so an upload that
        // breaks off never leaves half a file (or a destroyed old one) under the real name
        let part = format!("{target}.shellport-part");
        let mut dst = unless_cancelled(cancel, async { sftp.create(part.clone()).await.map_err(|e| e.to_string()) }).await?;
        let mut buf = vec![0u8; CHUNK];
        let mut last = std::time::Instant::now();
        let result = async {
            loop {
                let n = src.read(&mut buf).await.map_err(|e| e.to_string())?;
                if n == 0 {
                    break;
                }
                unless_cancelled(cancel, async { dst.write_all(&buf[..n]).await.map_err(|e| e.to_string()) }).await?;
                *done += n as u64;
                if last.elapsed().as_millis() > 150 {
                    last = std::time::Instant::now();
                    bridge.send(Event::Sftp(SftpEvent::Progress { session, id, done: *done, total, name: name.clone() }));
                }
            }
            unless_cancelled(cancel, async { dst.shutdown().await.map_err(|e| e.to_string()) }).await
        }
        .await;
        drop(dst);
        if let Err(e) = result {
            // a half-written file on the host is of no use
            let _ = sftp.remove_file(part).await;
            return Err(e);
        }
        if sftp.rename(part.clone(), target.clone()).await.is_err() {
            // a server that does not replace an existing file by renaming: the old one goes first
            let _ = sftp.remove_file(target.clone()).await;
            if let Err(e) = sftp.rename(part.clone(), target.clone()).await {
                let _ = sftp.remove_file(part.clone()).await;
                return Err(format!("Cannot put {name} in place: {e}"));
            }
        }
        bridge.send(Event::Sftp(SftpEvent::Progress { session, id, done: *done, total, name }));
        Ok(())
    })
}

#[allow(clippy::too_many_arguments)]
fn download<'a>(
    sftp: &'a SftpSession,
    session: u64,
    id: u64,
    remote: &'a str,
    is_dir: bool,
    local_dir: &'a Path,
    total: u64,
    done: &'a mut u64,
    bridge: &'a UiBridge,
    cancel: &'a CancellationToken,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<(), String>> + Send + 'a>> {
    Box::pin(async move {
        let name = remote.trim_end_matches('/').rsplit('/').next().unwrap_or("download").to_string();
        let name = sanitize_local_name(&name);
        let target = local_dir.join(&name);
        if !is_dir {
            let progress = Progress { bridge, session, id, total, name: &name, cancel };
            return download_file(sftp, remote, &target, done, &progress).await.map_err(|e| format!("{name}: {e}"));
        }
        tokio::fs::create_dir_all(&target).await.map_err(|e| format!("{name}: {e}"))?;
        let rd = sftp.read_dir(remote.to_string()).await.map_err(|e| format!("{name}: {e}"))?;
        let children: Vec<(String, bool, bool)> = rd
            .filter(|e| e.file_name() != "." && e.file_name() != "..")
            .map(|e| (join_remote(remote, &e.file_name()), e.file_type().is_dir(), e.file_type().is_symlink()))
            .collect();
        // one file that cannot be read does not stop the others
        let mut failed: Vec<String> = Vec::new();
        for (child, child_dir, link) in children {
            if cancel.is_cancelled() {
                return Err(CANCELLED.to_string());
            }
            let child_dir = if link {
                // a link: what it points to counts; folders behind links are
                // left out (they can lead round in circles), and so are
                // links that point nowhere
                match sftp.metadata(child.clone()).await {
                    Ok(m) if !m.file_type().is_dir() => false,
                    Ok(_) => {
                        crate::paths::log(&format!("sftp: {child} links to a folder, left out of the download"));
                        continue;
                    }
                    Err(e) => {
                        crate::paths::log(&format!("sftp: {child} links nowhere ({e}), left out of the download"));
                        continue;
                    }
                }
            } else {
                child_dir
            };
            if let Err(e) = download(sftp, session, id, &child, child_dir, &target, total, done, bridge, cancel).await {
                failed.push(e);
            }
        }
        match failed.as_slice() {
            [] => Ok(()),
            [one] => Err(one.clone()),
            [first, rest @ ..] => Err(format!("{} items could not be downloaded, the first: {first}", rest.len() + 1)),
        }
    })
}

/// One file: into a part file next to where it goes, which takes the
/// file's name only once it is complete (an interrupted download leaves
/// nothing that looks whole), with the server's modification time.
async fn download_file(sftp: &SftpSession, remote: &str, target: &Path, done: &mut u64, progress: &Progress<'_>) -> Result<(), String> {
    let meta = sftp.metadata(remote.to_string()).await.ok();
    let part = part_path(target);
    let result = async {
        match meta.as_ref().and_then(|m| m.size).filter(|s| *s >= PARALLEL_FROM) {
            Some(size) => {
                download_in_parts(sftp, remote, &part, size, *done, progress).await?;
                *done += size;
            }
            None => {
                let mut src = unless_cancelled(progress.cancel, async { sftp.open(remote.to_string()).await.map_err(|e| e.to_string()) }).await?;
                let mut dst = tokio::fs::File::create(&part).await.map_err(|e| e.to_string())?;
                let mut buf = vec![0u8; CHUNK];
                let mut last = std::time::Instant::now();
                loop {
                    let n = unless_cancelled(progress.cancel, async { src.read(&mut buf).await.map_err(|e| e.to_string()) }).await?;
                    if n == 0 {
                        break;
                    }
                    dst.write_all(&buf[..n]).await.map_err(|e| e.to_string())?;
                    *done += n as u64;
                    if last.elapsed().as_millis() > 150 {
                        last = std::time::Instant::now();
                        progress.report(*done);
                    }
                }
                dst.flush().await.map_err(|e| e.to_string())?;
            }
        }
        tokio::fs::rename(&part, target).await.map_err(|e| e.to_string())
    }
    .await;
    if result.is_err() {
        let _ = tokio::fs::remove_file(&part).await;
        return result;
    }
    if let Some(mtime) = meta.and_then(|m| m.mtime) {
        set_modified(target, mtime);
    }
    progress.report(*done);
    Ok(())
}

/// Where a file is downloaded to until it is complete: a hidden file next
/// to it.
fn part_path(target: &Path) -> PathBuf {
    let name = target.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    target.with_file_name(format!(".{name}.shellport-part"))
}

/// Gives a downloaded file the modification time it has on the server.
fn set_modified(path: &Path, unix_secs: u32) {
    let at = std::time::UNIX_EPOCH + std::time::Duration::from_secs(u64::from(unix_secs));
    if let Ok(f) = std::fs::OpenOptions::new().write(true).open(path) {
        let _ = f.set_modified(at);
    }
}

/// Where a transfer reports its progress, and what stops it.
struct Progress<'a> {
    bridge: &'a UiBridge,
    session: u64,
    id: u64,
    total: u64,
    name: &'a str,
    cancel: &'a CancellationToken,
}

impl Progress<'_> {
    fn report(&self, done: u64) {
        self.bridge.send(Event::Sftp(SftpEvent::Progress { session: self.session, id: self.id, done, total: self.total, name: self.name.to_string() }));
    }
}

/// Downloads one large file in `PARTS` parts at the same time, each with
/// its own handle and its own place in the local file.
async fn download_in_parts(
    sftp: &SftpSession,
    remote: &str,
    target: &Path,
    size: u64,
    done_before: u64,
    progress: &Progress<'_>,
) -> Result<(), String> {
    let file = tokio::fs::File::create(target).await.map_err(|e| e.to_string())?;
    file.set_len(size).await.map_err(|e| e.to_string())?;
    drop(file);
    let part = size.div_ceil(PARTS);
    let fetched = std::sync::atomic::AtomicU64::new(0);
    let last_report = std::sync::Mutex::new(std::time::Instant::now());
    let fetch = |k: u64| {
        let (fetched, last_report) = (&fetched, &last_report);
        async move {
            let (start, end) = (k * part, ((k + 1) * part).min(size));
            if start >= end {
                return Ok(());
            }
            let mut src = unless_cancelled(progress.cancel, async { sftp.open(remote.to_string()).await.map_err(|e| e.to_string()) }).await?;
            src.seek(std::io::SeekFrom::Start(start)).await.map_err(|e| e.to_string())?;
            let mut dst = tokio::fs::OpenOptions::new().write(true).open(target).await.map_err(|e| e.to_string())?;
            dst.seek(std::io::SeekFrom::Start(start)).await.map_err(|e| e.to_string())?;
            let mut buf = vec![0u8; CHUNK];
            let mut pos = start;
            while pos < end {
                let want = usize::try_from(end - pos).unwrap_or(CHUNK).min(CHUNK);
                let n = unless_cancelled(progress.cancel, async { src.read(&mut buf[..want]).await.map_err(|e| e.to_string()) }).await?;
                if n == 0 {
                    return Err(format!("{} got shorter while it was downloaded", progress.name));
                }
                dst.write_all(&buf[..n]).await.map_err(|e| e.to_string())?;
                pos += n as u64;
                let now = fetched.fetch_add(n as u64, std::sync::atomic::Ordering::Relaxed) + n as u64;
                let mut last = last_report.lock().unwrap_or_else(|e| e.into_inner());
                if last.elapsed().as_millis() > 150 {
                    *last = std::time::Instant::now();
                    progress.bridge.send(Event::Sftp(SftpEvent::Progress {
                        session: progress.session,
                        id: progress.id,
                        done: done_before + now,
                        total: progress.total,
                        name: progress.name.to_string(),
                    }));
                }
            }
            dst.flush().await.map_err(|e| e.to_string())
        }
    };
    let (a, b, c, d) = tokio::join!(fetch(0), fetch(1), fetch(2), fetch(3));
    a.and(b).and(c).and(d)
}

/// A name in `dir` on the host that is not taken: `name`, else
/// "name (copy)", "name (copy 2)" … (before the extension of a file).
async fn free_remote_name(sftp: &SftpSession, dir: &str, name: &str, copy_word: &str) -> String {
    for n in 0..1000 {
        let candidate = copy_name(name, copy_word, n);
        let path = join_remote(dir, &candidate);
        if sftp.metadata(path.clone()).await.is_err() {
            return path;
        }
    }
    join_remote(dir, &copy_name(name, copy_word, 1000))
}

/// The `n`-th name for a copy: 0 the name itself, 1 "name (copy)", then
/// "name (copy 2)" …, kept before a file's extension ("a (copy).txt").
pub fn copy_name(name: &str, copy_word: &str, n: usize) -> String {
    if n == 0 {
        return name.to_string();
    }
    let tag = if n == 1 { format!(" ({copy_word})") } else { format!(" ({copy_word} {n})") };
    match name.rfind('.').filter(|&i| i > 0) {
        Some(i) => format!("{}{tag}{}", &name[..i], &name[i..]),
        None => format!("{name}{tag}"),
    }
}

/// A word for a POSIX shell, in single quotes.
fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

/// Keeps remote names from escaping the chosen download folder. A single leading dot stays
/// (`.bashrc`); dots and spaces at the end, and runs of dots at the start, go.
pub fn sanitize_local_name(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| if matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') || c.is_control() { '_' } else { c })
        .collect();
    let body = cleaned.trim_end_matches(['.', ' ']).trim_start_matches(' ');
    let cleaned = if body.starts_with('.') && !body.starts_with("..") { body.to_string() } else { body.trim_start_matches('.').to_string() };
    if cleaned.is_empty() {
        "download".into()
    } else {
        cleaned
    }
}

fn remove_tree<'a>(
    sftp: &'a SftpSession,
    path: &'a str,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<(), String>> + Send + 'a>> {
    Box::pin(async move {
        let rd = sftp.read_dir(path.to_string()).await.map_err(|e| e.to_string())?;
        let children: Vec<(String, bool)> = rd
            .filter(|e| e.file_name() != "." && e.file_name() != "..")
            .map(|e| (join_remote(path, &e.file_name()), e.file_type().is_dir() && !e.file_type().is_symlink()))
            .collect();
        for (child, is_dir) in children {
            if is_dir {
                remove_tree(sftp, &child).await?;
            } else {
                sftp.remove_file(child).await.map_err(|e| e.to_string())?;
            }
        }
        sftp.remove_dir(path.to_string()).await.map_err(|e| e.to_string())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copies_are_named_before_the_extension() {
        assert_eq!(copy_name("a.txt", "copy", 0), "a.txt");
        assert_eq!(copy_name("a.txt", "copy", 1), "a (copy).txt");
        assert_eq!(copy_name("a.tar.gz", "Kopie", 2), "a.tar (Kopie 2).gz");
        assert_eq!(copy_name(".bashrc", "copy", 1), ".bashrc (copy)", "a leading dot is not an extension");
        assert_eq!(copy_name("folder", "copy", 1), "folder (copy)");
        assert_eq!(shell_quote("it's here"), "'it'\\''s here'");
    }

    #[test]
    fn remote_paths() {
        assert_eq!(join_remote("/home/a", "b"), "/home/a/b");
        assert_eq!(join_remote("/", "b"), "/b");
        assert_eq!(parent_remote("/home/a/b"), "/home/a");
        assert_eq!(parent_remote("/home"), "/");
        assert_eq!(parent_remote("/"), "/");
    }

    #[test]
    fn local_names() {
        assert_eq!(sanitize_local_name("../evil"), "_evil");
        assert_eq!(sanitize_local_name("a:b"), "a_b");
        assert_eq!(sanitize_local_name(".."), "download");
    }
}
