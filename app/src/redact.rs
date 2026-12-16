//! Hides secrets in text an AI agent reads (files, logs, job output): values
//! of keys that name a password, token or key, private key blocks, bearer
//! tokens, passwords inside URLs and well-known token shapes. What is hidden
//! becomes `[redacted]`, so an agent can tell that something was there.

use regex::Regex;
use std::sync::OnceLock;

pub const MARK: &str = "[redacted]";

struct Rules {
    pem: Regex,
    key_value: Regex,
    bearer: Regex,
    url_password: Regex,
    tokens: Regex,
}

fn rules() -> &'static Rules {
    static R: OnceLock<Rules> = OnceLock::new();
    R.get_or_init(|| Rules {
        pem: Regex::new(r"(?s)(-----BEGIN [A-Z0-9 ]*PRIVATE KEY-----).*?(-----END [A-Z0-9 ]*PRIVATE KEY-----)").unwrap(),
        // KEY=value, key: value, "key": "value" (YAML, .env, JSON, INI)
        key_value: Regex::new(
            r#"(?im)^(?P<pre>[ \t]*(?:export[ \t]+)?["']?[A-Za-z0-9_.\-]*(?:passw(?:or)?d|passwd|pwd|secret|token|api[_\-]?key|apikey|private[_\-]?key|access[_\-]?key|client[_\-]?secret|credentials?|auth[_\-]?key)[A-Za-z0-9_.\-]*["']?[ \t]*[:=][ \t]*)(?P<val>[^\r\n]*)$"#,
        )
        .unwrap(),
        bearer: Regex::new(r"(?i)\b(bearer|token)[ \t]+[A-Za-z0-9\-._~+/]{12,}=*").unwrap(),
        url_password: Regex::new(r"(?i)\b([a-z][a-z0-9+.\-]*://[^/\s:@]+:)([^@\s/]+)(@)").unwrap(),
        tokens: Regex::new(r"\b(?:gh[pousr]_[A-Za-z0-9]{30,}|github_pat_[A-Za-z0-9_]{30,}|glpat-[A-Za-z0-9\-_]{20,}|sk-(?:ant-)?[A-Za-z0-9\-_]{20,}|xox[abprs]-[A-Za-z0-9\-]{10,}|AKIA[0-9A-Z]{16})\b").unwrap(),
    })
}

/// A value that is no secret itself: empty, a reference to a variable or a
/// file, or a yes/no word.
fn harmless(value: &str) -> bool {
    let v = value.trim().trim_end_matches([',', ';']).trim_matches(|c| c == '"' || c == '\'').trim();
    if v.is_empty() || v.starts_with('$') || v.starts_with("${") || v.starts_with('/') || v.starts_with("!") || v == MARK {
        return true;
    }
    matches!(v.to_ascii_lowercase().as_str(), "true" | "false" | "yes" | "no" | "on" | "off" | "none" | "null" | "~" | "required" | "optional" | "{" | "[" | "|" | ">")
}

/// The text with its secrets hidden.
pub fn redact(text: &str) -> String {
    let r = rules();
    let mut out = r.pem.replace_all(text, format!("$1\n{MARK}\n$2").as_str()).into_owned();
    out = r
        .key_value
        .replace_all(&out, |c: &regex::Captures| {
            let val = &c["val"];
            if harmless(val) {
                c[0].to_string()
            } else {
                // keep a closing quote and comma so JSON stays readable
                let tail = if val.trim_end().ends_with("\",") {
                    "\","
                } else if val.trim_end().ends_with('"') && val.trim_start().starts_with('"') {
                    "\""
                } else if val.trim_end().ends_with(',') {
                    ","
                } else {
                    ""
                };
                let head = if val.trim_start().starts_with('"') { "\"" } else { "" };
                format!("{}{head}{MARK}{tail}", &c["pre"])
            }
        })
        .into_owned();
    out = r.bearer.replace_all(&out, format!("$1 {MARK}").as_str()).into_owned();
    out = r.url_password.replace_all(&out, format!("${{1}}{MARK}${{3}}").as_str()).into_owned();
    out = r.tokens.replace_all(&out, MARK).into_owned();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secrets_are_hidden_and_the_rest_stays() {
        let text = "DB_PASSWORD=hunter2\nDB_HOST=db.local\npassword: \"s3cret\"\n  \"api_key\": \"abcdef123456\",\nPasswordAuthentication no\nrequire_password: true\nsecret_file=/run/secrets/x\nTOKEN=${TOKEN}\n";
        let r = redact(text);
        assert!(!r.contains("hunter2") && !r.contains("s3cret") && !r.contains("abcdef123456"), "{r}");
        assert!(r.contains("DB_HOST=db.local"));
        assert!(r.contains("PasswordAuthentication no"), "a space-separated sshd option is no secret");
        assert!(r.contains("require_password: true"));
        assert!(r.contains("secret_file=/run/secrets/x"), "a path is no secret");
        assert!(r.contains("TOKEN=${TOKEN}"), "a variable is no secret");
        assert!(r.contains("\"api_key\": \"[redacted]\","), "{r}");
    }

    #[test]
    fn keys_tokens_and_url_passwords_are_hidden() {
        let pem = "-----BEGIN OPENSSH PRIVATE KEY-----\nb3BlbnNzaC1rZXktdjEAAAAA\n-----END OPENSSH PRIVATE KEY-----";
        assert!(!redact(pem).contains("b3BlbnNzaC1rZXktdjEAAAAA"));
        let r = redact("Authorization: Bearer eyJhbGciOiJIUzI1NiJ9.abc.def\nurl=postgres://app:topsecret@db:5432/x\nghp_0123456789abcdefghijklmnopqrstuvwxyz"); // gitleaks:allow (made-up value for a test)
        assert!(!r.contains("eyJhbGciOiJIUzI1NiJ9"), "{r}");
        assert!(!r.contains("topsecret") && r.contains("postgres://app:[redacted]@db"), "{r}");
        assert!(!r.contains("ghp_0123"), "{r}");
        assert_eq!(redact("nothing to see here"), "nothing to see here");
    }
}
