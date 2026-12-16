//! Importing from OpenSSH files (~/.ssh/config, ~/.ssh/known_hosts).

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ConfigEntry {
    pub alias: String,
    pub hostname: Option<String>,
    pub user: Option<String>,
    pub port: Option<u16>,
    pub identity_file: Option<String>,
    pub proxy_jump: Option<Vec<String>>,
}

/// Reads `Host` blocks; wildcard patterns are skipped.
pub fn parse_ssh_config(text: &str) -> Vec<ConfigEntry> {
    let mut out: Vec<ConfigEntry> = Vec::new();
    let mut current: Vec<ConfigEntry> = Vec::new();
    let flush = |current: &mut Vec<ConfigEntry>, out: &mut Vec<ConfigEntry>| {
        out.append(current);
    };
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (key, value) = match line.split_once(|c: char| c.is_whitespace() || c == '=') {
            Some((k, v)) => (k.trim().to_lowercase(), v.trim().trim_start_matches('=').trim().trim_matches('"').to_string()),
            None => continue,
        };
        match key.as_str() {
            "host" => {
                flush(&mut current, &mut out);
                for alias in value.split_whitespace() {
                    if alias.contains('*') || alias.contains('?') || alias.starts_with('!') {
                        continue;
                    }
                    current.push(ConfigEntry { alias: alias.to_string(), ..Default::default() });
                }
            }
            "match" => flush(&mut current, &mut out),
            "hostname" => current.iter_mut().for_each(|e| e.hostname = Some(value.clone())),
            "user" => current.iter_mut().for_each(|e| e.user = Some(value.clone())),
            "port" => {
                let p = value.parse().ok();
                current.iter_mut().for_each(|e| e.port = p);
            }
            "identityfile" => current.iter_mut().for_each(|e| {
                if e.identity_file.is_none() {
                    e.identity_file = Some(value.clone());
                }
            }),
            "proxyjump" => {
                if value.eq_ignore_ascii_case("none") {
                    continue;
                }
                let hops: Vec<String> = value
                    .split(',')
                    .map(|h| {
                        let h = h.trim();
                        let h = h.rsplit_once('@').map(|(_, x)| x).unwrap_or(h);
                        h.split(':').next().unwrap_or(h).to_string()
                    })
                    .filter(|h| !h.is_empty())
                    .collect();
                current.iter_mut().for_each(|e| e.proxy_jump = Some(hops.clone()));
            }
            _ => {}
        }
    }
    flush(&mut current, &mut out);
    out
}

pub fn expand_home(p: &str) -> std::path::PathBuf {
    if let Some(rest) = p.strip_prefix("~/").or_else(|| p.strip_prefix("~\\")) {
        if let Some(home) = dirs::home_dir() {
            return home.join(rest);
        }
    }
    std::path::PathBuf::from(p)
}

/// One line of a known_hosts file.
#[derive(Debug, PartialEq)]
pub struct KnownHostLine {
    pub hosts: String,
    /// "keytype base64"
    pub key: String,
    pub comment: String,
    /// `@cert-authority`: a key that signs host certificates.
    pub cert_authority: bool,
}

/// "[@cert-authority] hostnames keytype base64 [comment]" lines. Hashed
/// names and `@revoked` lines are skipped.
pub fn parse_known_hosts(text: &str) -> Vec<KnownHostLine> {
    let mut out = Vec::new();
    for line in text.lines() {
        let mut line = line.trim();
        let mut cert_authority = false;
        if let Some(rest) = line.strip_prefix("@cert-authority") {
            if !rest.starts_with(char::is_whitespace) {
                continue;
            }
            line = rest.trim_start();
            cert_authority = true;
        }
        if line.is_empty() || line.starts_with('#') || line.starts_with('|') || line.starts_with('@') {
            continue;
        }
        let mut parts = line.split_whitespace();
        let (Some(hosts), Some(kt), Some(key)) = (parts.next(), parts.next(), parts.next()) else { continue };
        let comment = parts.collect::<Vec<_>>().join(" ");
        out.push(KnownHostLine { hosts: hosts.to_string(), key: format!("{kt} {key}"), comment, cert_authority });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_blocks() {
        let cfg = "Host *\n  ServerAliveInterval 30\n\nHost bastion\n  HostName 203.0.113.5\n  User ops\n  Port 2222\n\nHost db app\n  HostName 10.0.0.%h\n  ProxyJump ops@bastion:2222\n  IdentityFile ~/.ssh/id_ed25519\n";
        let e = parse_ssh_config(cfg);
        assert_eq!(e.len(), 3);
        assert_eq!(e[0].alias, "bastion");
        assert_eq!(e[0].port, Some(2222));
        assert_eq!(e[1].proxy_jump.as_deref(), Some(&["bastion".to_string()][..]));
        assert_eq!(e[2].identity_file.as_deref(), Some("~/.ssh/id_ed25519"));
    }

    #[test]
    fn known_hosts_lines() {
        let k = parse_known_hosts(
            "example.org ssh-ed25519 AAAA comment here\n|1|hash ssh-rsa AAAB\n@cert-authority *.corp.example ssh-ed25519 CAKEY corp CA\n@revoked bad ssh-rsa AAAC\n",
        );
        assert_eq!(k.len(), 2);
        assert!(!k[0].cert_authority);
        assert_eq!(k[1], KnownHostLine { hosts: "*.corp.example".into(), key: "ssh-ed25519 CAKEY".into(), comment: "corp CA".into(), cert_authority: true });
        assert_eq!(k[0].key, "ssh-ed25519 AAAA");
        assert_eq!(k[0].comment, "comment here");
    }
}
