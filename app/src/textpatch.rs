//! Exact text replacements in a file (what an agent asks for with
//! patch_file) and a unified diff of the change, to show the person before it
//! is written.

/// One replacement: `old` must be found exactly once (or every time with
/// `all`). An empty `old` stands for a file that is still empty or new.
#[derive(Clone, Debug)]
pub struct Edit {
    pub old: String,
    pub new: String,
    pub all: bool,
}

/// The text after the edits, or why they do not fit.
pub fn apply(text: &str, edits: &[Edit]) -> Result<String, String> {
    if edits.is_empty() {
        return Err("No edits given.".into());
    }
    let mut out = text.to_string();
    for (i, e) in edits.iter().enumerate() {
        let n = i + 1;
        if e.old.contains(crate::redact::MARK) || e.new.contains(crate::redact::MARK) {
            return Err(format!("Edit {n} contains \"{}\": that part of the file was hidden from you and cannot be edited this way.", crate::redact::MARK));
        }
        if e.old.is_empty() {
            if !out.is_empty() {
                return Err(format!("Edit {n} has an empty old_string, which only works for an empty or new file."));
            }
            out = e.new.clone();
            continue;
        }
        let count = out.matches(e.old.as_str()).count();
        match count {
            0 => return Err(format!("Edit {n}: old_string was not found in the file (it must match exactly, including spaces and line breaks).")),
            1 => out = out.replacen(e.old.as_str(), &e.new, 1),
            _ if e.all => out = out.replace(e.old.as_str(), &e.new),
            _ => return Err(format!("Edit {n}: old_string is found {count} times; add more surrounding text so it is unique, or set replace_all.")),
        }
    }
    if out == text {
        return Err("The edits change nothing.".into());
    }
    Ok(out)
}

/// A unified diff (3 lines of context) between two texts.
pub fn unified_diff(old: &str, new: &str, name: &str) -> String {
    let a: Vec<&str> = old.lines().collect();
    let b: Vec<&str> = new.lines().collect();
    let ops = diff_ops(&a, &b);
    // group the changes into hunks with context
    const CTX: usize = 3;
    let mut out = format!("--- {name}\n+++ {name}\n");
    let changes: Vec<usize> = ops.iter().enumerate().filter(|(_, o)| !matches!(o, Op::Same(..))).map(|(i, _)| i).collect();
    if changes.is_empty() {
        return out;
    }
    let mut i = 0;
    while i < changes.len() {
        let start = changes[i].saturating_sub(CTX);
        let mut end = (changes[i] + CTX + 1).min(ops.len());
        let mut j = i + 1;
        while j < changes.len() && changes[j] <= end + CTX {
            end = (changes[j] + CTX + 1).min(ops.len());
            j += 1;
        }
        let (mut a_start, mut b_start) = (None, None);
        let (mut a_len, mut b_len) = (0, 0);
        let mut body = String::new();
        for op in &ops[start..end] {
            match op {
                Op::Same(x, y) => {
                    a_start.get_or_insert(*x);
                    b_start.get_or_insert(*y);
                    a_len += 1;
                    b_len += 1;
                    body.push_str(&format!(" {}\n", a[*x]));
                }
                Op::Del(x, y) => {
                    a_start.get_or_insert(*x);
                    b_start.get_or_insert(*y);
                    a_len += 1;
                    body.push_str(&format!("-{}\n", a[*x]));
                }
                Op::Add(x, y) => {
                    a_start.get_or_insert(*x);
                    b_start.get_or_insert(*y);
                    b_len += 1;
                    body.push_str(&format!("+{}\n", b[*y]));
                }
            }
        }
        let a_s = if a_len == 0 { a_start.unwrap_or(0) } else { a_start.unwrap_or(0) + 1 };
        let b_s = if b_len == 0 { b_start.unwrap_or(0) } else { b_start.unwrap_or(0) + 1 };
        out.push_str(&format!("@@ -{a_s},{a_len} +{b_s},{b_len} @@\n{body}"));
        i = j;
    }
    out
}

/// A step of the diff: a line in both (index in a, index in b), only in a,
/// only in b. Del and Add carry the position in the other text too.
#[derive(Debug, PartialEq)]
enum Op {
    Same(usize, usize),
    Del(usize, usize),
    Add(usize, usize),
}

