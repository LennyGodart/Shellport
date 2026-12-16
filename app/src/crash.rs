//! Crash reports. The window has no console, so a panic would vanish
//! without a trace: it is written to `crash-report.txt` in the data folder
//! (message, place, thread, version and backtrace), and the next start
//! points to it once.

use std::io::Write;
use std::path::PathBuf;

fn report_file() -> PathBuf {
    crate::paths::data_dir().join("crash-report.txt")
}

fn seen_file() -> PathBuf {
    crate::paths::data_dir().join("crash-report-seen.txt")
}

/// Writes every panic into the report file, then lets the default hook
/// print it as before (for a console, if there is one).
pub fn install() {
    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let thread = std::thread::current().name().unwrap_or("unnamed").to_string();
        let text = report_text(&info.to_string(), &thread, &std::backtrace::Backtrace::force_capture().to_string());
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(report_file()) {
            let _ = f.write_all(text.as_bytes());
        }
        default(info);
    }));
}

/// One report: what happened, where, and the backtrace.
fn report_text(panic: &str, thread: &str, backtrace: &str) -> String {
    format!(
        "Shellport {} stopped unexpectedly at {}\nThread: {thread}\n{panic}\n\nBacktrace:\n{backtrace}\n\n",
        env!("CARGO_PKG_VERSION"),
        chrono::Local::now().format("%Y-%m-%d %H:%M:%S"),
    )
}

/// The report the last run left, once: it is moved aside so the next start
/// stays quiet, and its new path is returned to point the person to it.
pub fn take_new_report() -> Option<PathBuf> {
    let file = report_file();
    if !file.exists() {
        return None;
    }
    let seen = seen_file();
    let _ = std::fs::remove_file(&seen);
    std::fs::rename(&file, &seen).ok()?;
    Some(seen)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_report_says_what_where_and_which_version() {
        let text = report_text("panicked at src/app.rs:1:2:\nboom", "sync", "0: shellport::main");
        assert!(text.contains(env!("CARGO_PKG_VERSION")));
        assert!(text.contains("Thread: sync"));
        assert!(text.contains("panicked at src/app.rs:1:2:\nboom"));
        assert!(text.contains("Backtrace:\n0: shellport::main"));
    }
}
