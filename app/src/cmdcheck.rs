//! Whether a shell command only reads: what an agent may still run on a host
//! set to "read only". Deliberately strict: one command or a pipe of known
//! reading programs, no `;`, `&&`, redirection into files, substitutions or
//! subshells. Anything else is refused, not guessed at.

/// Programs that only read, whatever their arguments (within reason).
const READERS: &[&str] = &[
    "cat", "head", "tail", "less", "more", "ls", "ll", "dir", "tree", "stat", "file", "readlink", "realpath", "basename", "dirname", "wc", "sort", "uniq", "cut", "tr", "column", "grep", "egrep", "fgrep", "zgrep", "zcat", "xzcat", "bzcat", "zless", "jq", "yq", "xxd", "hexdump", "od", "strings", "diff", "cmp", "md5sum", "sha1sum", "sha256sum", "sha512sum", "b2sum", "cksum", "base64", "echo", "printf", "true", "false", "test", "[", "which", "whereis", "type", "df", "du", "free", "uptime", "uname", "hostname", "hostnamectl", "whoami", "id", "groups", "w", "who", "last", "lastb", "lastlog", "date", "cal", "ps", "pgrep", "pstree", "vmstat", "iostat", "mpstat", "sar", "pidstat", "lsblk", "blkid", "lscpu", "lsmem", "lsusb", "lspci", "lshw", "lsmod", "lsof", "lsns", "ss", "netstat", "ping", "ping6", "traceroute", "tracepath", "mtr", "dig", "nslookup", "host", "getent", "whois", "arp", "nproc", "arch", "env", "printenv", "locale", "sensors", "vcgencmd", "upsc", "findmnt", "mount", "timedatectl", "loginctl", "networkctl", "resolvectl", "dmesg", "journalctl", "uptime", "nvidia-smi", "free", "dpkg-query", "rpm", "smartctl", "nvme", "zpool", "zfs", "pvs", "vgs", "lvs", "pvdisplay", "vgdisplay", "lvdisplay", "mdadm", "ufw", "iptables", "ip6tables", "nft", "fail2ban-client", "crontab", "ip", "systemctl", "docker", "podman", "kubectl", "apt", "apt-cache", "dpkg", "dnf", "yum", "snap", "flatpak", "git", "ha", "virsh", "qm", "pct", "curl", "wget", "find", "awk", "sed", "timeout", "nice", "xargs",
];

