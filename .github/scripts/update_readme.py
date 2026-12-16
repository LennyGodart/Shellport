#!/usr/bin/env python3
"""Aktualisiert die automatischen Teile der README.md.

Ersetzt nur den Text zwischen den Markern:

  <!-- BEGIN:DOWNLOADS --> ... <!-- END:DOWNLOADS -->
      Download-Tabelle aus den Dateien des neuesten GitHub-Releases.

  <!-- BEGIN:SCREENSHOTS --> ... <!-- END:SCREENSHOTS -->
      Bildergalerie aus docs/screenshots/gallery.json (Reihenfolge und Texte dort).

Alles andere in der README bleibt unverändert. Nur Python-Standardbibliothek.

Aufruf:  python scripts/update_readme.py
Env:     GITHUB_REPOSITORY (z. B. owner/repo), GITHUB_TOKEN (optional, für Releases)
"""

from __future__ import annotations

import html
import json
import os
import re
import sys
import urllib.error
import urllib.request
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
README = ROOT / "README.md"
GALLERY = ROOT / "docs" / "screenshots" / "gallery.json"

# Dateinamen-Muster -> (Plattform, Hinweis). Reihenfolge = Anzeigereihenfolge.
DOWNLOAD_PATTERNS = [
    (r"^Shellport-Setup-.+\.exe$", "Windows (Installer)"),
    (r"^Shellport-.+\.msi$", "Windows (MSI)"),
    (r"^shellport_.+_amd64\.deb$", "Debian, Ubuntu, Mint"),
    (r"^shellport-.+\.x86_64\.rpm$", "Fedora, openSUSE, RHEL"),
    (r"^shellport-.+-linux-x86_64\.tar\.gz$", "Alle anderen Linux-Systeme"),
]


def fetch_latest_release(repo: str, token: str | None) -> dict | None:
    url = f"https://api.github.com/repos/{repo}/releases/latest"
    req = urllib.request.Request(url, headers={"Accept": "application/vnd.github+json"})
    if token:
        req.add_header("Authorization", f"Bearer {token}")
    try:
        with urllib.request.urlopen(req, timeout=30) as resp:
            return json.load(resp)
    except urllib.error.HTTPError as err:
        if err.code == 404:
            return None  # noch kein Release
        raise


def downloads_block(repo: str, release: dict | None) -> str:
    if not release:
        return (
            "Noch kein veröffentlichtes Release. Sobald ein Release erscheint, "
            "stehen hier die Downloads."
        )

    tag = release.get("tag_name", "")
    assets = release.get("assets", [])
    rows = []
    for pattern, label in DOWNLOAD_PATTERNS:
        for asset in assets:
            name = asset.get("name", "")
            if re.match(pattern, name):
                rows.append(f"| {label} | [`{name}`]({asset.get('browser_download_url', '')}) |")
                break

    lines = [
        (
            f"Neueste Version: **{tag}** – alle Dateien im "
            f"[Release](https://github.com/{repo}/releases/tag/{tag})."
        ),
        "",
        "| Plattform | Datei |",
        "|---|---|",
    ]
    lines += rows or ["| – | Keine Installer im Release gefunden |"]
    lines += [
        "",
        (
            "**Windows:** Die `.exe` doppelklicken und „Install“ wählen. Die Installation braucht "
            "keine Administratorrechte und landet unter `%LOCALAPPDATA%\\Programs\\Shellport`. "
            "Ohne „Setup“ im Dateinamen startet die Datei direkt, ohne Installation."
        ),
    ]
    return "\n".join(lines)


def screenshots_block() -> str:
    if not GALLERY.exists():
        return "_Noch keine Screenshots hinterlegt._"

    items = json.loads(GALLERY.read_text(encoding="utf-8"))
    cards = []
    for item in items:
        file = item["file"]
        if not (ROOT / "docs" / "screenshots" / file).exists():
            print(f"Warnung: Screenshot fehlt, wird übersprungen: {file}", file=sys.stderr)
            continue
        title = html.escape(item.get("title", file))
        text = html.escape(item.get("text", ""))
        cards.append(
            "<td width=\"50%\" valign=\"top\">\n\n"
            f"**{title}**<br>{text}\n\n"
            f"<a href=\"docs/screenshots/{file}\"><img src=\"docs/screenshots/{file}\" alt=\"{title}\" width=\"100%\"></a>\n\n"
            "</td>"
        )

    rows = []
    for i in range(0, len(cards), 2):
        pair = cards[i:i + 2]
        if len(pair) == 1:
            pair.append("<td width=\"50%\"></td>")
        rows.append("<tr>\n" + "\n".join(pair) + "\n</tr>")
    return "<table>\n" + "\n".join(rows) + "\n</table>"


def replace_block(text: str, name: str, body: str) -> str:
    pattern = re.compile(
        rf"(<!-- BEGIN:{name} -->)(.*?)(<!-- END:{name} -->)", re.DOTALL
    )
    if not pattern.search(text):
        raise SystemExit(f"Marker BEGIN:{name}/END:{name} nicht in der README gefunden.")
    return pattern.sub(lambda m: f"{m.group(1)}\n{body}\n{m.group(3)}", text, count=1)


def main() -> int:
    repo = os.environ.get("GITHUB_REPOSITORY", "LennyGodart/Shellport")
    token = os.environ.get("GITHUB_TOKEN") or None

    release = fetch_latest_release(repo, token)
    text = README.read_text(encoding="utf-8")
    text = replace_block(text, "DOWNLOADS", downloads_block(repo, release))
    text = replace_block(text, "SCREENSHOTS", screenshots_block())

    old = README.read_text(encoding="utf-8")
    if text == old:
        print("README ist bereits aktuell.")
    else:
        README.write_text(text, encoding="utf-8", newline="\n")
        print("README aktualisiert.")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
