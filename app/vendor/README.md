# Vendored libraries

One library is kept here as a modified copy (it replaces the crates.io
version through `[patch.crates-io]` in `app/Cargo.toml`). Fixes its authors
publish do **not** arrive on their own: they have to be carried over.

| Copy | Based on | Shellport's changes |
|---|---|---|
| `vt100/` | vt100 0.15.2 | more cursor movements and the DEC line-drawing set (full-screen programs); stable line numbers over scrollback and screen, text between them and a line's characters with their columns (selection, search, links); rewrapping on resize instead of cutting rows off; OSC 8 hyperlinks; the folder a shell reports with OSC 7; no overflow when scrolled back further than a screen |

Search for "Shellport" in the copy's sources to find the changed places.

The SSH library russh used to be a copy here too (based on 0.54.5, with
pure-Rust ciphers so no C compiler was needed). Since 2026-11-16 Shellport
uses russh from crates.io (0.65, with ring), so its fixes come with a normal
update; the build needs a C compiler for ring.

## Security advisories

The CI runs `cargo audit` on `app/Cargo.lock` (every dependency from
crates.io, russh included) and on `app/tools/audit-vendored/Cargo.lock`,
which names the upstream version the copy above is based on, so an advisory
for vt100 0.15.2 shows up as well. It runs for every push and once a week.

When an advisory names vt100:

1. Read which versions are affected and look at the upstream fix (the
   advisory links it).
2. Carry the fix over into the copy here, or move the copy to the fixed
   upstream version and apply Shellport's changes again.
3. Change the version in `tools/audit-vendored/Cargo.toml`, run
   `cargo generate-lockfile` there, and check that the audit is clean.
