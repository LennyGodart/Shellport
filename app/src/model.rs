//! The vault: hosts, groups, keychain, port-forwarding rules, snippets and
//! known hosts.

use serde::{Deserialize, Serialize};
use shellport_proto::kinds;

pub type Id = String;

/// A random version-4 UUID as text.
pub fn new_id() -> Id {
    let bytes: [u8; 16] = rand::random();
    uuid::Builder::from_random_bytes(bytes).into_uuid().to_string()
}

pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

pub const DEFAULT_SSH_PORT: u16 = 22;
pub const DEFAULT_TELNET_PORT: u16 = 23;
pub const DEFAULT_KEEPALIVE_SECS: u32 = 60;
pub const DEFAULT_TIMEOUT_SECS: u32 = 20;
pub const DEFAULT_BIND_ADDRESS: &str = "127.0.0.1";
pub const DEFAULT_TERM_TYPE: &str = "xterm-256color";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum BackspaceMode {
    /// Send DEL (0x7f), what most servers expect.
    #[default]
    Del,
    /// Send Ctrl-H (0x08).
    CtrlH,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct EnvVar {
    pub name: String,
    pub value: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum ProxyKind {
    #[default]
    Http,
    Socks5,
    Socks4,
}

impl ProxyKind {
    pub fn default_port(self) -> u16 {
        match self {
            ProxyKind::Http => 3128,
            ProxyKind::Socks5 | ProxyKind::Socks4 => 1080,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            ProxyKind::Http => "HTTP",
            ProxyKind::Socks5 => "SOCKS5",
            ProxyKind::Socks4 => "SOCKS4",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ProxyConfig {
    pub kind: ProxyKind,
    pub host: String,
    pub port: u16,
    pub username: Option<String>,
    pub password: Option<String>,
}

/// SSH settings. On hosts every `None` falls back to the parent group (and
/// its parents), then to the defaults.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SshConfig {
    pub port: Option<u16>,
    pub username: Option<String>,
    pub password: Option<String>,
    /// A key from the keychain.
    pub key_id: Option<Id>,
    /// A saved identity (username + password and/or key) from the keychain.
    pub identity_id: Option<Id>,
    pub agent_forwarding: Option<bool>,
    pub keepalive_secs: Option<u32>,
    pub timeout_secs: Option<u32>,
    pub strict_host_key: Option<bool>,
    pub env: Vec<EnvVar>,
    pub startup_snippet_id: Option<Id>,
    /// Jump hosts, in order (first hop first). Empty = inherit.
    pub jump_hosts: Vec<Id>,
    pub proxy: Option<ProxyConfig>,
    pub color_scheme: Option<String>,
    pub font_size: Option<f32>,
    /// Start this host's port-forwarding rules with its terminal.
    pub forward_ports_on_connect: Option<bool>,
    pub term_type: Option<String>,
    pub backspace: Option<BackspaceMode>,
}

impl SshConfig {
    /// Fills every unset field of `self` from `parent`.
    pub fn inherit_from(&mut self, parent: &SshConfig) {
        macro_rules! fill {
            ($($f:ident),*) => { $( if self.$f.is_none() { self.$f = parent.$f.clone(); } )* };
        }
        fill!(
            port,
            username,
            password,
            key_id,
            identity_id,
            agent_forwarding,
            keepalive_secs,
            timeout_secs,
            strict_host_key,
            startup_snippet_id,
            proxy,
            color_scheme,
            font_size,
            forward_ports_on_connect,
            term_type,
            backspace
        );
        if self.jump_hosts.is_empty() {
            self.jump_hosts = parent.jump_hosts.clone();
        }
        // environment: child entries override parent entries with the same name
        for v in &parent.env {
            if !self.env.iter().any(|e| e.name == v.name) {
                self.env.push(v.clone());
            }
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TelnetConfig {
    pub port: Option<u16>,
    pub username: Option<String>,
    pub password: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Host {
    pub label: String,
    pub address: String,
    pub group_id: Option<Id>,
    pub tags: Vec<String>,
    /// Operating system detected after connecting ("ubuntu", "debian", ...).
    pub os: String,
    pub ssh_enabled: bool,
    pub ssh: SshConfig,
    /// Some = Telnet is offered for this host too.
    pub telnet: Option<TelnetConfig>,
    pub notes: String,
    pub last_used: i64,
    /// Its place in its list when hosts are sorted by hand (dragged on the
    /// hosts page); None: after the placed ones. Synced like the rest.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub position: Option<f64>,
}

impl Default for Host {
    fn default() -> Self {
        Host {
            label: String::new(),
            address: String::new(),
            group_id: None,
            tags: Vec::new(),
            os: String::new(),
            ssh_enabled: true,
            ssh: SshConfig::default(),
            telnet: None,
            notes: String::new(),
            last_used: 0,
            position: None,
        }
    }
}

impl Host {
    pub fn display_label(&self) -> &str {
        if self.label.trim().is_empty() {
            &self.address
        } else {
            &self.label
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Group {
    pub label: String,
    pub parent_id: Option<Id>,
    /// Defaults inherited by the hosts (and sub-groups) of this group.
    pub ssh: SshConfig,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Identity {
    pub label: String,
    pub username: String,
    pub password: Option<String>,
    pub key_id: Option<Id>,
}

impl Identity {
    pub fn display_label(&self) -> &str {
        if self.label.trim().is_empty() {
            &self.username
        } else {
            &self.label
        }
    }
    pub fn auth_summary(&self) -> &'static str {
        match (self.password.as_deref().map(|p| !p.is_empty()).unwrap_or(false), self.key_id.is_some()) {
            (true, true) => "Password and key",
            (true, false) => "Password",
            (false, true) => "Key",
            (false, false) => "No credentials",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SshKey {
    pub label: String,
    /// OpenSSH or PEM private key text.
    pub private_key: String,
    pub passphrase: Option<String>,
    /// OpenSSH public key line.
    pub public_key: String,
    /// Optional OpenSSH certificate line for this key.
    pub certificate: Option<String>,
    /// e.g. "ED25519", "RSA 4096", "ECDSA P-256".
    pub key_type: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum PfKind {
    /// Local port -> through host -> destination (ssh -L).
    #[default]
    Local,
    /// Port on the host -> through this device -> destination (ssh -R).
    Remote,
    /// SOCKS proxy on a local port through the host (ssh -D).
    Dynamic,
}

impl PfKind {
    pub fn label(self) -> &'static str {
        match self {
            PfKind::Local => "Local",
            PfKind::Remote => "Remote",
            PfKind::Dynamic => "Dynamic",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PortForward {
    pub label: String,
    pub kind: PfKind,
    pub host_id: Option<Id>,
    /// Local rules: local listen address. Remote rules: listen address on the host.
    pub bind_address: String,
    /// Local rules: local port. Remote rules: port on the host. Dynamic: SOCKS port.
    pub local_port: u16,
    /// Where the connection goes (unused for dynamic rules).
    pub dest_host: String,
    pub dest_port: u16,
    /// Start automatically when the app starts.
    pub auto_start: bool,
}

impl Default for PortForward {
    fn default() -> Self {
        PortForward {
            label: String::new(),
            kind: PfKind::Local,
            host_id: None,
            bind_address: DEFAULT_BIND_ADDRESS.into(),
            local_port: 0,
            dest_host: String::new(),
            dest_port: 0,
            auto_start: false,
        }
    }
}

impl PortForward {
    /// A rule needs a host and ports; non-dynamic rules also a destination.
    pub fn is_valid(&self) -> bool {
        if self.host_id.is_none() || self.local_port == 0 {
            return false;
        }
        match self.kind {
            PfKind::Dynamic => true,
            _ => !self.dest_host.trim().is_empty() && self.dest_port != 0,
        }
    }

    /// Human description, e.g. "Local 8080 → web → 10.0.0.5:80".
    pub fn describe(&self, host_label: &str) -> String {
        match self.kind {
            PfKind::Local => format!(
                "Local {} → {} → {}:{}",
                self.local_port, host_label, self.dest_host, self.dest_port
            ),
            PfKind::Remote => format!(
                "Port {} on {} → this device → {}:{}",
                self.local_port, host_label, self.dest_host, self.dest_port
            ),
            PfKind::Dynamic => format!("SOCKS proxy on port {} via {}", self.local_port, host_label),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Snippet {
    pub label: String,
    pub script: String,
    pub package_id: Option<Id>,
    /// Hosts last chosen for "run on hosts".
    pub run_on: Vec<Id>,
}

impl Snippet {
    pub fn display_label(&self) -> String {
        if !self.label.trim().is_empty() {
            return self.label.clone();
        }
        self.script
            .lines()
            .find(|l| !l.trim().is_empty())
            .unwrap_or("")
            .to_string()
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SnippetPackage {
    pub label: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct KnownHost {
    /// "address" for port 22, otherwise "[address]:port" (OpenSSH style).
    pub hostnames: String,
    /// "<type> <base64>" public key.
    pub key: String,
    pub comment: String,
    pub added_at: i64,
    /// `@cert-authority`: the key signs the host certificates of the hosts
    /// the names match; it is no host key itself.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub cert_authority: bool,
}

/// A certificate authority from what was pasted: its public key ("type
/// base64 [comment]", a .pub file) or a whole `@cert-authority` line of a
/// known_hosts file. `hosts` is used when the line names none. Returns the
/// entry, or what is wrong.
pub fn cert_authority_from(hosts: &str, pasted: &str) -> Result<KnownHost, String> {
    let pasted = pasted.trim();
    let (hosts, key_text) = match pasted.strip_prefix("@cert-authority") {
        Some(rest) => {
            let rest = rest.trim_start();
            let (names, key) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
            let names = if hosts.trim().is_empty() { names } else { hosts.trim() };
            (names.to_string(), key.trim().to_string())
        }
        None => (hosts.trim().to_string(), pasted.to_string()),
    };
    if hosts.is_empty() {
        return Err("Name the hosts it signs for, such as *.example.org.".into());
    }
    if hosts.contains(char::is_whitespace) {
        return Err("Separate several host names with commas, without spaces.".into());
    }
    let key = russh::keys::PublicKey::from_openssh(&key_text).map_err(|_| "This is not a public key (it starts with ssh-ed25519, ecdsa-sha2-… or ssh-rsa).".to_string())?;
    Ok(KnownHost {
        hostnames: hosts,
        key: crate::keys::public_key_line(&key),
        comment: key.comment().to_string(),
        added_at: now_ms(),
        cert_authority: true,
    })
}

/// `*` (any text) and `?` (one character) in an OpenSSH host pattern.
fn glob(pattern: &[char], text: &[char]) -> bool {
    let (mut p, mut t) = (0, 0);
    // where the last `*` was, and how much of the text it took so far
    let mut star: Option<(usize, usize)> = None;
    while t < text.len() {
        if p < pattern.len() && (pattern[p] == '?' || pattern[p] == text[t]) {
            p += 1;
            t += 1;
        } else if p < pattern.len() && pattern[p] == '*' {
            star = Some((p, t));
            p += 1;
        } else if let Some((sp, st)) = star {
            p = sp + 1;
            t = st + 1;
            star = Some((sp, st + 1));
        } else {
            return false;
        }
    }
    pattern[p..].iter().all(|c| *c == '*')
}

impl KnownHost {
    pub fn host_pattern(address: &str, port: u16) -> String {
        if port == DEFAULT_SSH_PORT {
            address.to_string()
        } else {
            format!("[{address}]:{port}")
        }
    }

    /// Whether the names cover this address and port, read the way OpenSSH
    /// reads them: patterns separated by commas, with `*` and `?`; one that
    /// starts with `!` rules a host out.
    pub fn matches(&self, address: &str, port: u16) -> bool {
        let wanted: Vec<char> = Self::host_pattern(address, port).to_lowercase().chars().collect();
        let mut found = false;
        for name in self.hostnames.split(',').map(str::trim).filter(|n| !n.is_empty()) {
            let (negated, name) = match name.strip_prefix('!') {
                Some(rest) => (true, rest),
                None => (false, name),
            };
            let pattern: Vec<char> = name.to_lowercase().chars().collect();
            if glob(&pattern, &wanted) {
                if negated {
                    return false;
                }
                found = true;
            }
        }
        found
    }

    /// Whether one of the names is this address and port itself (not a
    /// pattern that covers it).
    pub fn names_exactly(&self, address: &str, port: u16) -> bool {
        let wanted = Self::host_pattern(address, port);
        self.hostnames.split(',').map(str::trim).any(|h| h.eq_ignore_ascii_case(&wanted))
    }

    /// A saved key of this host (not an authority).
    pub fn is_key_of(&self, address: &str, port: u16) -> bool {
        !self.cert_authority && self.matches(address, port)
    }

    /// An authority trusted to sign this host's certificate.
    pub fn signs_for(&self, address: &str, port: u16) -> bool {
        self.cert_authority && self.matches(address, port)
    }

    pub fn key_type(&self) -> &str {
        self.key.split_whitespace().next().unwrap_or("")
    }
}

/// Everything that can live in the vault.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "data")]
pub enum ItemData {
    #[serde(rename = "host")]
    Host(Host),
    #[serde(rename = "group")]
    Group(Group),
    #[serde(rename = "identity")]
    Identity(Identity),
    #[serde(rename = "key")]
    Key(SshKey),
    #[serde(rename = "pfrule")]
    PortForward(PortForward),
    #[serde(rename = "snippet")]
    Snippet(Snippet),
    #[serde(rename = "package")]
    Package(SnippetPackage),
    #[serde(rename = "knownhost")]
    KnownHost(KnownHost),
}

impl ItemData {
    pub fn kind(&self) -> &'static str {
        match self {
            ItemData::Host(_) => kinds::HOST,
            ItemData::Group(_) => kinds::GROUP,
            ItemData::Identity(_) => kinds::IDENTITY,
            ItemData::Key(_) => kinds::KEY,
            ItemData::PortForward(_) => kinds::PORT_FORWARD,
            ItemData::Snippet(_) => kinds::SNIPPET,
            ItemData::Package(_) => kinds::SNIPPET_PACKAGE,
            ItemData::KnownHost(_) => kinds::KNOWN_HOST,
        }
    }

    /// Items holding credentials (synced only when the account allows it).
    pub fn is_secret_kind(&self) -> bool {
        matches!(self, ItemData::Identity(_) | ItemData::Key(_))
    }

    /// Removes passwords that live inside hosts and groups.
    pub fn strip_inline_secrets(&mut self) {
        fn strip(c: &mut SshConfig) {
            c.password = None;
            if let Some(p) = c.proxy.as_mut() {
                p.password = None;
            }
        }
        match self {
            ItemData::Host(h) => {
                strip(&mut h.ssh);
                if let Some(t) = h.telnet.as_mut() {
                    t.password = None;
                }
            }
            ItemData::Group(g) => strip(&mut g.ssh),
            _ => {}
        }
    }

    /// Copies inline passwords from `local` where `self` has none.
    pub fn keep_inline_secrets_from(&mut self, local: &ItemData) {
        fn keep(dst: &mut SshConfig, src: &SshConfig) {
            if dst.password.is_none() {
                dst.password = src.password.clone();
            }
            if let (Some(d), Some(s)) = (dst.proxy.as_mut(), src.proxy.as_ref()) {
                if d.password.is_none() {
                    d.password = s.password.clone();
                }
            }
        }
        match (self, local) {
            (ItemData::Host(d), ItemData::Host(s)) => {
                keep(&mut d.ssh, &s.ssh);
                if let (Some(dt), Some(st)) = (d.telnet.as_mut(), s.telnet.as_ref()) {
                    if dt.password.is_none() {
                        dt.password = st.password.clone();
                    }
                }
            }
            (ItemData::Group(d), ItemData::Group(s)) => keep(&mut d.ssh, &s.ssh),
            _ => {}
        }
    }
}

/// One vault entry with its sync bookkeeping.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Item {
    pub id: Id,
    pub data: ItemData,
    /// Last local modification (ms since epoch).
    pub modified_at: i64,
    /// Server revision this copy is based on (0 = never synced).
    #[serde(default)]
    pub server_rev: u64,
    /// Changed locally since the last successful sync.
    #[serde(default)]
    pub dirty: bool,
    /// Deleted locally; kept until the deletion reached the server.
    #[serde(default)]
    pub deleted: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inheritance_prefers_child() {
        let mut child = SshConfig {
            username: Some("root".into()),
            env: vec![EnvVar { name: "A".into(), value: "child".into() }],
            ..Default::default()
        };
        let parent = SshConfig {
            username: Some("admin".into()),
            port: Some(2222),
            jump_hosts: vec!["bastion".into()],
            env: vec![
                EnvVar { name: "A".into(), value: "parent".into() },
                EnvVar { name: "B".into(), value: "x".into() },
            ],
            ..Default::default()
        };
        child.inherit_from(&parent);
        assert_eq!(child.username.as_deref(), Some("root"));
        assert_eq!(child.port, Some(2222));
        assert_eq!(child.jump_hosts, vec!["bastion".to_string()]);
        assert_eq!(child.env.len(), 2);
        assert_eq!(child.env[0].value, "child");
    }

    #[test]
    fn known_host_patterns() {
        assert_eq!(KnownHost::host_pattern("example.org", 22), "example.org");
        assert_eq!(KnownHost::host_pattern("example.org", 2222), "[example.org]:2222");
        let k = KnownHost {
            hostnames: "[example.org]:2222,other".into(),
            key: "ssh-ed25519 AAAA".into(),
            ..Default::default()
        };
        assert!(k.matches("example.org", 2222));
        assert!(!k.matches("example.org", 22));
        assert_eq!(k.key_type(), "ssh-ed25519");
        assert!(k.is_key_of("other", 22) && !k.signs_for("other", 22));
    }

    #[test]
    fn a_pasted_authority() {
        let key = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIOMqqnkVzrm0SdG6UOoqKLsabgH5C9okWi0dh2l9GKJl";
        // the key (a .pub file) and the hosts from the field
        let ca = cert_authority_from(" *.corp.example ", &format!("{key} corp-ca
")).unwrap();
        assert!(ca.cert_authority);
        assert_eq!((ca.hostnames.as_str(), ca.key.as_str(), ca.comment.as_str()), ("*.corp.example", key, "corp-ca"));
        // a whole known_hosts line brings its hosts along
        let line = cert_authority_from("", &format!("@cert-authority *.lab,10.0.0.* {key}")).unwrap();
        assert_eq!(line.hostnames, "*.lab,10.0.0.*");
        assert!(line.signs_for("10.0.0.4", 22));
        // what is missing or wrong
        assert!(cert_authority_from("", key).is_err());
        assert!(cert_authority_from("a b", key).is_err());
        assert!(cert_authority_from("*.lab", "not a key").is_err());
    }

    #[test]
    fn known_host_wildcards_like_openssh() {
        let ca = KnownHost { hostnames: "*.example.org,!secret.example.org,[10.0.0.?]:*".into(), cert_authority: true, ..Default::default() };
        assert!(ca.matches("web.example.org", 22));
        assert!(ca.matches("WEB.Example.org", 22));
        assert!(ca.matches("a.b.example.org", 22));
        assert!(!ca.matches("example.org", 22));
        assert!(!ca.matches("secret.example.org", 22), "ruled out with !");
        // another port is another name: "[host]:port"
        assert!(!ca.matches("web.example.org", 2222));
        assert!(ca.matches("10.0.0.7", 2222));
        assert!(!ca.matches("10.0.0.17", 2222));
        assert!(ca.signs_for("web.example.org", 22) && !ca.is_key_of("web.example.org", 22));
        // a pattern is not the host itself
        assert!(!ca.names_exactly("web.example.org", 22));
        let star = KnownHost { hostnames: "*".into(), ..Default::default() };
        assert!(star.matches("anything", 22) && star.matches("x", 2222));
    }

    #[test]
    fn rule_validity() {
        let mut r = PortForward { host_id: Some("h".into()), local_port: 8080, ..Default::default() };
        assert!(!r.is_valid());
        r.dest_host = "localhost".into();
        r.dest_port = 80;
        assert!(r.is_valid());
        let d = PortForward { kind: PfKind::Dynamic, host_id: Some("h".into()), local_port: 1080, ..Default::default() };
        assert!(d.is_valid());
        assert_eq!(r.describe("web"), "Local 8080 → web → localhost:80");
    }

    #[test]
    fn item_json_is_tagged() {
        let d = ItemData::Snippet(Snippet { label: "x".into(), ..Default::default() });
        let j = serde_json::to_string(&d).unwrap();
        assert!(j.contains("\"kind\":\"snippet\""));
        let back: ItemData = serde_json::from_str(&j).unwrap();
        assert_eq!(back, d);
    }
}
