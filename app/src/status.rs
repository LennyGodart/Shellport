//! status_overview: the state of many hosts at once, for an AI agent. One
//! read-only shell script per host (sent in a single SSH call, all hosts at
//! the same time) collects system, storage, Docker, services, updates,
//! temperatures, SMART, UPS, network, logs, backups and Home Assistant; the
//! answers are judged with the thresholds below (green, yellow, red), saved
//! as a snapshot and compared with the last run (what changed, when a disk
//! will be full).
//!
//! Nothing on a host is changed. sudo is only used without a password
//! (`sudo -n`, a NOPASSWD rule) and only when the person allowed sudo
//! requests; otherwise such a check says "not checkable (sudo)".

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::agent::{self, Reach, ToolEnv, ToolOutput};
use crate::model::*;
use crate::store::Vault;

pub const ALL_CHECKS: &[&str] = &["system", "storage", "docker", "services", "updates", "temperature", "smart", "ups", "network", "logs", "backup", "ha"];

/// The tag that marks a host that may be switched off (shown as off, not as an error).
pub const MAY_BE_OFF_TAG: &str = "may-be-off";

// ----- what the person (or the agent) set up ------------------------------------------

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Thresholds {
    pub disk_warn: f64,
    pub disk_crit: f64,
    pub temp_warn: f64,
    pub temp_crit: f64,
    pub ups_charge_warn: f64,
    pub ram_warn: f64,
    pub backup_max_age_hours: f64,
    pub cert_warn_days: i64,
    pub image_age_days: i64,
}