fn diff_ops(a: &[&str], b: &[&str]) -> Vec<Op> {
    // the same lines at the start and the end need no table
    let mut pre = 0;
    while pre < a.len() && pre < b.len() && a[pre] == b[pre] {
        pre += 1;
    }
    let mut suf = 0;
    while suf < a.len() - pre && suf < b.len() - pre && a[a.len() - 1 - suf] == b[b.len() - 1 - suf] {
        suf += 1;
    }
    let am = &a[pre..a.len() - suf];
    let bm = &b[pre..b.len() - suf];
    let mut ops: Vec<Op> = (0..pre).map(|i| Op::Same(i, i)).collect();
    let (n, m) = (am.len(), bm.len());
    if n * m <= 4_000_000 {
        // longest common subsequence of the middle
        let mut t = vec![0u32; (n + 1) * (m + 1)];
        for i in (0..n).rev() {
            for j in (0..m).rev() {
                t[i * (m + 1) + j] = if am[i] == bm[j] { t[(i + 1) * (m + 1) + j + 1] + 1 } else { t[(i + 1) * (m + 1) + j].max(t[i * (m + 1) + j + 1]) };
            }
        }
        let (mut i, mut j) = (0, 0);
        while i < n || j < m {
            if i < n && j < m && am[i] == bm[j] {
                ops.push(Op::Same(pre + i, pre + j));
                i += 1;
                j += 1;
            } else if i < n && (j == m || t[(i + 1) * (m + 1) + j] >= t[i * (m + 1) + j + 1]) {
                // removed lines first, as diff shows them
                ops.push(Op::Del(pre + i, pre + j));
                i += 1;
            } else {
                ops.push(Op::Add(pre + i, pre + j));
                j += 1;
            }
        }
    } else {
        ops.extend((0..n).map(|i| Op::Del(pre + i, pre)));
        ops.extend((0..m).map(|j| Op::Add(pre + n, pre + j)));
    }
    ops.extend((0..suf).map(|k| Op::Same(a.len() - suf + k, b.len() - suf + k)));
    ops
}

#[cfg(test)]
mod tests {
    use super::*;

    fn e(old: &str, new: &str) -> Edit {
        Edit { old: old.into(), new: new.into(), all: false }
    }

    #[test]
    fn edits_must_match_exactly_once() {
        let text = "a=1\nb=2\nb=2\n";
        assert_eq!(apply(text, &[e("a=1", "a=9")]).unwrap(), "a=9\nb=2\nb=2\n");
        assert!(apply(text, &[e("b=2", "b=3")]).unwrap_err().contains("2 times"));
        assert_eq!(apply(text, &[Edit { old: "b=2".into(), new: "b=3".into(), all: true }]).unwrap(), "a=1\nb=3\nb=3\n");
        assert!(apply(text, &[e("c=1", "c=2")]).unwrap_err().contains("not found"));
        assert!(apply(text, &[e("a=1", "a=1")]).unwrap_err().contains("change nothing"));
        assert!(apply(text, &[e("a=1", "a=[redacted]")]).is_err());
        assert_eq!(apply("", &[e("", "new file\n")]).unwrap(), "new file\n");
        assert!(apply("x", &[e("", "y")]).is_err());
    }

    #[test]
    fn the_diff_shows_the_changed_lines_with_context() {
        let old = (1..=20).map(|i| format!("line {i}")).collect::<Vec<_>>().join("\n");
        let new = old.replace("line 5", "line five").replace("line 18", "line 18\nline 18b");
        let d = unified_diff(&old, &new, "/etc/x.conf");
        assert!(d.starts_with("--- /etc/x.conf\n+++ /etc/x.conf\n"), "{d}");
        assert!(d.contains("@@ -2,7 +2,7 @@\n line 2\n line 3\n line 4\n-line 5\n+line five\n line 6\n"), "{d}");
        assert!(d.contains("+line 18b\n"), "{d}");
        assert_eq!(d.matches("@@ -").count(), 2, "two hunks: {d}");
        assert_eq!(unified_diff("same", "same", "f"), "--- f\n+++ f\n");
    }
}