fn words(segment: &str) -> Vec<String> {
    // a plain split that keeps quoted parts together
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    for c in segment.chars() {
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) => cur.push(c),
            None if c == '\'' || c == '"' => quote = Some(c),
            None if c.is_whitespace() => {
                if !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
            }
            None => cur.push(c),
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// The parts of a pipe (a `|` inside quotes is part of the text).
fn split_pipe(c: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    for ch in c.chars() {
        match quote {
            Some(q) if ch == q => {
                quote = None;
                cur.push(ch);
            }
            Some(_) => cur.push(ch),
            None if ch == '\'' || ch == '"' => {
                quote = Some(ch);
                cur.push(ch);
            }
            None if ch == '|' => out.push(std::mem::take(&mut cur)),
            None => cur.push(ch),
        }
    }
    out.push(cur);
    out
}

/// sed only printing lines (`sed -n '1,20p' file`, `sed -n '/x/p'`), never writing.
fn sed_prints_only(w: &[String]) -> bool {
    if !w.iter().any(|a| a == "-n" || a == "--quiet" || a == "--silent") || w.iter().any(|a| a.starts_with("-i") || a.starts_with("--in-place")) {
        return false;
    }
    let Some(script) = w.iter().skip(1).find(|a| !a.starts_with('-')) else { return false };
    let addr = r"(\d+|\$|/[^/]*/)";
    regex::Regex::new(&format!(r"^{addr}(,{addr})?p$")).map(|r| r.is_match(script)).unwrap_or(false)
}

fn has_any(w: &[String], bad: &[&str]) -> bool {
    w.iter().skip(1).any(|a| bad.iter().any(|b| a == b || (b.starts_with("--") && a.starts_with(&format!("{b}=")))))
}

/// Ok when the command only reads; otherwise why not.
pub fn read_only(command: &str) -> Result<(), String> {
    let c = command.trim();
    if c.is_empty() {
        return Err("empty command".into());
    }
    // harmless redirections first, then anything that could write or chain
    let cleaned = c.replace("2>/dev/null", " ").replace("2> /dev/null", " ").replace(">/dev/null", " ").replace("> /dev/null", " ").replace("2>&1", " ");
    for bad in ["\n", "\r", ";", "&", ">", "<", "`", "$(", "${", "||"] {
        if cleaned.contains(bad) {
            return Err(format!("it contains '{}', which a read-only host does not allow", bad.escape_default()));
        }
    }
    for segment in split_pipe(&cleaned) {
        let w = words(&segment);
        let Some(first) = w.first() else { return Err("an empty part in the pipe".into()) };
        let mut w = w.clone();
        // `timeout 10 cmd`, `nice cmd`: look at the command behind
        while matches!(w.first().map(String::as_str), Some("timeout") | Some("nice")) {
            w.remove(0);
            while w.first().is_some_and(|a| a.starts_with('-') || a.chars().next().is_some_and(|ch| ch.is_ascii_digit())) {
                w.remove(0);
            }
        }
        let Some(prog) = w.first().map(|p| p.rsplit('/').next().unwrap_or(p).to_string()) else { return Err(format!("'{first}' alone runs nothing")) };
        if !READERS.contains(&prog.as_str()) {
            return Err(format!("'{prog}' is not on the list of programs that only read"));
        }
        let sub = w.get(1).map(String::as_str).unwrap_or("");
        let ok = match prog.as_str() {
            "systemctl" => sub.is_empty() || ["status", "list-units", "list-unit-files", "list-timers", "list-sockets", "is-active", "is-enabled", "is-failed", "is-system-running", "show", "cat", "--failed", "--version"].contains(&sub) || sub.starts_with("--"),
            "docker" | "podman" => {
                ["ps", "logs", "inspect", "images", "image", "stats", "version", "info", "top", "port", "volume", "network", "compose", "system", "container"].contains(&sub)
                    && !w.iter().any(|a| ["rm", "prune", "create", "run", "exec", "start", "stop", "restart", "kill", "pull", "push", "up", "down", "build", "update", "rename", "connect", "disconnect", "remove", "tag", "load", "import", "cp"].contains(&a.as_str()))
                    && (sub != "stats" || w.iter().any(|a| a == "--no-stream"))
            }
            "kubectl" => ["get", "describe", "logs", "top", "version", "cluster-info", "api-resources"].contains(&sub),
            "apt" => ["list", "policy", "show", "search", "depends", "rdepends"].contains(&sub),
            "apt-cache" => ["policy", "show", "search", "depends", "rdepends", "showpkg", "stats"].contains(&sub),
            "dpkg" => ["-l", "-L", "-s", "-S", "--list", "--listfiles", "--status", "--search", "--get-selections", "--print-architecture"].contains(&sub),
            "rpm" => sub.starts_with("-q"),
            "dnf" | "yum" => ["list", "info", "search", "repolist", "check-update", "history", "updateinfo"].contains(&sub) && !w.iter().any(|a| a == "-y" || a == "install" || a == "remove"),
            "snap" | "flatpak" => ["list", "info", "version"].contains(&sub),
            "git" => ["status", "log", "diff", "show", "branch", "remote", "rev-parse", "describe", "blame", "ls-files", "tag"].contains(&sub) && !w.iter().any(|a| ["-d", "-D", "--delete", "add", "rm", "set-url"].contains(&a.as_str())),
            "ip" => !w.iter().any(|a| ["add", "del", "delete", "set", "flush", "change", "replace", "append", "prepend", "exec"].contains(&a.as_str())),
            "crontab" => w.iter().skip(1).all(|a| a == "-l" || a == "-u" || !a.starts_with('-')) && w.iter().any(|a| a == "-l"),
            "zpool" => ["status", "list", "iostat", "get", "history", "events"].contains(&sub),
            "zfs" => ["list", "get"].contains(&sub),
            "mdadm" => ["--detail", "-D", "--query", "-Q", "--examine", "-E"].contains(&sub),
            "ufw" => sub == "status",
            "iptables" | "ip6tables" => w.iter().skip(1).all(|a| !a.starts_with('-') || ["-L", "-S", "-n", "-v", "-t", "--list", "--line-numbers", "-nL", "-nvL", "-vnL", "-x"].contains(&a.as_str())),
            "nft" => sub == "list" || sub == "-a",
            "fail2ban-client" => sub == "status" || sub == "ping" || sub == "version",
            "smartctl" => !has_any(&w, &["-t", "--test", "-s", "--smart", "-o", "--offlineauto", "-S", "--saveauto", "-X", "--abort", "--set"]),
            "nvme" => ["list", "smart-log", "id-ctrl", "id-ns", "error-log", "list-subsys"].contains(&sub),
            "hostnamectl" | "timedatectl" | "networkctl" | "resolvectl" => sub.is_empty() || ["status", "show", "list", "query", "statistics", "dns", "domain"].contains(&sub),
            "loginctl" => sub.is_empty() || sub.starts_with("list") || sub.starts_with("show") || sub == "session-status" || sub == "user-status",
            "ha" => w.iter().skip(1).any(|a| ["info", "logs", "stats", "list"].contains(&a.as_str())) && !w.iter().any(|a| ["update", "restart", "stop", "start", "rebuild", "reboot", "shutdown", "install", "uninstall"].contains(&a.as_str())),
            "virsh" => ["list", "dominfo", "domstate", "nodeinfo", "net-list", "pool-list", "vol-list", "dumpxml"].contains(&sub),
            "qm" | "pct" => ["list", "status", "config", "pending"].contains(&sub),
            "dmesg" => !has_any(&w, &["-c", "-C", "--clear", "--read-clear", "-n", "--console-level", "-D", "-E"]),
            "journalctl" => !w.iter().any(|a| a.starts_with("--vacuum") || a == "--rotate" || a == "--flush" || a == "--sync" || a == "--relinquish-var" || a == "--setup-keys"),
            "find" => !w.iter().any(|a| ["-delete", "-exec", "-execdir", "-ok", "-okdir", "-fprint", "-fprint0", "-fprintf", "-fls"].contains(&a.as_str())),
            "sed" => sed_prints_only(&w),
            "awk" => !w.iter().any(|a| a.contains("system") || a.contains("print >") || a.contains("printf >") || a.contains('|') || a.contains("getline")),
            "curl" => !has_any(&w, &["-d", "--data", "--data-binary", "--data-raw", "--data-urlencode", "-F", "--form", "-T", "--upload-file", "-o", "--output", "-O", "--remote-name", "-K", "--config", "-X", "--request", "-c", "--cookie-jar", "--json"]),
            "wget" => {
                let to_stdout = w.windows(2).any(|p| (p[0] == "-O" || p[0] == "-qO") && p[1] == "-");
                (to_stdout || w.iter().any(|a| a == "--spider" || a == "-O-" || a == "-qO-")) && !has_any(&w, &["--post-data", "--post-file", "--body-data", "--body-file", "--method"])
            }
            "xargs" => false,
            "env" | "printenv" => false,
            "tail" => !w.iter().any(|a| a == "-f" || a == "-F" || a == "--follow"),
            "ping" | "ping6" => w.iter().any(|a| a == "-c" || a.starts_with("-c")),
            "less" | "more" => false,
            _ => true,
        };
        if !ok {
            return Err(format!("'{}' with these arguments can change something or does not end by itself", w.iter().take(2).cloned().collect::<Vec<_>>().join(" ")));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reading_commands_pass() {
        for c in [
            "df -h",
            "free -m",
            "cat /etc/os-release",
            "docker ps -a",
            "docker logs --tail 50 web 2>&1",
            "systemctl status nginx",
            "systemctl --failed",
            "journalctl -u ssh -n 100 --no-pager",
            "ls -la /var/log | grep syslog | wc -l",
            "apt list --upgradable 2>/dev/null",
            "find /var/log -name '*.gz' -mtime +30",
            "ip -br addr",
            "timeout 5 ping -c 1 192.168.1.1",
            "curl -sI https://example.org",
            "smartctl -a /dev/sda",
            "/usr/bin/uptime",
            "sed -n '1,20p' /etc/hosts",
            "docker stats --no-stream",
        ] {
            assert!(read_only(c).is_ok(), "{c}: {:?}", read_only(c));
        }
    }

    #[test]
    fn changing_commands_are_refused() {
        for c in [
            "rm -rf /tmp/x",
            "echo hi > /etc/motd",
            "ls; reboot",
            "ls && rm x",
            "cat $(which sh)",
            "echo `id`",
            "systemctl restart nginx",
            "docker rm web",
            "docker compose down",
            "docker system prune -f",
            "apt upgrade",
            "find / -name x -delete",
            "find . -exec rm {} +",
            "sed -i s/a/b/ file",
            "ip link set eth0 down",
            "curl -X POST https://x",
            "curl -o /etc/passwd https://x",
            "tail -f /var/log/syslog",
            "ls | xargs rm",
            "sudo ls",
            "bash -c 'ls'",
            "env",
            "crontab -r",
            "iptables -F",
            "smartctl -t long /dev/sda",
            "journalctl --vacuum-time=1d",
            "ping 1.1.1.1",
            "awk 'BEGIN{system(\"id\")}'",
            "",
        ] {
            assert!(read_only(c).is_err(), "{c} should be refused");
        }
    }
}