impl Default for Thresholds {
    fn default() -> Self {
        Thresholds { disk_warn: 85.0, disk_crit: 95.0, temp_warn: 60.0, temp_crit: 70.0, ups_charge_warn: 90.0, ram_warn: 90.0, backup_max_age_hours: 26.0, cert_warn_days: 14, image_age_days: 180 }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct BackupPath {
    pub name: String,
    pub path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_age_hours: Option<f64>,
}

/// Rules for a host or a group (a host's own rules win over its groups').
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct HostRules {
    /// May be switched off: shown as ⚪ off, not as an error.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub may_be_off: Option<bool>,
    /// Left out of the overview unless asked for by name, group or tag.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub only_on_request: Option<bool>,
    /// Containers that are stopped on purpose.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub ignore_containers: Vec<String>,
    /// systemd services that must be active.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub required_services: Vec<String>,
    /// Failed systemd services that do not matter (unused defaults).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub ignore_services: Vec<String>,
    /// UPS to ask with upsc ("name" or "name@host"), when `upsc -l` finds none.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub ups: Vec<String>,
    /// Web addresses that belong to this host.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub http_urls: Vec<String>,
    /// Folders or files whose newest file shows the last backup.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub backup_paths: Vec<BackupPath>,
    /// "sftp-only" for hosts that offer no shell.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub skip_checks: Vec<String>,
}

impl HostRules {
    /// `over` on top of self: set values win, lists are joined.
    fn merged(&self, over: &HostRules) -> HostRules {
        let join = |a: &Vec<String>, b: &Vec<String>| {
            let mut v = a.clone();
            for x in b {
                if !v.contains(x) {
                    v.push(x.clone());
                }
            }
            v
        };
        let mut backups = self.backup_paths.clone();
        for b in &over.backup_paths {
            if !backups.iter().any(|x| x.path == b.path) {
                backups.push(b.clone());
            }
        }
        HostRules {
            may_be_off: over.may_be_off.or(self.may_be_off),
            only_on_request: over.only_on_request.or(self.only_on_request),
            ignore_containers: join(&self.ignore_containers, &over.ignore_containers),
            required_services: join(&self.required_services, &over.required_services),
            ignore_services: join(&self.ignore_services, &over.ignore_services),
            ups: join(&self.ups, &over.ups),
            http_urls: join(&self.http_urls, &over.http_urls),
            backup_paths: backups,
            profile: over.profile.clone().or_else(|| self.profile.clone()),
            skip_checks: join(&self.skip_checks, &over.skip_checks),
        }
    }

    pub fn validate(&self) -> Result<(), String> {
        let name_ok = |s: &str| !s.is_empty() && s.len() <= 128 && s.chars().all(|c| c.is_ascii_alphanumeric() || "@._:-".contains(c));
        for c in &self.ignore_containers {
            if !crate::docker::valid_container_ref(c) {
                return Err(format!("'{c}' is not a container name."));
            }
        }
        for s in self.required_services.iter().chain(&self.ignore_services) {
            if !name_ok(s.trim_end_matches('*')) {
                return Err(format!("'{s}' is not a service name."));
            }
        }
        for u in &self.ups {
            if !name_ok(u) {
                return Err(format!("'{u}' is not a UPS name (name or name@host)."));
            }
        }
        for u in &self.http_urls {
            valid_url(u)?;
        }
        for b in &self.backup_paths {
            if !b.path.starts_with('/') || b.path.len() > 512 || b.path.chars().any(|c| c.is_control()) {
                return Err(format!("The backup path '{}' must be an absolute path.", b.path));
            }
        }
        if let Some(p) = &self.profile {
            if p != "sftp-only" && p != "auto" {
                return Err("profile can only be \"sftp-only\" or \"auto\".".into());
            }
        }
        for c in &self.skip_checks {
            if !ALL_CHECKS.contains(&c.as_str()) && c != "http" {
                return Err(format!("'{c}' is not a check (known: {}, http).", ALL_CHECKS.join(", ")));
            }
        }
        Ok(())
    }
}

pub fn valid_url(u: &str) -> Result<(), String> {
    if (u.starts_with("https://") || u.starts_with("http://")) && u.len() <= 300 && !u.chars().any(|c| c.is_whitespace() || c.is_control()) {
        Ok(())
    } else {
        Err(format!("'{u}' is not an http(s) address."))
    }
}

/// The overview's setup, kept on this computer (status-config.json).
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct StatusConfig {
    pub thresholds: Thresholds,
    /// By host id.
    pub hosts: BTreeMap<String, HostRules>,
    /// By group id.
    pub groups: BTreeMap<String, HostRules>,
    /// Websites checked with every overview, apart from any host.
    pub http_urls: Vec<String>,
}

fn config_file() -> std::path::PathBuf {
    crate::paths::data_dir().join("status-config.json")
}

impl StatusConfig {
    pub fn load() -> StatusConfig {
        std::fs::read_to_string(config_file()).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
    }

    pub fn save(&self) -> Result<(), String> {
        let text = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        std::fs::write(config_file(), text).map_err(|e| e.to_string())
    }

    /// The rules for a host: its groups from the top down, then its own,
    /// and the may-be-off tag.
    pub fn rules_for(&self, vault: &Vault, host_id: &str, host: &Host) -> HostRules {
        let mut r = HostRules::default();
        for (gid, _) in vault.group_chain(host.group_id.as_deref()).into_iter().rev() {
            if let Some(g) = self.groups.get(&gid) {
                r = r.merged(g);
            }
        }
        if r.may_be_off.is_none() && host.tags.iter().any(|t| t.eq_ignore_ascii_case(MAY_BE_OFF_TAG) || t.eq_ignore_ascii_case("may_be_off")) {
            r.may_be_off = Some(true);
        }
        if let Some(h) = self.hosts.get(host_id) {
            r = r.merged(h);
        }
        r
    }
}

// ----- the script that runs on a host ----------------------------------------------------

fn q(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

const PRELUDE: &str = r#"export LC_ALL=C LANG=C
PATH="$PATH:/usr/local/sbin:/usr/sbin:/sbin:/usr/local/bin"
has() { command -v "$1" >/dev/null 2>&1; }
if has timeout; then t() { timeout "$@"; }; else t() { shift; "$@"; }; fi
U=$(id -u 2>/dev/null)
canroot() { [ "$U" = 0 ] || { [ "$SP_SUDO" = 1 ] && has sudo && sudo -n "$@" >/dev/null 2>&1 </dev/null; }; }
asroot() { if [ "$U" = 0 ]; then echo ""; else echo "sudo -n"; fi; }
echo "@@meta"
echo "uid=$U"
"#;

const SYSTEM: &str = r#"echo "@@system"
echo "hostname=$(hostname 2>/dev/null || cat /etc/hostname 2>/dev/null)"
echo "kernel=$(uname -r 2>/dev/null)"
echo "arch=$(uname -m 2>/dev/null)"
[ -r /etc/os-release ] && echo "os=$(sed -n 's/^PRETTY_NAME=//p' /etc/os-release | tr -d '"')"
[ -r /proc/uptime ] && echo "uptime=$(cut -d' ' -f1 /proc/uptime)"
[ -r /proc/loadavg ] && echo "load=$(cut -d' ' -f1-3 /proc/loadavg)"
echo "cpus=$(nproc 2>/dev/null || grep -c ^processor /proc/cpuinfo 2>/dev/null)"
[ -r /proc/device-tree/model ] && echo "model=$(tr -d '\0' < /proc/device-tree/model)"
[ -f /var/run/reboot-required ] && echo "reboot_required=1"
[ -f /var/run/reboot-required.pkgs ] && echo "reboot_pkgs=$(sort -u /var/run/reboot-required.pkgs | tr '\n' ' ')"
if has needs-restarting; then t 20 needs-restarting -r >/dev/null 2>&1 </dev/null; [ $? = 1 ] && echo "reboot_required=1"; fi
[ -r /proc/meminfo ] && grep -E '^(MemTotal|MemAvailable|MemFree|Buffers|Cached|SwapTotal|SwapFree):' /proc/meminfo | sed 's/^/mem=/'
"#;

const STORAGE: &str = r#"echo "@@storage"
t 10 df -P -k -T 2>/dev/null </dev/null || t 10 df -P -k 2>/dev/null </dev/null
echo "@@inodes"
t 10 df -P -i 2>/dev/null </dev/null
echo "@@readonly"
awk '$4 ~ /(^|,)ro(,|$)/ {print $2}' /proc/mounts 2>/dev/null
"#;

const DOCKER: &str = r#"echo "@@docker"
if has docker; then
  D=""
  if t 10 docker info >/dev/null 2>&1 </dev/null; then D="docker"; elif [ "$U" != 0 ] && [ "$SP_SUDO" = 1 ] && has sudo && t 10 sudo -n docker info >/dev/null 2>&1 </dev/null; then D="sudo -n docker"; fi
  if [ -z "$D" ]; then echo "access=denied"; else
    echo "access=ok"
    t 15 $D ps -a --no-trunc --format '{{.Names}}|{{.State}}|{{.Status}}|{{.Image}}' 2>/dev/null </dev/null | sed 's/^/c|/'
    ids=$(t 10 $D ps -aq 2>/dev/null </dev/null)
    if [ -n "$ids" ]; then
      t 20 $D inspect -f '{{.Name}}|{{.RestartCount}}|{{if .Config.Healthcheck}}hc{{else}}nohc{{end}}|{{.State.StartedAt}}|{{.Image}}|{{.State.ExitCode}}' $ids 2>/dev/null </dev/null | sed 's/^/i|/'
      imgs=$(t 10 $D inspect -f '{{.Image}}' $ids 2>/dev/null </dev/null | sort -u)
      [ -n "$imgs" ] && t 15 $D image inspect -f '{{.Id}}|{{.Created}}' $imgs 2>/dev/null </dev/null | sed 's/^/m|/'
    fi
    echo "dangling_images=$(t 10 $D images -qf dangling=true 2>/dev/null </dev/null | wc -l)"
    echo "dangling_volumes=$(t 10 $D volume ls -qf dangling=true 2>/dev/null </dev/null | wc -l)"
  fi
else echo "access=missing"; fi
"#;

const SERVICES: &str = r#"echo "@@services"
if has systemctl; then
  echo "state=$(t 10 systemctl is-system-running 2>/dev/null </dev/null)"
  t 10 systemctl --failed --no-legend --plain 2>/dev/null </dev/null | sed 's/^/failed=/'
  for s in $SP_REQ; do echo "req=$s $(t 5 systemctl is-active "$s" 2>/dev/null </dev/null)"; done
else echo "systemd=missing"; fi
"#;

const UPDATES: &str = r#"echo "@@updates"
if has apt; then
  L=$(t 25 apt list --upgradable 2>/dev/null </dev/null)
  echo "manager=apt"
  echo "count=$(printf '%s\n' "$L" | grep -c /)"
  echo "security=$(printf '%s\n' "$L" | grep -c -- '-security')"
  [ -d /var/lib/apt/lists ] && echo "lists_age=$(( $(date +%s) - $(stat -c %Y /var/lib/apt/lists 2>/dev/null || date +%s) ))"
elif has dnf; then
  echo "manager=dnf"
  echo "count=$(t 30 dnf -q --cacheonly check-update 2>/dev/null </dev/null | grep -cE '^[^ ]+\.[^ ]+ +[^ ]+ +[^ ]+')"
elif has apk; then
  echo "manager=apk"
  echo "count=$(t 20 apk version -l '<' 2>/dev/null </dev/null | grep -c '<')"
elif has pacman; then
  echo "manager=pacman"
  echo "count=$(t 20 pacman -Qu 2>/dev/null </dev/null | wc -l)"
fi
"#;

const TEMPERATURE: &str = r#"echo "@@temperature"
for z in /sys/class/thermal/thermal_zone*; do [ -r "$z/temp" ] && echo "zone|$(cat "$z/type" 2>/dev/null)|$(cat "$z/temp" 2>/dev/null)"; done
for h in /sys/class/hwmon/hwmon*; do [ -d "$h" ] || continue; n=$(cat "$h/name" 2>/dev/null); for f in "$h"/temp*_input "$h"/device/temp*_input; do [ -r "$f" ] && echo "hwmon|$n|$(cat "$f" 2>/dev/null)"; done; done
if has vcgencmd; then echo "vc|$(vcgencmd measure_temp 2>/dev/null)"; echo "throttled|$(vcgencmd get_throttled 2>/dev/null)"; fi
"#;

const SMART: &str = r#"echo "@@smart"
if has smartctl; then
  SM=""
  if [ "$U" = 0 ]; then SM="smartctl"; elif canroot smartctl --version; then SM="sudo -n smartctl"; fi
  if [ -z "$SM" ]; then echo "access=denied"; else
    echo "access=ok"
    t 15 $SM --scan 2>/dev/null </dev/null | while read -r dev d typ rest; do
      case "$dev" in /dev/*) ;; *) continue ;; esac
      if [ "$d" = "-d" ]; then o="-d $typ"; else o=""; fi
      printf 'json|%s|' "$dev"; t 20 $SM -j -H -A -i $o "$dev" 2>/dev/null </dev/null | tr -d '\n'; echo
    done
  fi
else echo "access=missing"; fi
"#;

const UPS: &str = r#"echo "@@ups"
if has upsc; then
  L=$(t 5 upsc -l 2>/dev/null </dev/null)
  # upsd may listen only on the network address, not on localhost
  if [ -z "$L" ]; then
    for a in $(hostname -I 2>/dev/null | cut -d' ' -f1-2); do
      for n in $(t 5 upsc -l "$a" 2>/dev/null </dev/null); do L="$L $n@$a"; done
    done
  fi
  for u in $L $SP_UPS; do
    echo "ups=$u"
    t 5 upsc "$u" 2>/dev/null </dev/null | grep -E '^(battery\.charge|battery\.runtime|ups\.status|ups\.load|ups\.realpower|ups\.realpower\.nominal|ups\.power|ups\.power\.nominal|ups\.model|device\.model|input\.voltage):'
  done
fi
"#;

const NETWORK: &str = r#"echo "@@network"
gw=$(ip route show default 2>/dev/null | awk '/default/ {print $3; exit}')
[ -z "$gw" ] && gw=$(route -n 2>/dev/null | awk '$1=="0.0.0.0" {print $2; exit}')
echo "gateway=$gw"
if [ -n "$gw" ] && has ping; then r=$(t 5 ping -c1 -W2 "$gw" 2>/dev/null </dev/null); echo "gateway_rc=$?"; echo "gateway_ms=$(printf '%s' "$r" | sed -n 's/.*time[=<]\([0-9.]*\).*/\1/p' | head -n1)"; fi
if has getent; then t 5 getent hosts example.com >/dev/null 2>&1 </dev/null && echo "dns=ok" || echo "dns=fail"; elif has nslookup; then t 5 nslookup example.com >/dev/null 2>&1 </dev/null && echo "dns=ok" || echo "dns=fail"; fi
if has curl; then echo "internet_http=$(t 8 curl -s -o /dev/null -m 6 -w '%{http_code}' https://1.1.1.1/ 2>/dev/null </dev/null)"
elif has wget; then t 8 wget -q -T 6 -O /dev/null http://1.1.1.1/ >/dev/null 2>&1 </dev/null && echo "internet_http=200" || echo "internet_http=000"
elif has ping; then t 5 ping -c1 -W3 1.1.1.1 >/dev/null 2>&1 </dev/null; echo "internet_ping_rc=$?"; fi
"#;

const LOGS: &str = r#"echo "@@logs"
if has journalctl; then
  J="journalctl"
  if [ "$U" != 0 ] && canroot journalctl -n0 -q; then J="sudo -n journalctl"; fi
  echo "limited=$(t 10 $J -n0 2>&1 </dev/null | grep -c 'not seeing messages')"
  echo "errors=$(t 20 $J -p err -S -24h -q --no-pager 2>/dev/null </dev/null | wc -l)"
  t 20 $J -p err -S -24h -q --no-pager -o short 2>/dev/null </dev/null | cut -d' ' -f5- | sed -E 's/\[[0-9]+\]//; s/[0-9]+/N/g' | cut -c1-160 | sort | uniq -c | sort -rn | head -n 3 | sed 's/^ */top=/'

  echo "oom=$(t 20 $J -k -S -24h -q --no-pager 2>/dev/null </dev/null | grep -ciE 'out of memory|oom-kill|killed process')"
  echo "ssh_failed=$(t 20 $J -S -24h -q --no-pager -t sshd -t sshd-session 2>/dev/null </dev/null | grep -cE 'Failed password|Invalid user|authentication failure|Failed publickey')"
else echo "journal=missing"; fi
if has fail2ban-client; then
  F=""
  if [ "$U" = 0 ]; then F="fail2ban-client"; elif canroot fail2ban-client ping; then F="sudo -n fail2ban-client"; fi
  if [ -n "$F" ]; then
    for j in $(t 5 $F status 2>/dev/null </dev/null | sed -n 's/.*Jail list:[[:space:]]*//p' | tr ',' ' '); do
      t 5 $F status "$j" 2>/dev/null </dev/null | sed -n "s/.*Currently banned:[[:space:]]*/f2b_now=$j /p; s/.*Total banned:[[:space:]]*/f2b_total=$j /p"
    done
  else echo "f2b=denied"; fi
fi
"#;

const BACKUP_HEAD: &str = r#"echo "@@backup"
newest() { t 20 find "$1" -maxdepth 3 -type f -exec stat -c %Y {} + 2>/dev/null </dev/null | sort -n | tail -n1; }
if has kopia; then
  if t 15 kopia repository status >/dev/null 2>&1 </dev/null; then echo "kopia=$(t 20 kopia snapshot list --all --json 2>/dev/null </dev/null | grep -o '"endTime": *"[^"]*"' | sed 's/.*"\([^"]*\)"$/\1/' | sort | tail -n1)"; else echo "kopia=not-connected"; fi
fi
"#;

const HA: &str = r#"echo "@@ha"
if has ha; then
  for k in core host os supervisor; do
    r=$(t 15 ha "$k" info --raw-json 2>/dev/null </dev/null)
    if [ -z "$r" ] && [ -r /etc/profile ]; then r=$(. /etc/profile >/dev/null 2>&1; t 15 ha "$k" info --raw-json 2>/dev/null </dev/null); fi
    printf '%s|%s\n' "$k" "$(printf '%s' "$r" | tr -d '\n')"
  done
fi
"#;

/// What goes into the script for one host.
pub struct ProbeOptions {
    pub checks: BTreeSet<String>,
    pub sudo: bool,
    pub required_services: Vec<String>,
    pub backup_paths: Vec<BackupPath>,
    /// UPS names to ask besides those `upsc -l` lists.
    pub ups: Vec<String>,
}

/// The whole script, only with the checks asked for.
pub fn probe_script(o: &ProbeOptions) -> String {
    let mut s = String::new();
    s.push_str(&format!("SP_SUDO={}\n", if o.sudo { 1 } else { 0 }));
    let req: Vec<&str> = o.required_services.iter().map(String::as_str).filter(|n| n.chars().all(|c| c.is_ascii_alphanumeric() || "@._:-".contains(c))).collect();
    s.push_str(&format!("SP_REQ={}\n", q(&req.join(" "))));
    let ups: Vec<&str> = o.ups.iter().map(String::as_str).filter(|n| n.chars().all(|c| c.is_ascii_alphanumeric() || "@._:-".contains(c))).collect();
    s.push_str(&format!("SP_UPS={}\n", q(&ups.join(" "))));
    s.push_str(PRELUDE);
    let on = |c: &str| o.checks.contains(c);
    for (name, part) in [("system", SYSTEM), ("storage", STORAGE), ("docker", DOCKER), ("services", SERVICES), ("updates", UPDATES), ("temperature", TEMPERATURE), ("smart", SMART), ("ups", UPS), ("network", NETWORK), ("logs", LOGS)] {
        if on(name) {
            s.push_str(part);
        }
    }
    if on("backup") {
        s.push_str(BACKUP_HEAD);
        for (i, b) in o.backup_paths.iter().enumerate() {
            s.push_str(&format!("echo \"path|{i}|$(newest {})\"\n", q(&b.path)));
        }
    }
    if on("ha") {
        s.push_str(HA);
    }
    s.push_str("echo \"@@end\"\n");
    s
}

/// The script's output by section.
pub fn sections(out: &str) -> BTreeMap<String, Vec<String>> {
    let mut map: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut cur: Option<String> = None;
    for line in out.lines() {
        if let Some(name) = line.strip_prefix("@@") {
            cur = Some(name.trim().to_string());
            map.entry(name.trim().to_string()).or_default();
        } else if let Some(c) = &cur {
            map.entry(c.clone()).or_default().push(line.to_string());
        }
    }
    map
}

fn kv(lines: &[String]) -> Vec<(&str, &str)> {
    lines.iter().filter_map(|l| l.split_once('=')).map(|(k, v)| (k.trim(), v.trim())).collect()
}

fn first<'a>(pairs: &[(&'a str, &'a str)], key: &str) -> Option<&'a str> {
    pairs.iter().find(|(k, _)| *k == key).map(|(_, v)| *v).filter(|v| !v.is_empty())
}

// ----- what was found --------------------------------------------------------------------

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Disk {
    pub mount: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub fs: String,
    pub size_gb: f64,
    pub used_gb: f64,
    pub used_pct: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub inodes_pct: Option<f64>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Container {
    pub name: String,
    pub state: String,
    pub status: String,
    pub image: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub health: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub has_healthcheck: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub restarts: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i64>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub started_at: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub image_age_days: Option<i64>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct DockerInfo {
    /// "ok", "denied" (no right to use docker) or "missing".
    pub access: String,
    pub containers: Vec<Container>,
    pub dangling_images: u64,
    pub dangling_volumes: u64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Updates {
    pub manager: String,
    pub count: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub security: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lists_age_days: Option<u64>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Temp {
    pub sensor: String,
    /// "cpu", "disk" or "other".
    pub kind: String,
    pub celsius: f64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct SmartDisk {
    pub device: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub model: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub passed: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub temp: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reallocated: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pending: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub used_pct: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub media_errors: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub power_on_hours: Option<u64>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct SmartInfo {
    /// "ok", "denied" (needs sudo) or "missing" (no smartctl).
    pub access: String,
    pub disks: Vec<SmartDisk>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Ups {
    pub name: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub model: String,
    pub status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub charge_pct: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub runtime_min: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub load_pct: Option<f64>,
    /// Power drawn through the UPS, in watts (reported, or load × nominal power).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub power_w: Option<f64>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Net {
    #[serde(skip_serializing_if = "String::is_empty")]
    pub gateway: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gateway_ms: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gateway_ok: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dns_ok: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub internet_ok: Option<bool>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Logs {
    /// The journal only shows this user's own messages (no right to read the system's).
    pub limited: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub errors_24h: Option<u64>,
    /// The most frequent error messages ("count× message", numbers shown as N).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub top_errors: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub oom_kills_24h: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ssh_failed_logins_24h: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fail2ban_banned_now: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fail2ban_banned_total: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fail2ban: Option<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct BackupAge {
    pub name: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub age_hours: Option<f64>,
    pub max_age_hours: f64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct HomeAssistant {
    #[serde(skip_serializing_if = "String::is_empty")]
    pub core: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub core_update: Option<String>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub os: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub os_update: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub supervisor_healthy: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub disk_used_pct: Option<f64>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Metrics {
    #[serde(skip_serializing_if = "String::is_empty")]
    pub hostname: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub os: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub kernel: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub arch: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub model: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub uptime_s: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub load: Option<[f64; 3]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cpus: Option<u32>,
    pub reboot_required: bool,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub reboot_packages: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ram_used_pct: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ram_total_gb: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub swap_used_pct: Option<f64>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub disks: Vec<Disk>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub docker: Option<DockerInfo>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub failed_services: Option<Vec<String>>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub system_state: String,
    /// Required services that are not active, with their state.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub required_inactive: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub updates: Option<Updates>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub temps: Vec<Temp>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pi_throttled: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub smart: Option<SmartInfo>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub ups: Vec<Ups>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub network: Option<Net>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub logs: Option<Logs>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub backups: Vec<BackupAge>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub backup_notes: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub home_assistant: Option<HomeAssistant>,
}

fn num(s: &str) -> Option<f64> {
    s.trim().trim_end_matches('%').parse::<f64>().ok()
}

fn round1(x: f64) -> f64 {
    (x * 10.0).round() / 10.0
}

fn round2(x: f64) -> f64 {
    (x * 100.0).round() / 100.0
}

/// Seconds since 1970 for an ISO date and time ("2026-11-20T03:00:12.5Z",
/// "2026-11-20 03:00:12 +0000 UTC"); time zones other than UTC are ignored.
pub fn parse_iso_secs(s: &str) -> Option<i64> {
    let s = s.trim();
    let y: i64 = s.get(0..4)?.parse().ok()?;
    let mo: i64 = s.get(5..7)?.parse().ok()?;
    let d: i64 = s.get(8..10)?.parse().ok()?;
    let h: i64 = s.get(11..13).and_then(|x| x.parse().ok()).unwrap_or(0);
    let mi: i64 = s.get(14..16).and_then(|x| x.parse().ok()).unwrap_or(0);
    let se: i64 = s.get(17..19).and_then(|x| x.parse().ok()).unwrap_or(0);
    if y < 1971 {
        return None;
    }
    Some(crate::webcheck::days_from_civil(y, mo, d) * 86_400 + h * 3600 + mi * 60 + se)
}

/// File systems that hold no data of their own.
fn pseudo_fs(fs: &str, mount: &str) -> bool {
    let fs = fs.to_ascii_lowercase();
    let pseudo = [
        "tmpfs", "devtmpfs", "overlay", "squashfs", "proc", "sysfs", "efivarfs", "ramfs", "nsfs", "autofs", "devfs", "shm", "fuse.lxcfs", "tracefs", "debugfs", "securityfs", "pstore", "bpf", "configfs", "fusectl", "mqueue", "hugetlbfs", "none", "udev", "zram",
    ];
    pseudo.contains(&fs.as_str()) || fs.starts_with("cgroup") || ["/proc", "/sys", "/dev", "/snap", "/var/lib/docker", "/var/lib/containers", "/var/snap"].iter().any(|p| mount == *p || mount.starts_with(&format!("{p}/")))
}

/// Everything the script printed, read into numbers.
pub fn parse_metrics(sec: &BTreeMap<String, Vec<String>>, backup_paths: &[BackupPath], th: &Thresholds, now: i64) -> Metrics {
    let mut m = Metrics::default();
    if let Some(lines) = sec.get("system") {
        let p = kv(lines);
        m.hostname = first(&p, "hostname").unwrap_or_default().to_string();
        m.kernel = first(&p, "kernel").unwrap_or_default().to_string();
        m.arch = first(&p, "arch").unwrap_or_default().to_string();
        m.os = first(&p, "os").unwrap_or_default().to_string();
        m.model = first(&p, "model").unwrap_or_default().trim_matches('\0').to_string();
        m.uptime_s = first(&p, "uptime").and_then(num).map(|u| u as u64);
        m.load = first(&p, "load").and_then(|l| {
            let v: Vec<f64> = l.split_whitespace().filter_map(num).collect();
            (v.len() == 3).then(|| [v[0], v[1], v[2]])
        });
        m.cpus = first(&p, "cpus").and_then(|c| c.parse().ok());
        m.reboot_required = first(&p, "reboot_required").is_some();
        m.reboot_packages = first(&p, "reboot_pkgs").unwrap_or_default().trim().to_string();
        let mem: BTreeMap<&str, f64> = p
            .iter()
            .filter(|(k, _)| *k == "mem")
            .filter_map(|(_, v)| {
                let (name, rest) = v.split_once(':')?;
                Some((name.trim(), num(rest.split_whitespace().next()?)?))
            })
            .collect();
        if let Some(total) = mem.get("MemTotal").copied().filter(|t| *t > 0.0) {
            let avail = mem.get("MemAvailable").copied().unwrap_or_else(|| mem.get("MemFree").copied().unwrap_or(0.0) + mem.get("Buffers").copied().unwrap_or(0.0) + mem.get("Cached").copied().unwrap_or(0.0));
            m.ram_used_pct = Some(round1((total - avail) / total * 100.0));
            m.ram_total_gb = Some(round1(total / 1024.0 / 1024.0));
        }
        if let (Some(st), Some(sf)) = (mem.get("SwapTotal"), mem.get("SwapFree")) {
            if *st > 0.0 {
                m.swap_used_pct = Some(round1((st - sf) / st * 100.0));
            }
        }
    }
    if let Some(lines) = sec.get("storage") {
        let with_type = lines.first().is_some_and(|h| h.contains("Type"));
        for l in lines.iter().skip(1) {
            let f: Vec<&str> = l.split_whitespace().collect();
            let (fs, rest) = if with_type && f.len() >= 7 { (f[1], &f[2..]) } else if !with_type && f.len() >= 6 { ("", &f[1..]) } else { continue };
            let (size, used, pct) = (num(rest[0]).unwrap_or(0.0), num(rest[1]).unwrap_or(0.0), num(rest[3]));
            let mount = rest[4..].join(" ");
            let source = f[0];
            if size <= 0.0 || pseudo_fs(fs, &mount) || (fs.is_empty() && pseudo_fs(source, &mount)) {
                continue;
            }
            // the same device mounted twice (bind mounts): keep the first
            if m.disks.iter().any(|d| d.mount == mount) {
                continue;
            }
            m.disks.push(Disk { mount, fs: fs.to_string(), size_gb: round2(size / 1024.0 / 1024.0), used_gb: round2(used / 1024.0 / 1024.0), used_pct: pct.unwrap_or(used / size * 100.0).round(), inodes_pct: None });
        }
    }
    // read-only file systems (images, snapshots) are full by design
    if let Some(ro) = sec.get("readonly") {
        let ro: Vec<String> = ro.iter().map(|m| m.trim().replace("\\040", " ")).collect();
        m.disks.retain(|d| !ro.contains(&d.mount));
    }
    if let Some(lines) = sec.get("inodes") {
        for l in lines.iter().skip(1) {
            let f: Vec<&str> = l.split_whitespace().collect();
            if f.len() < 6 {
                continue;
            }
            let mount = f[5..].join(" ");
            if let (Some(d), Some(pct)) = (m.disks.iter_mut().find(|d| d.mount == mount), num(f[4])) {
                if num(f[1]).unwrap_or(0.0) > 0.0 {
                    d.inodes_pct = Some(pct);
                }
            }
        }
    }
    if let Some(lines) = sec.get("docker") {
        let p = kv(lines);
        let mut d = DockerInfo { access: first(&p, "access").unwrap_or("missing").to_string(), ..Default::default() };
        let mut images: BTreeMap<String, i64> = BTreeMap::new();
        for l in lines {
            let f: Vec<&str> = l.split('|').collect();
            match f.first().copied() {
                Some("c") if f.len() >= 5 => {
                    let status = f[3].to_string();
                    let mut state = f[2].to_lowercase();
                    if state.is_empty() {
                        state = status.split_whitespace().next().unwrap_or("").to_lowercase();
                        if state == "up" {
                            state = "running".into();
                        }
                    }
                    let health = ["unhealthy", "healthy", "health: starting"].iter().find(|h| status.contains(*h)).map(|h| h.replace("health: ", ""));
                    let exit_code = status.strip_prefix("Exited (").and_then(|r| r.split(')').next()).and_then(|c| c.parse().ok());
                    d.containers.push(Container { name: f[1].to_string(), state, status, image: f[4..].join("|"), health, exit_code, ..Default::default() });
                }
                Some("m") if f.len() >= 3 => {
                    if let Some(created) = parse_iso_secs(f[2]) {
                        images.insert(f[1].to_string(), created);
                    }
                }
                _ => {}
            }
        }
        for l in lines {
            let f: Vec<&str> = l.split('|').collect();
            if f.first() == Some(&"i") && f.len() >= 7 {
                let name = f[1].trim_start_matches('/');
                if let Some(c) = d.containers.iter_mut().find(|c| c.name == name) {
                    c.restarts = f[2].parse().ok();
                    c.has_healthcheck = Some(f[3] == "hc");
                    c.started_at = f[4].to_string();
                    if c.exit_code.is_none() && c.state == "exited" {
                        c.exit_code = f[6].parse().ok();
                    }
                    c.image_age_days = images.get(f[5]).map(|created| (now - created) / 86_400);
                }
            }
        }
        d.dangling_images = first(&p, "dangling_images").and_then(|x| x.parse().ok()).unwrap_or(0);
        d.dangling_volumes = first(&p, "dangling_volumes").and_then(|x| x.parse().ok()).unwrap_or(0);
        if d.access != "missing" {
            m.docker = Some(d);
        }
    }
    if let Some(lines) = sec.get("services") {
        let p = kv(lines);
        if first(&p, "systemd").is_none() {
            m.system_state = first(&p, "state").unwrap_or_default().to_string();
            let failed: Vec<String> = p
                .iter()
                .filter(|(k, _)| *k == "failed")
                .filter_map(|(_, v)| v.split_whitespace().find(|w| *w != "●" && *w != "*").map(str::to_string))
                .filter(|u| u.contains('.'))
                .collect();
            m.failed_services = Some(failed);
            for (_, v) in p.iter().filter(|(k, _)| *k == "req") {
                let mut w = v.split_whitespace();
                let (name, state) = (w.next().unwrap_or(""), w.next().unwrap_or("unknown"));
                if state != "active" {
                    m.required_inactive.push(format!("{name} ({state})"));
                }
            }
        }
    }
    if let Some(lines) = sec.get("updates") {
        let p = kv(lines);
        if let Some(manager) = first(&p, "manager") {
            m.updates = Some(Updates {
                manager: manager.to_string(),
                count: first(&p, "count").and_then(|c| c.parse().ok()).unwrap_or(0),
                security: first(&p, "security").and_then(|c| c.parse().ok()),
                lists_age_days: first(&p, "lists_age").and_then(|c| c.parse::<u64>().ok()).map(|s| s / 86_400),
            });
        }
    }
    if let Some(lines) = sec.get("temperature") {
        for l in lines {
            let f: Vec<&str> = l.splitn(3, '|').collect();
            let (sensor, value) = match f.as_slice() {
                ["zone", t, v] | ["hwmon", t, v] => (t.to_string(), num(v).map(|x| x / 1000.0)),
                ["vc", v] | ["vc", v, ..] => ("vcgencmd".to_string(), v.trim_start_matches("temp=").trim_end_matches("'C").parse::<f64>().ok()),
                ["throttled", v] | ["throttled", v, ..] => {
                    m.pi_throttled = v.split('=').nth(1).map(|x| x.trim().to_string());
                    continue;
                }
                _ => continue,
            };
            let Some(c) = value.filter(|c| *c > 0.0 && *c < 125.0) else { continue };
            let s = sensor.to_ascii_lowercase();
            let kind = if ["coretemp", "k10temp", "zenpower", "cpu_thermal", "cpu-thermal", "soc_thermal", "soc-thermal", "x86_pkg_temp", "vcgencmd", "cpu"].iter().any(|k| s.contains(k)) {
                "cpu"
            } else if s.contains("nvme") || s.contains("drivetemp") {
                "disk"
            } else {
                "other"
            };
            // one line per sensor name: the hottest
            match m.temps.iter_mut().find(|t| t.sensor == sensor) {
                Some(t) if t.celsius < c => t.celsius = round1(c),
                Some(_) => {}
                None => m.temps.push(Temp { sensor, kind: kind.into(), celsius: round1(c) }),
            }
        }
    }
    if let Some(lines) = sec.get("smart") {
        let p = kv(lines);
        let mut s = SmartInfo { access: first(&p, "access").unwrap_or("missing").to_string(), disks: Vec::new() };
        for l in lines {
            let Some(rest) = l.strip_prefix("json|") else { continue };
            let Some((dev, json)) = rest.split_once('|') else { continue };
            let mut disk = SmartDisk { device: dev.to_string(), ..Default::default() };
            if let Ok(v) = serde_json::from_str::<Value>(json) {
                disk.model = v["model_name"].as_str().or_else(|| v["model_family"].as_str()).unwrap_or("").to_string();
                disk.passed = v["smart_status"]["passed"].as_bool();
                disk.temp = v["temperature"]["current"].as_f64();
                disk.power_on_hours = v["power_on_time"]["hours"].as_u64();
                if let Some(table) = v["ata_smart_attributes"]["table"].as_array() {
                    let raw = |id: u64| table.iter().find(|a| a["id"].as_u64() == Some(id)).and_then(|a| a["raw"]["value"].as_u64());
                    disk.reallocated = raw(5);
                    disk.pending = raw(197);
                }
                let nv = &v["nvme_smart_health_information_log"];
                if nv.is_object() {
                    disk.used_pct = nv["percentage_used"].as_u64();
                    disk.media_errors = nv["media_errors"].as_u64();
                    if disk.temp.is_none() {
                        disk.temp = nv["temperature"].as_f64();
                    }
                }
            }
            s.disks.push(disk);
        }
        m.smart = Some(s);
    }
    if let Some(lines) = sec.get("ups") {
        let mut cur: Option<Ups> = None;
        let mut fields: BTreeMap<String, String> = BTreeMap::new();
        let finish = |u: Option<Ups>, f: &BTreeMap<String, String>, out: &mut Vec<Ups>| {
            if let Some(mut u) = u {
                let g = |k: &str| f.get(k).and_then(|v| num(v));
                u.status = f.get("ups.status").cloned().unwrap_or_default();
                u.model = f.get("ups.model").or_else(|| f.get("device.model")).cloned().unwrap_or_default();
                u.charge_pct = g("battery.charge");
                u.runtime_min = g("battery.runtime").map(|s| (s / 60.0).round());
                u.load_pct = g("ups.load");
                u.power_w = g("ups.realpower").or_else(|| Some(u.load_pct? / 100.0 * g("ups.realpower.nominal")?)).map(|w| w.round());
                out.push(u);
            }
        };
        for l in lines {
            if let Some(name) = l.strip_prefix("ups=") {
                finish(cur.take(), &fields, &mut m.ups);
                fields.clear();
                cur = Some(Ups { name: name.trim().to_string(), ..Default::default() });
            } else if let Some((k, v)) = l.split_once(':') {
                fields.insert(k.trim().to_string(), v.trim().to_string());
            }
        }
        finish(cur, &fields, &mut m.ups);
    }
    if let Some(lines) = sec.get("network") {
        let p = kv(lines);
        let mut n = Net { gateway: first(&p, "gateway").unwrap_or_default().to_string(), ..Default::default() };
        n.gateway_ms = first(&p, "gateway_ms").and_then(num);
        n.gateway_ok = first(&p, "gateway_rc").map(|rc| rc == "0");
        n.dns_ok = first(&p, "dns").map(|d| d == "ok");
        n.internet_ok = first(&p, "internet_http").map(|c| c != "000" && !c.is_empty()).or_else(|| match first(&p, "internet_ping_rc") {
            Some("0") => Some(true),
            Some("1") => Some(false),
            _ => None,
        });
        m.network = Some(n);
    }
    if let Some(lines) = sec.get("logs") {
        let p = kv(lines);
        let n = |k: &str| first(&p, k).and_then(|x| x.parse::<u64>().ok());
        let mut l = Logs::default();
        if first(&p, "journal").is_none() {
            l.limited = n("limited").unwrap_or(0) > 0;
            l.errors_24h = n("errors");
            l.oom_kills_24h = n("oom");
            l.ssh_failed_logins_24h = n("ssh_failed");
            l.top_errors = p
                .iter()
                .filter(|(k, _)| *k == "top")
                .filter_map(|(_, v)| {
                    let (count, msg) = v.split_once(' ')?;
                    Some(format!("{count}× {}", crate::redact::redact(msg.trim())))
                })
                .collect();
        }
        let sum = |key: &str| -> Option<u64> {
            let v: Vec<u64> = p.iter().filter(|(k, _)| *k == key).filter_map(|(_, v)| v.split_whitespace().nth(1)?.parse().ok()).collect();
            (!v.is_empty()).then(|| v.iter().sum())
        };
        l.fail2ban_banned_now = sum("f2b_now");
        l.fail2ban_banned_total = sum("f2b_total");
        l.fail2ban = first(&p, "f2b").map(|s| if s == "denied" { "not checkable (sudo)".to_string() } else { s.to_string() });
        m.logs = Some(l);
    }
    if let Some(lines) = sec.get("backup") {
        let p = kv(lines);
        if p.iter().any(|(k, v)| *k == "kopia" && *v == "not-connected") {
            m.backup_notes.push("Kopia is installed, but this user sees no connected repository (it may run as another user or in a container); name its folder in backup_paths to check it".into());
        } else if let Some(k) = p.iter().find(|(k, _)| *k == "kopia").map(|(_, v)| *v) {
            let last = parse_iso_secs(k);
            m.backups.push(BackupAge {
                name: "Kopia (newest snapshot)".into(),
                path: String::new(),
                last: last.map(|_| k.chars().take(19).collect()),
                age_hours: last.map(|t| round1((now - t) as f64 / 3600.0)),
                max_age_hours: th.backup_max_age_hours,
            });
        }
        for l in lines {
            let f: Vec<&str> = l.splitn(3, '|').collect();
            if let ["path", i, v] = f.as_slice() {
                let Some(b) = i.parse::<usize>().ok().and_then(|i| backup_paths.get(i)) else { continue };
                let t = v.trim().parse::<i64>().ok();
                m.backups.push(BackupAge {
                    name: if b.name.is_empty() { b.path.clone() } else { b.name.clone() },
                    path: b.path.clone(),
                    last: t.map(|t| format_time(t)),
                    age_hours: t.map(|t| round1((now - t) as f64 / 3600.0)),
                    max_age_hours: b.max_age_hours.unwrap_or(th.backup_max_age_hours),
                });
            }
        }
    }
    if let Some(lines) = sec.get("ha") {
        let mut h = HomeAssistant::default();
        let mut any = false;
        for l in lines {
            let Some((k, json)) = l.split_once('|') else { continue };
            let Ok(v) = serde_json::from_str::<Value>(json) else { continue };
            let d = &v["data"];
            any = true;
            let update = |d: &Value| if d["update_available"].as_bool() == Some(true) { d["version_latest"].as_str().map(str::to_string) } else { None };
            match k {
                "core" => {
                    h.core = d["version"].as_str().unwrap_or("").to_string();
                    h.core_update = update(d);
                }
                "os" => {
                    h.os = d["version"].as_str().unwrap_or("").to_string();
                    h.os_update = update(d);
                }
                "supervisor" => h.supervisor_healthy = d["healthy"].as_bool(),
                "host" => {
                    if let (Some(used), Some(total)) = (d["disk_used"].as_f64(), d["disk_total"].as_f64()) {
                        if total > 0.0 {
                            h.disk_used_pct = Some((used / total * 100.0).round());
                        }
                    }
                }
                _ => {}
            }
        }
        if any {
            m.home_assistant = Some(h);
        }
    }
    m
}

fn format_time(secs: i64) -> String {
    let days = secs.div_euclid(86_400);
    let rest = secs.rem_euclid(86_400);
    // the date part through the certificate code's inverse
    let date = {
        let z = days + 719_468;
        let era = z.div_euclid(146_097);
        let doe = z - era * 146_097;
        let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let d = doy - (153 * mp + 2) / 5 + 1;
        let m = if mp < 10 { mp + 3 } else { mp - 9 };
        let y = yoe + era * 400 + if m <= 2 { 1 } else { 0 };
        format!("{y:04}-{m:02}-{d:02}")
    };
    format!("{date} {:02}:{:02} UTC", rest / 3600, (rest % 3600) / 60)
}

// ----- judging -----------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    Info,
    Warn,
    Crit,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Finding {
    pub severity: Severity,
    pub check: String,
    pub text: String,
}

fn find(out: &mut Vec<Finding>, severity: Severity, check: &str, text: String) {
    out.push(Finding { severity, check: check.into(), text });
}

/// What is wrong, by the thresholds.
pub fn evaluate(m: &Metrics, rules: &HostRules, th: &Thresholds) -> Vec<Finding> {
    let mut f = Vec::new();
    if m.reboot_required {
        let pk = if m.reboot_packages.is_empty() { String::new() } else { format!(" ({})", m.reboot_packages) };
        find(&mut f, Severity::Warn, "system", format!("restart needed{pk}"));
    }
    if let Some(r) = m.ram_used_pct {
        if r >= th.ram_warn {
            find(&mut f, Severity::Warn, "system", format!("RAM {r:.0} % used"));
        }
    }
    if let (Some(l), Some(c)) = (m.load, m.cpus) {
        if c > 0 && l[1] > 2.0 * c as f64 {
            find(&mut f, Severity::Warn, "system", format!("load {:.1} over 5 min on {c} CPUs", l[1]));
        }
    }
    if m.swap_used_pct.is_some_and(|s| s >= 80.0) {
        find(&mut f, Severity::Info, "system", format!("swap {:.0} % used", m.swap_used_pct.unwrap_or(0.0)));
    }
    for d in &m.disks {
        if d.used_pct >= th.disk_crit {
            find(&mut f, Severity::Crit, "storage", format!("disk {} {:.0} % full ({} of {})", d.mount, d.used_pct, human_size(d.used_gb), human_size(d.size_gb)));
        } else if d.used_pct >= th.disk_warn {
            find(&mut f, Severity::Warn, "storage", format!("disk {} {:.0} % full ({} of {})", d.mount, d.used_pct, human_size(d.used_gb), human_size(d.size_gb)));
        }
        if let Some(i) = d.inodes_pct {
            if i >= th.disk_crit {
                find(&mut f, Severity::Crit, "storage", format!("{} has {i:.0} % of its inodes used", d.mount));
            } else if i >= th.disk_warn {
                find(&mut f, Severity::Warn, "storage", format!("{} has {i:.0} % of its inodes used", d.mount));
            }
        }
    }
    if let Some(d) = &m.docker {
        if d.access == "denied" {
            find(&mut f, Severity::Info, "docker", "Docker not checkable: the user may not use docker (add it to the docker group, or allow `sudo -n docker` with a NOPASSWD rule and turn on sudo requests)".into());
        }
        let ignored = |c: &Container| rules.ignore_containers.iter().any(|i| i.eq_ignore_ascii_case(&c.name));
        for c in d.containers.iter().filter(|c| !ignored(c)) {
            match c.state.as_str() {
                "running" if c.health.as_deref() == Some("unhealthy") => find(&mut f, Severity::Warn, "docker", format!("container {} is unhealthy", c.name)),
                "running" | "created" => {}
                "restarting" => find(&mut f, Severity::Warn, "docker", format!("container {} keeps restarting ({})", c.name, c.status)),
                "exited" | "dead" => find(&mut f, Severity::Warn, "docker", format!("container {} stopped ({})", c.name, c.status)),
                "paused" => find(&mut f, Severity::Info, "docker", format!("container {} is paused", c.name)),
                other => find(&mut f, Severity::Info, "docker", format!("container {} is {other}", c.name)),
            }
            if let Some(age) = c.image_age_days {
                if age > th.image_age_days && c.state == "running" {
                    find(&mut f, Severity::Info, "docker", format!("container {} runs an image {age} days old", c.name));
                }
            }
        }
        let no_hc = d.containers.iter().filter(|c| c.has_healthcheck == Some(false) && c.state == "running").count();
        if no_hc > 0 {
            find(&mut f, Severity::Info, "docker", format!("{no_hc} running container(s) without a healthcheck"));
        }
        if d.dangling_images > 0 || d.dangling_volumes > 0 {
            find(&mut f, Severity::Info, "docker", format!("unused: {} image(s), {} volume(s) (only reported, nothing removed)", d.dangling_images, d.dangling_volumes));
        }
    }
    if let Some(failed) = &m.failed_services {
        // "name" or a prefix with "*" ("krb5-*")
        let ignored = |s: &str| {
            rules.ignore_services.iter().any(|i| match i.strip_suffix('*') {
                Some(prefix) => s.starts_with(prefix),
                None => s == i || s.trim_end_matches(".service") == i.trim_end_matches(".service"),
            })
        };
        let failed: Vec<&String> = failed.iter().filter(|s| !ignored(s)).collect();
        if !failed.is_empty() {
            find(&mut f, Severity::Warn, "services", format!("failed services: {}", failed.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(", ")));
        }
    }
    if !m.required_inactive.is_empty() {
        find(&mut f, Severity::Crit, "services", format!("required services not active: {}", m.required_inactive.join(", ")));
    }
    if let Some(u) = &m.updates {
        if u.count > 0 {
            let sec = u.security.filter(|s| *s > 0).map(|s| format!(", {s} security")).unwrap_or_default();
            find(&mut f, Severity::Info, "updates", format!("{} update(s) waiting{sec}", u.count));
        }
        if u.lists_age_days.is_some_and(|d| d >= 7) {
            find(&mut f, Severity::Info, "updates", format!("package lists not refreshed for {} days (the count may be too low)", u.lists_age_days.unwrap_or(0)));
        }
    }
    for t in m.temps.iter().filter(|t| t.kind != "other") {
        if t.celsius >= th.temp_crit {
            find(&mut f, Severity::Crit, "temperature", format!("{} at {:.0} °C", t.sensor, t.celsius));
        } else if t.celsius >= th.temp_warn {
            find(&mut f, Severity::Warn, "temperature", format!("{} at {:.0} °C", t.sensor, t.celsius));
        }
    }
    if let Some(code) = m.pi_throttled.as_deref().and_then(|t| u64::from_str_radix(t.trim_start_matches("0x"), 16).ok()) {
        if code & 0x1 != 0 {
            find(&mut f, Severity::Warn, "temperature", "Raspberry Pi: under-voltage right now (power supply)".into());
        } else if code & 0x10000 != 0 {
            find(&mut f, Severity::Info, "temperature", "Raspberry Pi: under-voltage happened since the start".into());
        }
        if code & 0x4 != 0 {
            find(&mut f, Severity::Warn, "temperature", "Raspberry Pi: throttled right now".into());
        }
    }
    if let Some(s) = &m.smart {
        if s.access == "denied" {
            find(&mut f, Severity::Info, "smart", "SMART not checkable: smartctl needs root (a sudoers line like `<user> ALL=(root) NOPASSWD: /usr/sbin/smartctl` allows it, with sudo requests on in Shellport)".into());
        }
        for d in &s.disks {
            let name = if d.model.is_empty() { d.device.clone() } else { format!("{} ({})", d.device, d.model) };
            if d.passed == Some(false) {
                find(&mut f, Severity::Crit, "smart", format!("{name}: SMART health check FAILED"));
            }
            if d.reallocated.is_some_and(|r| r > 0) {
                find(&mut f, Severity::Crit, "smart", format!("{name}: {} reallocated sectors", d.reallocated.unwrap_or(0)));
            }
            if d.pending.is_some_and(|p| p > 0) {
                find(&mut f, Severity::Crit, "smart", format!("{name}: {} pending sectors", d.pending.unwrap_or(0)));
            }
            if d.used_pct.is_some_and(|u| u > 90) {
                find(&mut f, Severity::Crit, "smart", format!("{name}: {} % of its rated life used", d.used_pct.unwrap_or(0)));
            }
            if d.media_errors.is_some_and(|e| e > 0) {
                find(&mut f, Severity::Warn, "smart", format!("{name}: {} media errors", d.media_errors.unwrap_or(0)));
            }
            if let Some(t) = d.temp {
                if t >= th.temp_crit {
                    find(&mut f, Severity::Crit, "temperature", format!("{name} at {t:.0} °C"));
                } else if t >= th.temp_warn {
                    find(&mut f, Severity::Warn, "temperature", format!("{name} at {t:.0} °C"));
                }
            }
        }
    }
    for u in &m.ups {
        let online = u.status.split_whitespace().any(|w| w == "OL");
        if !online {
            find(&mut f, Severity::Warn, "ups", format!("UPS {}: status {} (not on mains power)", u.name, if u.status.is_empty() { "unknown" } else { &u.status }));
        }
        if let Some(c) = u.charge_pct {
            if c < th.ups_charge_warn {
                find(&mut f, Severity::Warn, "ups", format!("UPS {}: battery at {c:.0} %", u.name));
            }
        }
        if u.status.split_whitespace().any(|w| w == "RB") {
            find(&mut f, Severity::Warn, "ups", format!("UPS {}: battery needs replacing", u.name));
        }
    }
    if let Some(n) = &m.network {
        if n.dns_ok == Some(false) {
            find(&mut f, Severity::Warn, "network", "DNS does not resolve names".into());
        }
        if n.internet_ok == Some(false) {
            find(&mut f, Severity::Warn, "network", "no internet connection".into());
        }
        if n.gateway_ok == Some(false) && !n.gateway.is_empty() {
            find(&mut f, Severity::Info, "network", format!("the gateway {} does not answer ping", n.gateway));
        }
    }
    if let Some(l) = &m.logs {
        if l.oom_kills_24h.is_some_and(|o| o > 0) {
            find(&mut f, Severity::Warn, "logs", format!("{} out-of-memory kill(s) in 24 h", l.oom_kills_24h.unwrap_or(0)));
        }
        if l.errors_24h.is_some_and(|e| e > 0) {
            let lim = if l.limited { " (only this user's journal is readable)" } else { "" };
            let top = l.top_errors.first().map(|t| format!("; most often: {t}")).unwrap_or_default();
            find(&mut f, Severity::Info, "logs", format!("{} error line(s) in the journal in 24 h{lim}{top}", l.errors_24h.unwrap_or(0)));
        }
        if l.ssh_failed_logins_24h.is_some_and(|e| e > 0) {
            find(&mut f, Severity::Info, "logs", format!("{} failed SSH login(s) in 24 h", l.ssh_failed_logins_24h.unwrap_or(0)));
        }
    }
    for n in &m.backup_notes {
        find(&mut f, Severity::Info, "backup", n.clone());
    }
    for b in &m.backups {
        match b.age_hours {
            None => find(&mut f, Severity::Warn, "backup", format!("backup {}: nothing found{}", b.name, if b.path.is_empty() { String::new() } else { format!(" in {}", b.path) })),
            Some(age) if age > b.max_age_hours => find(&mut f, Severity::Warn, "backup", format!("backup {}: last one {age:.0} h ago (limit {:.0} h)", b.name, b.max_age_hours)),
            _ => {}
        }
    }
    if let Some(h) = &m.home_assistant {
        if h.supervisor_healthy == Some(false) {
            find(&mut f, Severity::Warn, "ha", "Home Assistant supervisor reports itself unhealthy".into());
        }
        if let Some(v) = &h.core_update {
            find(&mut f, Severity::Info, "ha", format!("Home Assistant Core update available ({} → {v})", h.core));
        }
        if let Some(v) = &h.os_update {
            find(&mut f, Severity::Info, "ha", format!("Home Assistant OS update available ({} → {v})", h.os));
        }
        if let Some(p) = h.disk_used_pct {
            if p >= th.disk_crit {
                find(&mut f, Severity::Crit, "storage", format!("Home Assistant disk {p:.0} % full"));
            } else if p >= th.disk_warn {
                find(&mut f, Severity::Warn, "storage", format!("Home Assistant disk {p:.0} % full"));
            }
        }
    }
    f.sort_by(|a, b| b.severity.cmp(&a.severity));
    f
}

/// Findings for a checked website.
pub fn web_findings(w: &crate::webcheck::WebResult, th: &Thresholds) -> Vec<Finding> {
    let mut f = Vec::new();
    if let Some(e) = &w.error {
        find(&mut f, Severity::Crit, "http", format!("{}: not reachable ({e})", w.url));
    } else if let Some(s) = w.status {
        if s >= 500 {
            find(&mut f, Severity::Crit, "http", format!("{}: HTTP {s}", w.url));
        } else if s >= 400 {
            find(&mut f, Severity::Warn, "http", format!("{}: HTTP {s}", w.url));
        }
    }
    if let Some(p) = &w.cert_problem {
        find(&mut f, Severity::Crit, "http", format!("{}: certificate not accepted ({p})", w.url));
    }
    if let Some(d) = w.cert_days_left {
        if d < 3 {
            find(&mut f, Severity::Crit, "http", format!("{}: certificate ends in {d} day(s)", w.url));
        } else if d < th.cert_warn_days {
            find(&mut f, Severity::Warn, "http", format!("{}: certificate ends in {d} days", w.url));
        }
    }
    if let Some(d) = w.domain_days_left {
        if d < th.cert_warn_days {
            find(&mut f, if d < 3 { Severity::Crit } else { Severity::Warn }, "http", format!("{}: the domain runs out in {d} days", w.url));
        }
    }
    f
}

// ----- snapshots, changes and trends --------------------------------------------------

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Snapshot {
    /// Milliseconds since 1970.
    pub at: i64,
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metrics: Option<Metrics>,
}

fn history_file(host_id: &str) -> std::path::PathBuf {
    let safe: String = host_id.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect();
    crate::paths::data_dir().join("status-history").join(format!("{safe}.jsonl"))
}

pub fn load_history(host_id: &str) -> Vec<Snapshot> {
    std::fs::read_to_string(history_file(host_id)).map(|t| t.lines().filter_map(|l| serde_json::from_str(l).ok()).collect()).unwrap_or_default()
}

/// Adds a snapshot, keeping about the last 400.
pub fn save_snapshot(host_id: &str, snap: &Snapshot) {
    let path = history_file(host_id);
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let mut all = load_history(host_id);
    all.push(snap.clone());
    if all.len() > 400 {
        all.drain(0..all.len() - 400);
    }
    let text: String = all.iter().filter_map(|s| serde_json::to_string(s).ok()).map(|l| l + "\n").collect();
    let _ = std::fs::write(path, text);
}

/// The snapshot to compare with: the last one, or ("day") the one closest
/// to a day ago (at least 12 hours old).
pub fn baseline<'a>(history: &'a [Snapshot], now_ms: i64, day: bool) -> Option<&'a Snapshot> {
    if day {
        history.iter().filter(|s| now_ms - s.at >= 12 * 3_600_000).min_by_key(|s| (now_ms - s.at - 24 * 3_600_000).abs())
    } else {
        history.last()
    }
}

pub fn status_icon(status: &str) -> &'static str {
    match status {
        "ok" => "✅",
        "warning" | "not_checked" => "⚠️",
        "error" | "offline" => "❌",
        "off" => "⚪",
        _ => "❔",
    }
}

/// What changed since `prev`, in words.
pub fn changes(prev: &Snapshot, status: &str, cur: Option<&Metrics>, now_ms: i64) -> Vec<String> {
    let mut out = Vec::new();
    if prev.status != status {
        out.push(format!("status {} → {}", status_icon(&prev.status), status_icon(status)));
    }
    let (Some(p), Some(c)) = (prev.metrics.as_ref(), cur) else { return out };
    if let (Some(pu), Some(cu)) = (p.uptime_s, c.uptime_s) {
        let elapsed = ((now_ms - prev.at) / 1000).max(0) as u64;
        if cu + 300 < pu + elapsed && cu < elapsed + 300 {
            out.push(format!("restarted (up for {})", human_duration(cu)));
        }
    }
    for d in &c.disks {
        if let Some(pd) = p.disks.iter().find(|x| x.mount == d.mount) {
            let diff = d.used_pct - pd.used_pct;
            if diff.abs() >= 1.0 {
                out.push(format!("disk {} {:+.0} % (now {:.0} %)", d.mount, diff, d.used_pct));
            }
        }
    }
    if let (Some(pd), Some(cd)) = (&p.docker, &c.docker) {
        for cc in &cd.containers {
            match pd.containers.iter().find(|x| x.name == cc.name) {
                None => out.push(format!("new container {}", cc.name)),
                Some(pc) => {
                    if pc.state != cc.state {
                        out.push(format!("container {}: {} → {}", cc.name, pc.state, cc.state));
                    } else if cc.state == "running" && (cc.restarts.unwrap_or(0) > pc.restarts.unwrap_or(0) || (!pc.started_at.is_empty() && pc.started_at != cc.started_at)) {
                        out.push(format!("container {} restarted", cc.name));
                    }
                    if pc.health != cc.health && cc.health.is_some() {
                        out.push(format!("container {}: {}", cc.name, cc.health.clone().unwrap_or_default()));
                    }
                }
            }
        }
        for pc in &pd.containers {
            if !cd.containers.iter().any(|x| x.name == pc.name) {
                out.push(format!("container {} is gone", pc.name));
            }
        }
    }
    if let (Some(pf), Some(cf)) = (&p.failed_services, &c.failed_services) {
        for s in cf.iter().filter(|s| !pf.contains(s)) {
            out.push(format!("service {s} failed"));
        }
        for s in pf.iter().filter(|s| !cf.contains(s)) {
            out.push(format!("service {s} works again"));
        }
    }
    if c.reboot_required && !p.reboot_required {
        out.push("new: restart needed".into());
    }
    if let (Some(pu), Some(cu)) = (&p.updates, &c.updates) {
        if cu.count != pu.count {
            out.push(format!("updates {} → {}", pu.count, cu.count));
        }
    }
    if let (Some(ps), Some(cs)) = (&p.smart, &c.smart) {
        for d in &cs.disks {
            if let Some(pdisk) = ps.disks.iter().find(|x| x.device == d.device) {
                if d.reallocated.unwrap_or(0) > pdisk.reallocated.unwrap_or(0) {
                    out.push(format!("{}: reallocated sectors {} → {}", d.device, pdisk.reallocated.unwrap_or(0), d.reallocated.unwrap_or(0)));
                }
                if d.passed != pdisk.passed && d.passed.is_some() {
                    out.push(format!("{}: SMART {}", d.device, if d.passed == Some(true) { "passes again" } else { "now FAILS" }));
                }
            }
        }
    }
    for u in &c.ups {
        if let Some(pu) = p.ups.iter().find(|x| x.name == u.name) {
            if pu.status != u.status {
                out.push(format!("UPS {}: {} → {}", u.name, pu.status, u.status));
            }
        }
    }
    out
}

/// A size in GB as people read it: 2.4 TB, 98 GB, 7.5 GB, 400 MB.
pub fn human_size(gb: f64) -> String {
    if gb >= 1000.0 {
        format!("{:.1} TB", gb / 1024.0)
    } else if gb >= 10.0 {
        format!("{gb:.0} GB")
    } else if gb >= 1.0 {
        format!("{gb:.1} GB")
    } else {
        format!("{:.0} MB", gb * 1024.0)
    }
}

pub fn human_duration(secs: u64) -> String {
    if secs >= 2 * 86_400 {
        format!("{} d", secs / 86_400)
    } else if secs >= 3600 {
        format!("{} h", secs / 3600)
    } else {
        format!("{} min", secs / 60)
    }
}

/// When the disks will be full at the pace of the last 30 days (at least
/// three points over two days): (mount, days).
pub fn disk_trends(history: &[Snapshot], cur: &Metrics, now_ms: i64) -> Vec<(String, f64)> {
    let mut out = Vec::new();
    for d in &cur.disks {
        let mut pts: Vec<(f64, f64)> = history
            .iter()
            .filter(|s| now_ms - s.at <= 30 * 86_400_000)
            .filter_map(|s| s.metrics.as_ref()?.disks.iter().find(|x| x.mount == d.mount).map(|x| ((s.at - now_ms) as f64 / 86_400_000.0, x.used_pct)))
            .collect();
        pts.push((0.0, d.used_pct));
        if pts.len() < 3 || -pts.iter().map(|p| p.0).fold(0.0, f64::min) < 2.0 {
            continue;
        }
        let n = pts.len() as f64;
        let (sx, sy) = (pts.iter().map(|p| p.0).sum::<f64>(), pts.iter().map(|p| p.1).sum::<f64>());
        let (mx, my) = (sx / n, sy / n);
        let cov: f64 = pts.iter().map(|p| (p.0 - mx) * (p.1 - my)).sum();
        let var: f64 = pts.iter().map(|p| (p.0 - mx).powi(2)).sum();
        if var <= 0.0 {
            continue;
        }
        let slope = cov / var; // percent per day
        if slope < 0.05 {
            continue;
        }
        let days = (100.0 - d.used_pct) / slope;
        if days <= 365.0 {
            out.push((d.mount.clone(), days.round()));
        }
    }
    out
}

// ----- one host --------------------------------------------------------------------------

#[derive(Clone, Debug, Serialize)]
pub struct HostReport {
    pub id: String,
    pub name: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub group: String,
    /// ok, warning, error, off (may be off), offline, not_checked.
    pub status: String,
    pub icon: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub profiles: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub findings: Vec<Finding>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub changes: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub trends: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub websites: Vec<crate::webcheck::WebResult>,
    #[serde(skip)]
    pub metrics: Option<Metrics>,
    #[serde(skip)]
    pub top_group: String,
}

fn status_from(findings: &[Finding]) -> &'static str {
    match findings.iter().map(|f| f.severity).max() {
        Some(Severity::Crit) => "error",
        Some(Severity::Warn) => "warning",
        _ => "ok",
    }
}

fn profiles_of(m: &Metrics, host: &Host) -> Vec<String> {
    let mut p = Vec::new();
    if m.docker.as_ref().is_some_and(|d| d.access == "ok") {
        p.push("docker".to_string());
    }
    if m.smart.as_ref().is_some_and(|s| s.access == "ok" && !s.disks.is_empty()) {
        p.push("smart".into());
    }
    if !m.ups.is_empty() {
        p.push("nut".into());
    }
    if m.home_assistant.is_some() {
        p.push("ha".into());
    }
    if m.model.to_lowercase().contains("raspberry") || m.pi_throttled.is_some() {
        p.push("pi".into());
    }
    for t in &host.tags {
        let t = t.to_lowercase();
        if ["school", "schule", "schoul"].contains(&t.as_str()) {
            p.push("school".into());
        }
    }
    p
}

/// What a check on one host needs (it can be shared between threads, unlike
/// the confirmation of a ToolEnv, which a read-only overview never uses).
#[derive(Clone, Copy)]
pub struct HostCtx<'a> {
    pub settings: &'a crate::settings::Settings,
    pub vault: &'a Vault,
    pub rt: &'a tokio::runtime::Handle,
    pub bridge: &'a crate::ssh::UiBridge,
}

impl<'a> HostCtx<'a> {
    pub fn of(env: &ToolEnv<'a>) -> HostCtx<'a> {
        HostCtx { settings: env.settings, vault: env.vault, rt: env.rt, bridge: env.bridge }
    }
}

/// Checks one host (blocking; call it from its own thread).
#[allow(clippy::too_many_arguments)]
fn check_host(env: HostCtx, cfg: &StatusConfig, id: &str, host: &Host, checks: &BTreeSet<String>, timeout_s: u64, may_be_off_arg: bool, now: i64) -> HostReport {
    let vault = env.vault;
    let settings = env.settings;
    let rules = cfg.rules_for(vault, id, host);
    let chain = vault.group_chain(host.group_id.as_deref());
    let group = chain.iter().rev().map(|(_, g)| g.label.clone()).collect::<Vec<_>>().join(" / ");
    let top_group = chain.last().map(|(_, g)| g.label.clone()).unwrap_or_default();
    let label = host.display_label().to_string();
    let mut rep = HostReport { id: id.to_string(), name: label.clone(), group, status: "ok".into(), icon: String::new(), profiles: Vec::new(), error: None, findings: Vec::new(), changes: Vec::new(), trends: Vec::new(), websites: Vec::new(), metrics: None, top_group };
    let may_be_off = may_be_off_arg || rules.may_be_off == Some(true);
    let cfg_ssh = vault.effective_ssh(host);
    let port = cfg_ssh.port.unwrap_or(DEFAULT_SSH_PORT);
    let trusted = vault.known_hosts().iter().any(|(_, k)| k.matches(&host.address, port));
    let target = agent::probe_target(vault, host);
    let reach = agent::run_probe(&target, Duration::from_secs(timeout_s.clamp(1, 10)));
    let finish = |mut rep: HostReport| {
        rep.icon = status_icon(&rep.status).to_string();
        rep
    };
    // the host's websites, whatever its shell says
    let web_on = !rules.skip_checks.iter().any(|c| c == "http") && checks.contains("http");
    let check_webs = |rep: &mut HostReport| {
        if web_on && !rules.http_urls.is_empty() {
            rep.websites = check_websites(&rules.http_urls, false);
        }
    };
    // behind a jump host: the jump host answering says nothing about the host itself
    let reach = match (&reach, &target) {
        (Reach::Answers(_), Ok(agent::ProbeTarget { via: Some(_), .. })) => match agent::plan(vault, settings, id) {
            Some(p) => env.rt.block_on(agent::reach_through_jumps(&p, env.bridge, Duration::from_secs(timeout_s.clamp(5, 20)))).unwrap_or(reach),
            None => reach,
        },
        _ => reach,
    };
    if let Reach::NoAnswer(why) = &reach {
        rep.status = if may_be_off { "off".into() } else { "offline".into() };
        rep.error = Some(format!("does not answer: {why}"));
        return finish(rep);
    }
    if !trusted {
        rep.status = "not_checked".into();
        rep.error = Some("host key not trusted yet: connect once yourself in Shellport".into());
        check_webs(&mut rep);
        return finish(rep);
    }
    let Some(mut plan) = agent::plan(vault, settings, id) else {
        rep.status = "error".into();
        rep.error = Some("host not found".into());
        return finish(rep);
    };
    plan.timeout_secs = timeout_s.clamp(3, 60) as u32;
    let mut active: BTreeSet<String> = checks.iter().filter(|c| !rules.skip_checks.contains(c)).cloned().collect();
    active.remove("http");
    let sftp_only = rules.profile.as_deref() == Some("sftp-only");
    let opts = ProbeOptions { checks: active.clone(), sudo: settings.agent_sudo, required_services: rules.required_services.clone(), backup_paths: rules.backup_paths.clone(), ups: rules.ups.clone() };
    let script = probe_script(&opts);
    let command = format!("sh -c {}", q(&script));
    let wait = Duration::from_secs(timeout_s + 60);
    let result = if sftp_only { Err("sftp-only".to_string()) } else { env.rt.block_on(agent::run_remote(&plan, env.bridge, &command, wait, None)) };
    let output = match result {
        Ok((_, out, _)) if out.contains("@@meta") => Some(out),
        other => {
            // no shell: a host that only offers SFTP still counts when SFTP works
            let shell_err = match &other {
                Ok((_, out, err)) => format!("{out}{err}").trim().chars().take(300).collect::<String>(),
                Err(e) => e.clone(),
            };
            let login_failed = matches!(&other, Err(e) if e != "sftp-only" && !e.to_lowercase().contains("refused"));
            if login_failed {
                rep.status = "error".into();
                let hint = if shell_err.to_lowercase().contains("authentication") || shell_err.to_lowercase().contains("password") {
                    " (check the user, password or key saved for this host in Shellport)"
                } else {
                    ""
                };
                rep.error = Some(format!("could not sign in: {shell_err}{hint}"));
                check_webs(&mut rep);
                return finish(rep);
            }
            match env.rt.block_on(agent::sftp_works(&plan, env.bridge)) {
                Ok(()) => {
                    rep.profiles.push("sftp-only".into());
                    check_webs(&mut rep);
                    let mut f: Vec<Finding> = rep.websites.iter().flat_map(|w| web_findings(w, &cfg.thresholds)).collect();
                    if !sftp_only {
                        f.push(Finding { severity: Severity::Info, check: "system".into(), text: format!("no shell to check (only SFTP works): {shell_err}") });
                    }
                    f.sort_by(|a, b| b.severity.cmp(&a.severity));
                    rep.status = status_from(&f).into();
                    rep.findings = f;
                    None
                }
                Err(e) => {
                    rep.status = "error".into();
                    rep.error = Some(if sftp_only { format!("SFTP does not work: {e}") } else { format!("no shell and no SFTP: {shell_err}") });
                    return finish(rep);
                }
            }
        }
    };
    if let Some(out) = output {
        let sec = sections(&out);
        let m = parse_metrics(&sec, &rules.backup_paths, &cfg.thresholds, now / 1000);
        let mut f = evaluate(&m, &rules, &cfg.thresholds);
        check_webs(&mut rep);
        f.extend(rep.websites.iter().flat_map(|w| web_findings(w, &cfg.thresholds)));
        if !out.contains("@@end") {
            f.push(Finding { severity: Severity::Info, check: "system".into(), text: "the checks did not all finish in time".into() });
        }
        f.sort_by(|a, b| b.severity.cmp(&a.severity));
        rep.status = status_from(&f).into();
        rep.profiles = profiles_of(&m, host);
        rep.findings = f;
        rep.metrics = Some(m);
    }
    finish(rep)
}

/// Checks websites, a few at a time (with the domain's end date when asked).
pub fn check_websites(urls: &[String], domain_expiry: bool) -> Vec<crate::webcheck::WebResult> {
    let mut results: Vec<Option<crate::webcheck::WebResult>> = vec![None; urls.len()];
    for chunk in (0..urls.len()).collect::<Vec<_>>().chunks(8) {
        let done: Vec<(usize, crate::webcheck::WebResult)> = std::thread::scope(|s| {
            let joins: Vec<_> = chunk
                .iter()
                .map(|&i| {
                    let url = urls[i].clone();
                    s.spawn(move || {
                        let mut r = crate::webcheck::check(&url, Duration::from_secs(10));
                        if domain_expiry {
                            let host = url.split("://").nth(1).unwrap_or(&url).split(['/', ':']).next().unwrap_or("").to_string();
                            if let Some((date, days)) = crate::webcheck::domain_expiry(&host) {
                                r.domain_expires = Some(date);
                                r.domain_days_left = Some(days);
                            }
                        }
                        (i, r)
                    })
                })
                .collect();
            joins.into_iter().filter_map(|j| j.join().ok()).collect()
        });
        for (i, r) in done {
            results[i] = Some(r);
        }
    }
    results.into_iter().flatten().collect()
}

// ----- the tool ----------------------------------------------------------------------------

fn str_list(args: &Value, key: &str) -> Vec<String> {
    match args.get(key) {
        Some(Value::Array(a)) => a.iter().filter_map(|v| v.as_str()).map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect(),
        Some(Value::String(s)) if !s.trim().is_empty() => s.split(',').map(|x| x.trim().to_string()).filter(|x| !x.is_empty()).collect(),
        _ => Vec::new(),
    }
}

/// The hosts an overview (or a command on several hosts) is for: by name,
/// group or tag, else all allowed hosts (without those only checked on
/// request). Unknown names are reported.
pub fn select_hosts(vault: &Vault, settings: &crate::settings::Settings, cfg: Option<&StatusConfig>, names: &[String], group: &str, tags: &[String]) -> (Vec<(Id, Host)>, Vec<String>) {
    let allowed: Vec<(Id, Host)> = vault.hosts().into_iter().filter(|(id, h)| agent::allowed(settings, id) && h.ssh_enabled).collect();
    let mut chosen: Vec<(Id, Host)> = Vec::new();
    let mut unknown = Vec::new();
    for n in names {
        match agent::find_host(vault, settings, n) {
            Ok((id, h)) => {
                if !chosen.iter().any(|(c, _)| *c == id) {
                    chosen.push((id, h));
                }
            }
            Err(e) => unknown.push(e),
        }
    }
    let g = group.trim().to_lowercase();
    if !g.is_empty() || !tags.is_empty() {
        for (id, h) in &allowed {
            let in_group = !g.is_empty() && vault.group_chain(h.group_id.as_deref()).iter().any(|(gid, grp)| grp.label.to_lowercase().contains(&g) || gid.to_lowercase() == g);
            let tagged = tags.iter().any(|t| h.tags.iter().any(|ht| ht.eq_ignore_ascii_case(t)));
            if (in_group || tagged) && !chosen.iter().any(|(c, _)| c == id) {
                chosen.push((id.clone(), h.clone()));
            }
        }
        if !g.is_empty() && chosen.is_empty() && names.is_empty() {
            unknown.push(format!("No allowed host is in a group named like '{group}'."));
        }
    }
    if names.is_empty() && g.is_empty() && tags.is_empty() {
        chosen = allowed.into_iter().filter(|(id, h)| cfg.is_none_or(|c| c.rules_for(vault, id, h).only_on_request != Some(true))).collect();
    }
    (chosen, unknown)
}

pub fn spec() -> Value {
    json!({
        "name": "status_overview",
        "description": "Health overview of many hosts at once (read-only, nothing is changed and nobody is asked): per host one SSH call that reads uptime, load, RAM/swap, kernel, restart needed, disks and inodes, Docker containers (exited, restarting, unhealthy, restarts, image age, no healthcheck, unused images/volumes), failed systemd services, waiting updates (with security), temperatures, SMART/NVMe (only with passwordless sudo, else 'not checkable'), UPS (charge, status, load, watts), gateway/DNS/internet, journal errors/OOM kills/failed SSH logins/fail2ban in 24 h, backup age (Kopia and configured paths) and Home Assistant. Judged with thresholds (disk 85/95 %, temperature 60/70 °C, SMART reallocated/pending > 0, UPS < 90 % or not on mains, ...), each host gets ✅ ok, ⚠️ warning, ❌ error/offline or ⚪ off (hosts that may be off). Each run is saved: 'changes' lists what changed since the last run (disk +4 %, container restarted, rebooted ...), 'trends' says when a disk will be full. Configured websites are checked too (status, time, certificate and domain end). Set it up with status_config.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "hosts": {"type": "array", "items": {"type": "string"}, "description": "Only these hosts (names or ids). Default: all allowed hosts except those set to only_on_request"},
                "group": {"type": "string", "description": "Only the hosts of this group (name)"},
                "tags": {"type": "array", "items": {"type": "string"}, "description": "Only hosts with one of these tags"},
                "checks": {"type": "array", "items": {"type": "string", "enum": ["system", "storage", "docker", "services", "updates", "temperature", "smart", "ups", "network", "logs", "backup", "ha", "http"]}, "description": "Which checks (default all)"},
                "may_be_off": {"type": "array", "items": {"type": "string"}, "description": "Hosts that may be switched off this time (shown ⚪ instead of ❌); lasting rules go to status_config"},
                "timeout_s": {"type": "integer", "description": "Seconds to wait for a host to answer and sign in (default 10)"},
                "compare_last": {"type": "boolean", "description": "Compare with an earlier run and save this one (default true)"},
                "compare_to": {"type": "string", "enum": ["last", "day"], "description": "'last' run (default) or the run closest to 24 hours ago"},
                "websites": {"type": "boolean", "description": "Also check the websites from status_config (default true)"},
                "format": {"type": "string", "enum": ["json", "markdown", "summary"], "description": "json (default, structured), markdown (tables like a report) or summary (one line, e.g. for a push message)"},
                "detail": {"type": "string", "enum": ["auto", "full"], "description": "auto (default): details only where something is wrong; full: everything"}
            }
        }
    })
}

/// Runs status_overview.
pub fn run(env: &ToolEnv, args: &Value) -> ToolOutput {
    let cfg = StatusConfig::load();
    let names = str_list(args, "hosts");
    let tags = str_list(args, "tags");
    let group = args.get("group").and_then(|v| v.as_str()).unwrap_or("");
    let (hosts, unknown) = select_hosts(env.vault, env.settings, Some(&cfg), &names, group, &tags);
    if hosts.is_empty() {
        let why = if unknown.is_empty() { "No hosts are shared with AI yet (Shellport → Settings → AI agents).".to_string() } else { unknown.join(" ") };
        return ToolOutput { text: why, is_error: true };
    }
    let mut checks: BTreeSet<String> = str_list(args, "checks").into_iter().filter(|c| ALL_CHECKS.contains(&c.as_str()) || c == "http").collect();
    if checks.is_empty() {
        checks = ALL_CHECKS.iter().map(|c| c.to_string()).collect();
        checks.insert("http".into());
    }
    let off_names: Vec<String> = str_list(args, "may_be_off");
    let off_ids: Vec<String> = off_names.iter().filter_map(|n| agent::find_host(env.vault, env.settings, n).ok()).map(|(id, _)| id).collect();
    let timeout_s = args.get("timeout_s").and_then(|v| v.as_u64()).unwrap_or(10).clamp(2, 60);
    let compare = args.get("compare_last").and_then(|v| v.as_bool()).unwrap_or(true);
    let day = args.get("compare_to").and_then(|v| v.as_str()) == Some("day");
    let now = now_ms();

    let ctx = HostCtx::of(env);
    let mut reports: Vec<HostReport> = std::thread::scope(|s| {
        let joins: Vec<_> = hosts
            .iter()
            .map(|(id, h)| {
                let (cfg, checks) = (&cfg, &checks);
                let off = off_ids.contains(id);
                s.spawn(move || check_host(ctx, cfg, id, h, checks, timeout_s, off, now))
            })
            .collect();
        joins.into_iter().filter_map(|j| j.join().ok()).collect()
    });
    // global websites
    let web_on = args.get("websites").and_then(|v| v.as_bool()).unwrap_or(true) && checks.contains("http");
    let websites = if web_on && !cfg.http_urls.is_empty() { check_websites(&cfg.http_urls, true) } else { Vec::new() };
    let web_findings_all: Vec<Finding> = websites.iter().flat_map(|w| web_findings(w, &cfg.thresholds)).collect();

    for r in reports.iter_mut() {
        agent::log_action(env.via, &r.name, "status_overview", &format!("{} {}", r.icon, r.status));
        if compare {
            let history = load_history(&r.id);
            if let Some(base) = baseline(&history, now, day) {
                r.changes = changes(base, &r.status, r.metrics.as_ref(), now);
            }
            if let Some(m) = &r.metrics {
                for (mount, days) in disk_trends(&history, m, now) {
                    r.trends.push(format!("disk {mount} full in about {days:.0} days at the current pace"));
                    if days < 14.0 {
                        r.findings.push(Finding { severity: Severity::Warn, check: "storage".into(), text: format!("disk {mount} will be full in about {days:.0} days") });
                        if r.status == "ok" {
                            r.status = "warning".into();
                            r.icon = status_icon("warning").into();
                        }
                    }
                }
            }
            save_snapshot(&r.id, &Snapshot { at: now, status: r.status.clone(), metrics: r.metrics.clone() });
        }
    }
    let format = args.get("format").and_then(|v| v.as_str()).unwrap_or("json");
    let full = args.get("detail").and_then(|v| v.as_str()) == Some("full");
    let text = match format {
        "markdown" => markdown(&reports, &websites, &web_findings_all, &unknown),
        "summary" => summary_line(&reports, &web_findings_all),
        _ => serde_json::to_string_pretty(&json_view(&reports, &websites, &web_findings_all, &unknown, full)).unwrap_or_default(),
    };
    ToolOutput { text, is_error: false }
}

/// Everything worth a warning, the worst first: (host, severity, text).
pub fn problems(reports: &[HostReport], web: &[Finding]) -> Vec<(String, Severity, String)> {
    let mut out = Vec::new();
    for sev in [Severity::Crit, Severity::Warn] {
        for r in reports {
            // a host that could not be checked at all
            let host_sev = match r.status.as_str() {
                "offline" | "error" if r.findings.is_empty() => Some(Severity::Crit),
                "not_checked" => Some(Severity::Warn),
                _ => None,
            };
            if host_sev == Some(sev) {
                out.push((r.name.clone(), sev, r.error.clone().unwrap_or_else(|| r.status.clone())));
            }
            for f in r.findings.iter().filter(|f| f.severity == sev) {
                out.push((r.name.clone(), sev, f.text.clone()));
            }
        }
        for f in web.iter().filter(|f| f.severity == sev) {
            out.push((String::new(), sev, f.text.clone()));
        }
    }
    out
}

fn totals(reports: &[HostReport]) -> BTreeMap<&'static str, usize> {
    let mut t = BTreeMap::new();
    for k in ["ok", "warning", "error", "offline", "off", "not_checked"] {
        t.insert(k, reports.iter().filter(|r| r.status == k).count());
    }
    t
}

pub fn summary_line(reports: &[HostReport], web: &[Finding]) -> String {
    let t = totals(reports);
    let warn = t["warning"] + t["not_checked"] + web.iter().filter(|f| f.severity == Severity::Warn).count();
    let err = t["error"] + t["offline"] + web.iter().filter(|f| f.severity == Severity::Crit).count();
    let changed: usize = reports.iter().map(|r| r.changes.len()).sum();
    let mut s = format!("{} hosts: {warn} ⚠️, {err} ❌, {} ⚪ off", reports.len(), t["off"]);
    if changed > 0 {
        s.push_str(&format!(", {changed} change(s) since the last run"));
    }
    let top: Vec<String> = problems(reports, web).into_iter().map(|(h, _, t)| if h.is_empty() { t } else { format!("{h}: {t}") }).collect();
    if !top.is_empty() {
        s.push_str(&format!(". {}", top.into_iter().take(5).collect::<Vec<_>>().join("; ")));
    }
    s
}

fn json_view(reports: &[HostReport], websites: &[crate::webcheck::WebResult], web: &[Finding], unknown: &[String], full: bool) -> Value {
    let hosts: Vec<Value> = reports
        .iter()
        .map(|r| {
            let mut v = serde_json::to_value(r).unwrap_or(Value::Null);
            if let Some(m) = &r.metrics {
                let mut mv = serde_json::to_value(m).unwrap_or(Value::Null);
                if !full {
                    // the details only where something is wrong
                    if let Some(d) = &m.docker {
                        let bad: Vec<&Container> = d.containers.iter().filter(|c| c.state != "running" || c.health.as_deref() == Some("unhealthy")).collect();
                        let running = d.containers.iter().filter(|c| c.state == "running").count();
                        mv["docker"] = json!({"access": d.access, "running": running, "total": d.containers.len(), "not_running_or_unhealthy": bad, "dangling_images": d.dangling_images, "dangling_volumes": d.dangling_volumes});
                    }
                    if let Some(s) = &m.smart {
                        mv["smart"] = json!({"access": s.access, "disks": s.disks.len(), "worst_temp": s.disks.iter().filter_map(|d| d.temp).fold(None, |a: Option<f64>, t| Some(a.map_or(t, |x| x.max(t))))});
                    }
                    if let Some(t) = mv.get_mut("temps") {
                        *t = json!(m.temps.iter().filter(|t| t.kind != "other").collect::<Vec<_>>());
                    }
                }
                v["metrics"] = mv;
            }
            v
        })
        .collect();
    let priority: Vec<Value> = problems(reports, web).into_iter().map(|(host, sev, text)| json!({"host": host, "severity": sev, "text": text})).collect();
    let ups_power: f64 = reports.iter().filter_map(|r| r.metrics.as_ref()).flat_map(|m| m.ups.iter().filter_map(|u| u.power_w)).sum();
    let mut out = json!({
        "checked_at": format_time(now_ms() / 1000),
        "summary": summary_line(reports, web),
        "totals": totals(reports),
        "changed_since_last_run": reports.iter().any(|r| !r.changes.is_empty()),
        "problems_by_priority": priority,
        "hosts": hosts,
    });
    if !websites.is_empty() {
        out["websites"] = json!(websites);
    }
    if ups_power > 0.0 {
        out["ups_power_w_total"] = json!(ups_power);
    }
    if !unknown.is_empty() {
        out["not_found"] = json!(unknown);
    }
    out
}

/// At most `max` characters, with … when cut.
fn short(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        format!("{}…", s.chars().take(max).collect::<String>().trim_end())
    }
}

fn cell(s: Option<String>) -> String {
    s.unwrap_or_else(|| "–".to_string())
}

/// The overview as tables (one per top group), then the problems.
pub fn markdown(reports: &[HostReport], websites: &[crate::webcheck::WebResult], web: &[Finding], unknown: &[String]) -> String {
    let mut s = String::new();
    let mut groups: Vec<String> = Vec::new();
    for r in reports {
        if !groups.contains(&r.top_group) {
            groups.push(r.top_group.clone());
        }
    }
    for g in &groups {
        s.push_str(&format!("### Overview {}\n\n", if g.is_empty() { "hosts" } else { g }));
        s.push_str("| Host | Status | Uptime | RAM | Disk (max) | Docker | SMART | Temp | Updates | Δ since last run | Note |\n|---|---|---|---|---|---|---|---|---|---|---|\n");
        for r in reports.iter().filter(|r| &r.top_group == g) {
            let m = r.metrics.as_ref();
            let status = match r.status.as_str() {
                "off" => "⚪ off (allowed)".to_string(),
                "offline" => "❌ offline".to_string(),
                "not_checked" => "⚠️ not checked".to_string(),
                _ => r.icon.clone(),
            };
            let uptime = cell(m.and_then(|m| m.uptime_s).map(human_duration));
            let ram = cell(m.and_then(|m| m.ram_used_pct).map(|x| format!("{x:.0} %")));
            let disk = cell(m.and_then(|m| m.disks.iter().map(|d| d.used_pct).fold(None, |a: Option<f64>, x| Some(a.map_or(x, |y| y.max(x))))).map(|x| format!("{x:.0} %")));
            let docker = cell(m.and_then(|m| m.docker.as_ref()).map(|d| {
                if d.access != "ok" {
                    "no access".to_string()
                } else {
                    let run = d.containers.iter().filter(|c| c.state == "running").count();
                    let bad = d.containers.iter().any(|c| c.state != "running" || c.health.as_deref() == Some("unhealthy"));
                    format!("{run}/{} {}", d.containers.len(), if bad { "⚠️" } else { "✅" })
                }
            }));
            let smart = cell(m.and_then(|m| m.smart.as_ref()).map(|sm| match sm.access.as_str() {
                "ok" if sm.disks.is_empty() => "–".to_string(),
                "ok" => if r.findings.iter().any(|f| f.check == "smart" && f.severity == Severity::Crit) { "❌".into() } else { "✅".into() },
                "denied" => "sudo needed".into(),
                _ => "–".into(),
            }));
            let temp = cell(m.and_then(|m| {
                let t = m.temps.iter().filter(|t| t.kind != "other").map(|t| t.celsius).chain(m.smart.iter().flat_map(|s| s.disks.iter().filter_map(|d| d.temp))).fold(None, |a: Option<f64>, x| Some(a.map_or(x, |y| y.max(x))))?;
                Some(format!("{t:.0} °C{}", if r.findings.iter().any(|f| f.check == "temperature" && f.severity >= Severity::Warn) { " ⚠️" } else { "" }))
            }));
            let updates = cell(m.and_then(|m| m.updates.as_ref()).map(|u| match u.security {
                Some(sec) if sec > 0 => format!("{} ({sec} sec)", u.count),
                _ => u.count.to_string(),
            }));
            let delta = r.changes.clone();
            let mut note: Vec<String> = Vec::new();
            if let Some(e) = &r.error {
                if r.status != "ok" {
                    note.push(short(e, 90));
                }
            }
            if m.is_some_and(|m| m.reboot_required) && !delta.iter().any(|d| d.contains("restart needed")) {
                note.push("restart needed".into());
            }
            if r.profiles.iter().any(|p| p == "sftp-only") {
                note.push("SFTP only".into());
            }
            for w in &r.websites {
                note.push(match (w.status, &w.error) {
                    (Some(st), _) => format!("HTTP {st}, {} ms", w.ms.unwrap_or(0)),
                    (_, Some(e)) => format!("HTTP: {}", short(e, 60)),
                    _ => "HTTP ?".into(),
                });
            }
            let cell_of = |v: &[String]| if v.is_empty() { "–".to_string() } else { v.join("; ").replace('|', "/") };
            s.push_str(&format!("| {} | {status} | {uptime} | {ram} | {disk} | {docker} | {smart} | {temp} | {updates} | {} | {} |\n", r.name, cell_of(&delta), cell_of(&note)));
        }
        s.push('\n');
    }
    let t = totals(reports);
    s.push_str(&format!("**Total: {} ⚠️, {} ❌, {} ⚪.**", t["warning"] + t["not_checked"], t["error"] + t["offline"], t["off"]));
    let changed: Vec<String> = reports.iter().flat_map(|r| r.changes.iter().map(move |c| format!("{}: {c}", r.name))).collect();
    if !changed.is_empty() {
        s.push_str(&format!(" Since the last run: {}.", changed.join("; ")));
    }
    s.push_str("\n\n");
    // details only for hosts with something to show (a heading only above a table)
    for r in reports.iter().filter(|r| r.findings.iter().any(|f| f.severity >= Severity::Warn)) {
        let Some(m) = &r.metrics else { continue };
        let before = s.len();
        if r.findings.iter().any(|f| f.check == "storage") && !m.disks.is_empty() {
            s.push_str("| Mount | Used | Size | Inodes |\n|---|---|---|---|\n");
            for d in &m.disks {
                s.push_str(&format!("| {} | {:.0} % | {} | {} |\n", d.mount, d.used_pct, human_size(d.size_gb), d.inodes_pct.map(|i| format!("{i:.0} %")).unwrap_or_else(|| "–".into())));
            }
            s.push('\n');
        }
        if let Some(d) = m.docker.as_ref().filter(|_| r.findings.iter().any(|f| f.check == "docker" && f.severity >= Severity::Warn)) {
            s.push_str("| Container | State | Status | Restarts |\n|---|---|---|---|\n");
            for c in d.containers.iter().filter(|c| c.state != "running" || c.health.as_deref() == Some("unhealthy")) {
                s.push_str(&format!("| {} | {} | {} | {} |\n", c.name, c.state, c.status.replace('|', "/"), c.restarts.map(|x| x.to_string()).unwrap_or_else(|| "–".into())));
            }
            s.push('\n');
        }
        if let Some(sm) = m.smart.as_ref().filter(|_| r.findings.iter().any(|f| f.check == "smart" && f.severity >= Severity::Warn)) {
            s.push_str("| Disk | Health | Temp | Reallocated | Pending | Used |\n|---|---|---|---|---|---|\n");
            for d in &sm.disks {
                s.push_str(&format!(
                    "| {} {} | {} | {} | {} | {} | {} |\n",
                    d.device,
                    d.model,
                    match d.passed { Some(true) => "PASSED", Some(false) => "FAILED", None => "?" },
                    d.temp.map(|t| format!("{t:.0} °C")).unwrap_or_else(|| "–".into()),
                    d.reallocated.map(|x| x.to_string()).unwrap_or_else(|| "–".into()),
                    d.pending.map(|x| x.to_string()).unwrap_or_else(|| "–".into()),
                    d.used_pct.map(|x| format!("{x} %")).unwrap_or_else(|| "–".into())
                ));
            }
            s.push('\n');
        }
        if s.len() > before {
            s.insert_str(before, &format!("#### {}\n\n", r.name));
        }
    }
    // the blocks below the table
    if !websites.is_empty() {
        s.push_str("**Websites**\n\n| Address | HTTP | Time | Certificate | Domain |\n|---|---|---|---|---|\n");
        for w in websites {
            s.push_str(&format!(
                "| {} | {} | {} | {} | {} |\n",
                w.url,
                w.status.map(|x| x.to_string()).unwrap_or_else(|| w.error.clone().unwrap_or_else(|| "?".into())),
                w.ms.map(|x| format!("{x} ms")).unwrap_or_else(|| "–".into()),
                w.cert_days_left.map(|d| format!("{d} days{}", if w.cert_problem.is_some() { " ❌" } else { "" })).unwrap_or_else(|| "–".into()),
                w.domain_days_left.map(|d| format!("{d} days")).unwrap_or_else(|| "–".into())
            ));
        }
        s.push('\n');
    }
    let ups: Vec<String> = reports
        .iter()
        .filter_map(|r| Some((r, r.metrics.as_ref()?)))
        .flat_map(|(r, m)| {
            m.ups.iter().map(move |u| {
                format!(
                    "- {} on {}: {}, battery {}, load {}, {} remaining{}",
                    u.name,
                    r.name,
                    if u.status.is_empty() { "?" } else { &u.status },
                    u.charge_pct.map(|c| format!("{c:.0} %")).unwrap_or_else(|| "?".into()),
                    u.load_pct.map(|c| format!("{c:.0} %")).unwrap_or_else(|| "?".into()),
                    u.runtime_min.map(|c| format!("{c:.0} min")).unwrap_or_else(|| "?".into()),
                    u.power_w.map(|w| format!(", about {w:.0} W")).unwrap_or_default()
                )
            })
        })
        .collect();
    if !ups.is_empty() {
        s.push_str(&format!("**UPS**\n\n{}\n\n", ups.join("\n")));
    }
    let backups: Vec<String> = reports
        .iter()
        .filter_map(|r| Some((r, r.metrics.as_ref()?)))
        .flat_map(|(r, m)| m.backups.iter().map(move |b| format!("- {} ({}): {}", b.name, r.name, b.age_hours.map(|a| format!("{a:.0} h ago{}", if a > b.max_age_hours { " ⚠️" } else { "" })).unwrap_or_else(|| "nothing found ⚠️".into()))))
        .collect();
    if !backups.is_empty() {
        s.push_str(&format!("**Backups**\n\n{}\n\n", backups.join("\n")));
    }
    let logs: Vec<String> = reports
        .iter()
        .filter_map(|r| Some((r, r.metrics.as_ref()?.logs.as_ref()?)))
        .filter(|(_, l)| l.errors_24h.unwrap_or(0) + l.oom_kills_24h.unwrap_or(0) + l.ssh_failed_logins_24h.unwrap_or(0) + l.fail2ban_banned_now.unwrap_or(0) > 0)
        .map(|(r, l)| {
            let top: String = l.top_errors.iter().map(|t| format!("\n  - {}", t.replace('|', "/"))).collect();
            format!(
                "- {}: {} errors, {} OOM kills, {} failed SSH logins{}{}{top}",
                r.name,
                l.errors_24h.unwrap_or(0),
                l.oom_kills_24h.unwrap_or(0),
                l.ssh_failed_logins_24h.unwrap_or(0),
                l.fail2ban_banned_now.map(|b| format!(", fail2ban {b} banned")).unwrap_or_default(),
                if l.limited { " (own journal only)" } else { "" }
            )
        })
        .collect();
    if !logs.is_empty() {
        s.push_str(&format!("**Logs 24 h**\n\n{}\n\n", logs.join("\n")));
    }
    let trends: Vec<String> = reports.iter().flat_map(|r| r.trends.iter().map(move |t| format!("- {}: {t}", r.name))).collect();
    if !trends.is_empty() {
        s.push_str(&format!("**Trend**\n\n{}\n\n", trends.join("\n")));
    }
    let list: Vec<String> = problems(reports, web)
        .into_iter()
        .map(|(h, sev, t)| {
            let icon = if sev == Severity::Crit { "❌" } else { "⚠️" };
            if h.is_empty() {
                format!("- {icon} {t}")
            } else {
                format!("- {icon} **{h}**: {t}")
            }
        })
        .collect();
    s.push_str("**Problems & recommendations**\n\n");
    if list.is_empty() {
        s.push_str("- nothing to do\n");
    } else {
        s.push_str(&list.join("\n"));
        s.push('\n');
    }
    if !unknown.is_empty() {
        s.push_str(&format!("\nNot found: {}\n", unknown.join(" ")));
    }
    s
}

// ----- status_config --------------------------------------------------------------------

pub fn config_spec() -> Value {
    json!({
        "name": "status_config",
        "description": "Read or change how status_overview judges the hosts (kept on this computer, no host is touched). Per host or group (by name): may_be_off (shown ⚪ off instead of ❌ offline, e.g. a Pi or school machines that are often off), only_on_request (left out of the default overview), ignore_containers (stopped on purpose), required_services (systemd services that must be active), ignore_services (failed services that do not matter, also with a * at the end like \"krb5-*\"), ups ([\"name@host\"] when upsc -l on the host finds none), http_urls (websites of that host), backup_paths ([{name, path, max_age_hours}]: the newest file under the path is the last backup), profile (\"sftp-only\" for hosts without a shell), skip_checks. Also global http_urls (websites checked with every overview) and thresholds (disk_warn 85, disk_crit 95, temp_warn 60, temp_crit 70, ups_charge_warn 90, ram_warn 90, backup_max_age_hours 26, cert_warn_days 14, image_age_days 180). The host tag 'may-be-off' also marks a host that may be off. Decide with the person what fits; set changes the given fields only (null removes a field or a host's entry).",
        "inputSchema": {
            "type": "object",
            "properties": {
                "action": {"type": "string", "enum": ["get", "set"], "description": "get (default) or set"},
                "hosts": {"type": "object", "description": "set: {\"<host name>\": {\"may_be_off\": true, \"ignore_containers\": [\"x\"], ...} or null}"},
                "groups": {"type": "object", "description": "set: {\"<group name>\": {\"may_be_off\": true, \"only_on_request\": true} or null}"},
                "http_urls": {"type": "array", "items": {"type": "string"}, "description": "set: the global websites (replaces the list)"},
                "thresholds": {"type": "object", "description": "set: the thresholds to change, e.g. {\"disk_warn\": 80}"}
            }
        }
    })
}

/// RFC 7386: `patch` onto `target` (null removes).
pub fn merge_patch(target: &mut Value, patch: &Value) {
    if let Value::Object(p) = patch {
        if !target.is_object() {
            *target = json!({});
        }
        let t = target.as_object_mut().expect("an object");
        for (k, v) in p {
            if v.is_null() {
                t.remove(k);
            } else {
                merge_patch(t.entry(k.clone()).or_insert(Value::Null), v);
            }
        }
    } else {
        *target = patch.clone();
    }
}

fn find_group(vault: &Vault, name: &str) -> Result<Id, String> {
    let n = name.trim().to_lowercase();
    let groups = vault.groups();
    if let Some((id, _)) = groups.iter().find(|(id, g)| g.label.to_lowercase() == n || id.to_lowercase() == n) {
        return Ok(id.clone());
    }
    let partial: Vec<&(Id, Group)> = groups.iter().filter(|(_, g)| g.label.to_lowercase().contains(&n)).collect();
    match partial.len() {
        1 => Ok(partial[0].0.clone()),
        0 => Err(format!("No group named '{name}'.")),
        _ => Err(format!("'{name}' matches several groups; be more specific.")),
    }
}

/// The config with names next to the ids, for the agent.
fn config_view(cfg: &StatusConfig, vault: &Vault) -> Value {
    let hosts: serde_json::Map<String, Value> = cfg.hosts.iter().map(|(id, r)| (vault.host(id).map(|h| h.display_label().to_string()).unwrap_or_else(|| format!("(removed host {id})")), serde_json::to_value(r).unwrap_or(Value::Null))).collect();
    let groups: serde_json::Map<String, Value> = cfg.groups.iter().map(|(id, r)| (vault.group(id).map(|g| g.label.clone()).unwrap_or_else(|| format!("(removed group {id})")), serde_json::to_value(r).unwrap_or(Value::Null))).collect();
    let tagged: Vec<String> = vault.hosts().into_iter().filter(|(_, h)| h.tags.iter().any(|t| t.eq_ignore_ascii_case(MAY_BE_OFF_TAG))).map(|(_, h)| h.display_label().to_string()).collect();
    json!({"thresholds": cfg.thresholds, "hosts": hosts, "groups": groups, "http_urls": cfg.http_urls, "hosts_tagged_may_be_off": tagged})
}

pub fn run_config(env: &ToolEnv, args: &Value) -> ToolOutput {
    let mut cfg = StatusConfig::load();
    let action = args.get("action").and_then(|v| v.as_str()).unwrap_or("get");
    if action != "set" {
        return ToolOutput { text: serde_json::to_string_pretty(&config_view(&cfg, env.vault)).unwrap_or_default(), is_error: false };
    }
    let err = |e: String| ToolOutput { text: e, is_error: true };
    let mut changed: Vec<String> = Vec::new();
    if let Some(Value::Object(hosts)) = args.get("hosts") {
        for (name, patch) in hosts {
            let (id, h) = match agent::find_host(env.vault, env.settings, name) {
                Ok(x) => x,
                Err(e) => return err(e),
            };
            if patch.is_null() {
                cfg.hosts.remove(&id);
            } else {
                let mut cur = serde_json::to_value(cfg.hosts.get(&id).cloned().unwrap_or_default()).unwrap_or(json!({}));
                merge_patch(&mut cur, patch);
                let rules: HostRules = match serde_json::from_value(cur) {
                    Ok(r) => r,
                    Err(e) => return err(format!("{name}: {e}")),
                };
                if let Err(e) = rules.validate() {
                    return err(format!("{name}: {e}"));
                }
                cfg.hosts.insert(id, rules);
            }
            changed.push(h.display_label().to_string());
        }
    }
    if let Some(Value::Object(groups)) = args.get("groups") {
        for (name, patch) in groups {
            let id = match find_group(env.vault, name) {
                Ok(x) => x,
                Err(e) => return err(e),
            };
            if patch.is_null() {
                cfg.groups.remove(&id);
            } else {
                let mut cur = serde_json::to_value(cfg.groups.get(&id).cloned().unwrap_or_default()).unwrap_or(json!({}));
                merge_patch(&mut cur, patch);
                let rules: HostRules = match serde_json::from_value(cur) {
                    Ok(r) => r,
                    Err(e) => return err(format!("{name}: {e}")),
                };
                if let Err(e) = rules.validate() {
                    return err(format!("{name}: {e}"));
                }
                cfg.groups.insert(id, rules);
            }
            changed.push(format!("group {name}"));
        }
    }
    if let Some(urls) = args.get("http_urls") {
        let list: Vec<String> = str_list(&json!({"x": urls}), "x");
        for u in &list {
            if let Err(e) = valid_url(u) {
                return err(e);
            }
        }
        cfg.http_urls = list;
        changed.push("websites".into());
    }
    if let Some(t) = args.get("thresholds").filter(|t| t.is_object()) {
        let mut cur = serde_json::to_value(&cfg.thresholds).unwrap_or(json!({}));
        merge_patch(&mut cur, t);
        cfg.thresholds = match serde_json::from_value(cur) {
            Ok(x) => x,
            Err(e) => return err(format!("thresholds: {e}")),
        };
        changed.push("thresholds".into());
    }
    if changed.is_empty() {
        return err("Nothing to set: give hosts, groups, http_urls or thresholds.".into());
    }
    if let Err(e) = cfg.save() {
        return err(format!("The settings could not be saved: {e}"));
    }
    agent::log_action(env.via, "", "status_config set", &changed.join(", "));
    ToolOutput { text: format!("Saved ({}).\n{}", changed.join(", "), serde_json::to_string_pretty(&config_view(&cfg, env.vault)).unwrap_or_default()), is_error: false }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "@@meta\nuid=1000\n@@system\nhostname=nas\nkernel=6.8.0-45-generic\narch=x86_64\nos=Ubuntu 24.04.1 LTS\nuptime=3542400.12\nload=0.52 0.48 0.40\ncpus=4\nreboot_required=1\nreboot_pkgs=linux-image-6.8.0-48-generic \nmem=MemTotal:       16314420 kB\nmem=MemAvailable:    6200000 kB\nmem=SwapTotal:       2097148 kB\nmem=SwapFree:        2097148 kB\n@@storage\nFilesystem     Type     1024-blocks      Used Available Capacity Mounted on\n/dev/sda2      ext4       102626232  89000000  8379000      92% /\ntmpfs          tmpfs        1631444      2000  1629444       1% /run\n/dev/md0       ext4      3844640564 1500000000 2149000000   42% /mnt/data pool\noverlay        overlay    102626232  89000000  8379000      92% /var/lib/docker/overlay2/abc/merged\n/dev/loop3     ext4          409600    380000    29600      93% /opt/image\n@@inodes\nFilesystem       Inodes   IUsed    IFree IUse% Mounted on\n/dev/sda2       6553600  300000  6253600     5% /\n@@readonly\n/opt/image\n@@docker\naccess=ok\nc|web|running|Up 3 days (healthy)|nginx:1.27\nc|old|exited|Exited (137) 2 hours ago|alpine\nc|db|running|Up 3 days (unhealthy)|postgres:16\ni|/web|0|hc|2026-11-17T10:00:00.1Z|sha256:aaa|0\ni|/old|0|nohc|2026-11-10T10:00:00Z|sha256:bbb|137\ni|/db|3|hc|2026-11-17T10:00:00Z|sha256:ccc|0\nm|sha256:aaa|2026-01-01T00:00:00Z\ndangling_images=4\ndangling_volumes=0\n@@services\nstate=degraded\nfailed=● nginx.service loaded failed failed A high performance web server\nfailed=krb5-kdc.service loaded failed failed Kerberos 5 KDC\nreq=sshd active\nreq=cron inactive\n@@updates\nmanager=apt\ncount=5\nsecurity=2\nlists_age=3600\n@@temperature\nzone|x86_pkg_temp|61000\nhwmon|nvme|38900\nhwmon|acpitz|27800\n@@smart\naccess=ok\njson|/dev/sda|{\"model_name\":\"WDC WD40\",\"smart_status\":{\"passed\":true},\"temperature\":{\"current\":41},\"ata_smart_attributes\":{\"table\":[{\"id\":5,\"raw\":{\"value\":8}},{\"id\":197,\"raw\":{\"value\":0}}]}}\njson|/dev/nvme0|{\"smart_status\":{\"passed\":true},\"nvme_smart_health_information_log\":{\"percentage_used\":3,\"media_errors\":0,\"temperature\":39}}\n@@ups\nups=eaton\nbattery.charge: 85\nbattery.runtime: 1800\nups.status: OB DISCHRG\nups.load: 20\nups.realpower.nominal: 500\n@@network\ngateway=192.168.1.1\ngateway_rc=0\ngateway_ms=0.42\ndns=ok\ninternet_http=301\n@@logs\nlimited=0\nerrors=12\ntop=9 systemd: Failed to start isnsdd.service - iSNS daemon.\ntop=3 kernel: ACPI Error: AE_NOT_FOUND, While resolving a named reference package element - LNKN (N)\noom=1\nssh_failed=3\nf2b_now=sshd 2\nf2b_total=sshd 40\n@@backup\nkopia=2026-11-18T03:00:00.123Z\npath|0|\n@@end\n";

    fn now() -> i64 {
        parse_iso_secs("2026-11-20T08:00:00Z").unwrap()
    }

    fn parsed() -> Metrics {
        let paths = vec![BackupPath { name: "Veeam".into(), path: "/mnt/veeam".into(), max_age_hours: None }];
        parse_metrics(&sections(SAMPLE), &paths, &Thresholds::default(), now())
    }

    #[test]
    fn the_scripts_output_is_read() {
        let m = parsed();
        assert_eq!(m.hostname, "nas");
        assert_eq!(m.uptime_s, Some(3_542_400));
        assert!(m.reboot_required && m.reboot_packages.contains("linux-image"));
        assert_eq!(m.ram_used_pct, Some(62.0));
        assert_eq!(m.swap_used_pct, Some(0.0));
        // tmpfs and the Docker overlay are left out, a mount point with a space is kept whole
        assert_eq!(m.disks.iter().map(|d| d.mount.as_str()).collect::<Vec<_>>(), vec!["/", "/mnt/data pool"]);
        assert_eq!(m.disks[0].used_pct, 92.0);
        assert_eq!(m.disks[0].inodes_pct, Some(5.0));
        let d = m.docker.as_ref().unwrap();
        assert_eq!(d.containers.len(), 3);
        assert_eq!(d.containers[1].exit_code, Some(137));
        assert_eq!(d.containers[2].health.as_deref(), Some("unhealthy"));
        assert_eq!(d.containers[2].restarts, Some(3));
        assert_eq!(d.containers[0].image_age_days, Some(323));
        assert_eq!(m.failed_services.as_deref(), Some(&["nginx.service".to_string(), "krb5-kdc.service".to_string()][..]));
        assert_eq!(m.required_inactive, vec!["cron (inactive)"]);
        assert_eq!(m.updates.as_ref().unwrap().security, Some(2));
        assert_eq!(m.temps.iter().find(|t| t.kind == "cpu").unwrap().celsius, 61.0);
        assert_eq!(m.temps.iter().find(|t| t.kind == "disk").unwrap().celsius, 38.9);
        let s = m.smart.as_ref().unwrap();
        assert_eq!(s.disks[0].reallocated, Some(8));
        assert_eq!(s.disks[1].used_pct, Some(3));
        assert_eq!(s.disks[1].temp, Some(39.0));
        assert_eq!(m.ups[0].power_w, Some(100.0));
        assert_eq!(m.ups[0].runtime_min, Some(30.0));
        assert_eq!(m.network.as_ref().unwrap().internet_ok, Some(true));
        let l = m.logs.as_ref().unwrap();
        assert_eq!((l.errors_24h, l.oom_kills_24h, l.fail2ban_banned_now), (Some(12), Some(1), Some(2)));
        assert_eq!(l.top_errors.len(), 2);
        assert_eq!(l.top_errors[0], "9× systemd: Failed to start isnsdd.service - iSNS daemon.");
        assert_eq!(m.backups.len(), 2);
        assert_eq!(m.backups[0].age_hours, Some(53.0));
        assert_eq!(m.backups[1].age_hours, None);
    }

    #[test]
    fn kopia_without_a_repository_is_a_note_not_a_warning() {
        let out = "@@meta\nuid=1000\n@@backup\nkopia=not-connected\n@@end\n";
        let m = parse_metrics(&sections(out), &[], &Thresholds::default(), now());
        assert!(m.backups.is_empty());
        let f = evaluate(&m, &HostRules::default(), &Thresholds::default());
        assert_eq!(f.len(), 1);
        assert_eq!(f[0].severity, Severity::Info);
        assert!(f[0].text.contains("backup_paths"));
    }

    #[test]
    fn findings_follow_the_thresholds() {
        let m = parsed();
        let rules = HostRules { ignore_containers: vec!["old".into()], ignore_services: vec!["krb5-*".into()], ..Default::default() };
        let f = evaluate(&m, &rules, &Thresholds::default());
        assert!(f.iter().any(|x| x.text.contains("most often: 9× systemd: Failed to start isnsdd")), "{f:?}");
        assert!(!f.iter().any(|x| x.text.contains("krb5")), "krb5-* ignored on purpose");
        let has = |sev: Severity, part: &str| f.iter().any(|x| x.severity == sev && x.text.contains(part));
        assert!(has(Severity::Warn, "disk / 92 %"), "{f:?}");
        assert!(has(Severity::Crit, "8 reallocated"));
        assert!(has(Severity::Warn, "x86_pkg_temp at 61"));
        assert!(has(Severity::Warn, "db is unhealthy"));
        assert!(!f.iter().any(|x| x.text.contains("container old")), "ignored on purpose");
        assert!(has(Severity::Warn, "not on mains"));
        assert!(has(Severity::Warn, "battery at 85"));
        assert!(has(Severity::Warn, "failed services: nginx.service"));
        assert!(has(Severity::Crit, "cron (inactive)"));
        assert!(has(Severity::Warn, "out-of-memory"));
        assert!(has(Severity::Warn, "Kopia"));
        assert!(has(Severity::Warn, "Veeam: nothing found"));
        assert!(has(Severity::Warn, "restart needed"));
        assert!(has(Severity::Info, "5 update(s) waiting, 2 security"));
        assert_eq!(f[0].severity, Severity::Crit, "the worst first");
        assert_eq!(status_from(&f), "error");
        assert_eq!(status_from(&[]), "ok");
    }

    #[test]
    fn the_script_has_only_the_checks_asked_for_and_quotes_paths() {
        let o = ProbeOptions { checks: ["system", "backup"].iter().map(|s| s.to_string()).collect(), sudo: false, required_services: vec!["nginx".into(), "bad;rm".into()], backup_paths: vec![BackupPath { name: "x".into(), path: "/mnt/it's here".into(), max_age_hours: None }], ups: vec!["eaton@10.0.0.15".into(), "bad;x".into()] };
        let s = probe_script(&o);
        assert!(s.contains("@@system") && s.contains("@@backup") && !s.contains("@@docker") && !s.contains("@@smart"));
        assert!(s.contains("SP_SUDO=0") && s.contains("SP_REQ='nginx'"), "an odd service name is dropped");
        assert!(s.contains("newest '/mnt/it'\\''s here'"));
        assert!(s.contains("SP_UPS='eaton@10.0.0.15'"), "an odd UPS name is dropped");
        assert!(s.ends_with("echo \"@@end\"\n"));
        let all = ProbeOptions { checks: ALL_CHECKS.iter().map(|s| s.to_string()).collect(), sudo: true, required_services: vec![], backup_paths: vec![], ups: vec![] };
        let s = probe_script(&all);
        for c in ALL_CHECKS {
            assert!(s.contains(&format!("echo \"@@{c}\"")), "{c}");
        }
        // nothing that changes a host
        for bad in ["rm ", "prune", "systemctl restart", "docker restart", "apt-get", "apt update", " > /"] {
            assert!(!s.contains(bad), "{bad}");
        }
    }

    /// The script really runs in a POSIX shell and its output is read (on
    /// this machine, as a stand-in for a host).
    #[cfg(unix)]
    #[test]
    fn the_script_runs_in_sh() {
        let all = ProbeOptions { checks: ["system", "storage", "services", "temperature", "network", "logs"].iter().map(|s| s.to_string()).collect(), sudo: false, required_services: vec![], backup_paths: vec![], ups: vec![] };
        let out = std::process::Command::new("sh").arg("-c").arg(probe_script(&all)).output().unwrap();
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(text.contains("@@meta") && text.contains("@@end"), "{text}");
        let m = parse_metrics(&sections(&text), &[], &Thresholds::default(), now());
        assert!(m.uptime_s.is_some() && !m.kernel.is_empty(), "{text}");
        assert!(m.ram_used_pct.is_some());
    }

    #[test]
    fn changes_and_trends_are_found() {
        let m = parsed();
        let day = 86_400_000;
        let now_ms = now() * 1000;
        let mut prev = m.clone();
        prev.uptime_s = Some(1_000);
        prev.disks[0].used_pct = 88.0;
        prev.reboot_required = false;
        if let Some(d) = prev.docker.as_mut() {
            d.containers[0].started_at = "2026-11-01T00:00:00Z".into();
            d.containers[1].state = "running".into();
            d.containers.push(Container { name: "gone".into(), state: "running".into(), ..Default::default() });
        }
        let snap = Snapshot { at: now_ms - day, status: "ok".into(), metrics: Some(prev) };
        let c = changes(&snap, "error", Some(&m), now_ms);
        let has = |p: &str| c.iter().any(|x| x.contains(p));
        assert!(has("status ✅ → ❌"), "{c:?}");
        assert!(has("disk / +4 %"), "{c:?}");
        assert!(has("container web restarted"));
        assert!(has("container old: running → exited"));
        assert!(has("container gone is gone"));
        assert!(has("new: restart needed"));
        assert!(!has("restarted (up"), "uptime grew, no reboot: {c:?}");
        let mut rebooted = m.clone();
        rebooted.uptime_s = Some(600);
        let mut before = m.clone();
        before.uptime_s = Some(3_000_000);
        let c = changes(&Snapshot { at: now_ms - day, status: "ok".into(), metrics: Some(before) }, "ok", Some(&rebooted), now_ms);
        assert!(c.iter().any(|x| x.starts_with("restarted (up for 10 min)")), "{c:?}");
        // a disk growing by 1 % a day from 85 % is full in about 8 days
        let hist: Vec<Snapshot> = (1..=5)
            .map(|i| {
                let mut x = m.clone();
                x.disks[0].used_pct = 92.0 - i as f64;
                Snapshot { at: now_ms - i * day, status: "ok".into(), metrics: Some(x) }
            })
            .collect();
        let t = disk_trends(&hist, &m, now_ms);
        assert_eq!(t, vec![("/".to_string(), 8.0)]);
        assert_eq!(baseline(&hist, now_ms, false).unwrap().at, now_ms - 5 * day, "the last one saved");
        assert_eq!(baseline(&hist, now_ms, true).unwrap().at, now_ms - day);
    }

    #[test]
    fn rules_come_from_groups_tags_and_the_host() {
        let mut v = Vault::empty();
        let g = v.put(None, ItemData::Group(Group { label: "Schoul".into(), ..Default::default() }));
        let h = v.put(None, ItemData::Host(Host { label: "SysOP".into(), address: "10.1.0.5".into(), group_id: Some(g.clone()), ..Default::default() }));
        let pi = v.put(None, ItemData::Host(Host { label: "pi".into(), address: "10.0.0.16".into(), tags: vec!["may-be-off".into()], ..Default::default() }));
        let mut cfg = StatusConfig::default();
        cfg.groups.insert(g.clone(), HostRules { may_be_off: Some(true), only_on_request: Some(true), ignore_containers: vec!["a".into()], ..Default::default() });
        cfg.hosts.insert(h.clone(), HostRules { only_on_request: Some(false), ignore_containers: vec!["b".into()], ..Default::default() });
        let r = cfg.rules_for(&v, &h, v.host(&h).unwrap());
        assert_eq!(r.may_be_off, Some(true));
        assert_eq!(r.only_on_request, Some(false), "the host wins over its group");
        assert_eq!(r.ignore_containers, vec!["a", "b"]);
        assert_eq!(cfg.rules_for(&v, &pi, v.host(&pi).unwrap()).may_be_off, Some(true), "from the tag");
        let s = crate::settings::Settings { agent_all_hosts: true, ..Default::default() };
        let (all, _) = select_hosts(&v, &s, Some(&cfg), &[], "", &[]);
        assert_eq!(all.len(), 2);
        cfg.hosts.remove(&h);
        let (all, _) = select_hosts(&v, &s, Some(&cfg), &[], "", &[]);
        assert_eq!(all.len(), 1, "the school host only on request");
        let (school, _) = select_hosts(&v, &s, Some(&cfg), &[], "schoul", &[]);
        assert_eq!(school.len(), 1);
        assert!(HostRules { required_services: vec!["x; rm".into()], ..Default::default() }.validate().is_err());
        assert!(HostRules { backup_paths: vec![BackupPath { path: "relative".into(), ..Default::default() }], ..Default::default() }.validate().is_err());
        assert!(HostRules { http_urls: vec!["https://quiz.example.org".into()], ..Default::default() }.validate().is_ok());
        let mut t = json!({"a": 1, "b": {"c": 2}});
        merge_patch(&mut t, &json!({"a": null, "b": {"d": 3}}));
        assert_eq!(t, json!({"b": {"c": 2, "d": 3}}));
    }

    #[test]
    fn the_report_reads_like_the_example() {
        let m = parsed();
        let rules = HostRules::default();
        let f = evaluate(&m, &rules, &Thresholds::default());
        let rep = HostReport { id: "1".into(), name: "NAS".into(), group: "Homelab".into(), status: status_from(&f).into(), icon: "❌".into(), profiles: vec![], error: None, findings: f, changes: vec!["disk / +1 %".into()], trends: vec![], websites: vec![], metrics: Some(m), top_group: "Homelab".into() };
        let off = HostReport { id: "2".into(), name: "NUT Server 2".into(), group: "Homelab".into(), status: "off".into(), icon: "⚪".into(), profiles: vec![], error: Some("does not answer".into()), findings: vec![], changes: vec![], trends: vec![], websites: vec![], metrics: None, top_group: "Homelab".into() };
        let md = markdown(&[rep.clone(), off.clone()], &[], &[], &[]);
        assert!(md.contains("### Overview Homelab"), "{md}");
        assert!(md.contains("| NAS | ❌ | 41 d | 62 % | 92 % | 2/3 ⚠️ | ❌ | 61 °C ⚠️ | 5 (2 sec) |"), "{md}");
        assert!(md.contains("| NUT Server 2 | ⚪ off (allowed) |"), "{md}");
        assert!(md.contains("| disk / +1 % | restart needed |"), "changes and notes apart: {md}");
        assert!(md.contains("| – | does not answer |"), "the error is a note: {md}");
        assert!(md.contains("#### NAS\n\n| Mount |"), "{md}");
        assert!(md.contains("  - 9× systemd: Failed to start isnsdd"), "the top errors under Logs: {md}");
        // a host whose only warning has no table gets no empty heading
        let mut quiet = parsed();
        quiet.disks.clear();
        quiet.docker = None;
        quiet.smart = None;
        let f2 = vec![Finding { severity: Severity::Warn, check: "system".into(), text: "restart needed".into() }];
        let r2 = HostReport { id: "3".into(), name: "GameServer".into(), group: String::new(), status: "warning".into(), icon: "⚠️".into(), profiles: vec![], error: None, findings: f2, changes: vec![], trends: vec![], websites: vec![], metrics: Some(quiet), top_group: String::new() };
        assert!(!markdown(&[r2], &[], &[], &[]).contains("#### GameServer"));
        assert!(md.contains("**Total: 0 ⚠️, 1 ❌, 1 ⚪.**"), "{md}");
        assert!(md.contains("**UPS**") && md.contains("about 100 W"));
        let line = summary_line(&[rep, off], &[]);
        assert!(line.starts_with("2 hosts: 0 ⚠️, 1 ❌, 1 ⚪ off, 1 change(s)"), "{line}");
    }
}
