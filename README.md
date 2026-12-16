<div align="center">

# Shellport

**Der SSH-Client für Windows und Linux, der deinen Servern gehört.**
Ohne Abo. Ohne Paywall. Deine Daten synchronisieren sich über deinen eigenen Server, verschlüsselt auf deinem Gerät.

[![Tests](https://github.com/LennyGodart/Shellport/actions/workflows/tests.yml/badge.svg?branch=main&event=push)](https://github.com/LennyGodart/Shellport/actions/workflows/tests.yml)
[![Sicherheit](https://github.com/LennyGodart/Shellport/actions/workflows/security.yml/badge.svg?branch=main&event=push)](https://github.com/LennyGodart/Shellport/actions/workflows/security.yml)
[![Neueste Version](https://img.shields.io/github/v/release/LennyGodart/Shellport?label=Version)](https://github.com/LennyGodart/Shellport/releases/latest)
[![Lizenz: MIT](https://img.shields.io/badge/Lizenz-MIT-blue.svg)](LICENSE)

[Download](#download) · [Neu in Version 2](#neu-in-version-2) · [Funktionen](#funktionen) · [Screenshots](#screenshots) · [Eigener Server](#eigener-server) · [Für Entwickler](#für-entwickler)

</div>

---

## Warum Shellport

- **Kostenlos, ohne Konto-Zwang.** Alles läuft lokal. Server und Sync sind optional.
- **Deine Daten bleiben deine.** Hosts, Schlüssel und Passwörter werden auf deinem Gerät verschlüsselt, bevor sie irgendwohin gehen. Der Server sieht nur Chiffretext.
- **Ein Programm, viele Wege.** Terminal, SFTP, Tunnel, Jump-Hosts, Proxys, Docker und mehrere Sitzungen in einer Oberfläche.
- **Du bestimmst, was da ist.** Fast alles lässt sich in den Einstellungen einzeln ein- und ausschalten.
- **Bereit für KI.** Ein Assistent im Programm (lokal oder online) und Agenten über MCP: Sie arbeiten nur auf Hosts, die du freigibst, und sehen nie ein Passwort.

## Download

<!-- BEGIN:DOWNLOADS -->
Neueste Version: **v2.4.0** – alle Dateien im [Release](https://github.com/LennyGodart/Shellport/releases/tag/v2.4.0).

| Plattform | Datei |
|---|---|
| Windows (Installer) | [`Shellport-Setup-2.4.0.exe`](https://github.com/LennyGodart/Shellport/releases/download/v2.4.0/Shellport-Setup-2.4.0.exe) |
| Windows (MSI) | [`Shellport-2.4.0.msi`](https://github.com/LennyGodart/Shellport/releases/download/v2.4.0/Shellport-2.4.0.msi) |
| Debian, Ubuntu, Mint | [`shellport_2.4.0_amd64.deb`](https://github.com/LennyGodart/Shellport/releases/download/v2.4.0/shellport_2.4.0_amd64.deb) |
| Fedora, openSUSE, RHEL | [`shellport-2.4.0-1.x86_64.rpm`](https://github.com/LennyGodart/Shellport/releases/download/v2.4.0/shellport-2.4.0-1.x86_64.rpm) |
| Alle anderen Linux-Systeme | [`shellport-2.4.0-linux-x86_64.tar.gz`](https://github.com/LennyGodart/Shellport/releases/download/v2.4.0/shellport-2.4.0-linux-x86_64.tar.gz) |

**Windows:** Die `.exe` doppelklicken und „Install“ wählen. Die Installation braucht keine Administratorrechte und landet unter `%LOCALAPPDATA%\Programs\Shellport`. Ohne „Setup“ im Dateinamen startet die Datei direkt, ohne Installation.
<!-- END:DOWNLOADS -->

Die Installer sind nicht signiert. Meldet Windows beim ersten Start „Der Computer wurde durch Windows geschützt“, geht es mit *Weitere Informationen* → *Trotzdem ausführen* weiter.

Shellport aktualisiert sich selbst, wenn du einen eigenen Server hast. Unter Linux kommen die Updates über die Paketverwaltung.

## Neu in Version 2

Shellport 2 führt zwei Entwicklungslinien zusammen: die von Lenny Godart (Design, Teilen, geteilte Ansicht, Docker, Wake-on-LAN, KI-Agenten, eigener Server) und die von Oliver Sitz, [@Star-2050](https://github.com/Star-2050) (Terminal, SFTP, Assistent).

- **Terminal:** Suche im Verlauf (auch mit regulären Ausdrücken), Maus für Programme wie htop und tmux, Links per Strg+Klick, Dreifachklick wählt eine Zeile, automatisches Wiederverbinden mit Zähler, Warnung vor dem Einfügen mehrerer Zeilen, Dateien aufs Terminal ziehen lädt sie hoch.
- **SFTP:** Öffnen per Doppelklick (oder in deinem Editor, mit automatischem Zurückspeichern), Ausschneiden, Kopieren und Einfügen, Übertragungen abbrechen, Ordner herunterladen, Dauer, Tempo und Restzeit pro Übertragung.
- **KI-Assistent** mit frei wählbarem Modell: lokal über Ollama oder online (OpenAI, Anthropic, OpenRouter, Groq). Auf Wunsch arbeitet er auf deinen Hosts, jeder Befehl nur nach deinem OK.
- **Alles abschaltbar:** Unter Einstellungen → Funktionen lassen sich Teilen, Assistent, Docker, Aufwecken, geteilte Ansicht, Maskottchen, Favoriten, zuletzt verbunden und mehr einzeln ein- und ausschalten.
- **Einstellungen neu gebaut (2.0.1):** Sync und Server sind eigene Seiten, eine Suche geht über alle Einstellungen, Karten ersetzen lange Listen. Alles, was Eingaben braucht (Anmelden, Server einrichten, App-Passwort, Zurücksetzen …), öffnet sich erst beim Klick in einem eigenen Fenster.
- **Linux:** Pakete für Debian, Ubuntu und Fedora, Updates über die Paketverwaltung.
- **Neue KI-Werkzeuge (2.2.0):** Statusübersicht über alle freigegebenen Hosts, Hintergrund-Aufträge, gemeinsame Shell-Sitzungen, Dateien lesen und gezielt ändern, Website- und Zertifikatsprüfung. Pro Host lässt sich festlegen, was ein Agent darf (nur lesen, normal, voll).
- **Plugins (2.3.0):** feste Aufgaben für deine Server, zum Beispiel „zeig, was die Platte voll macht“. Du liest das Skript, gibst es pro Server frei, und dann können es deine KI und andere Programme benutzen. Anleitung: [docs/plugins.md](docs/plugins.md).
- **Plugins auf allen Geräten (2.4.0):** Sie kommen mit dem Sync mit. Erlaubt wird weiter auf jedem Gerät einzeln.
- **Server:** für TrueNAS SCALE gibt es eine eigene Anleitung unter `app/server/truenas`.

Einstellungen aus älteren Versionen werden beim ersten Start übernommen.

## Funktionen

<table>
<tr>
<td width="50%" valign="top">

**Verbindungen**
- SSH, lokales Terminal (PowerShell, cmd, WSL), Telnet, serielle Ports
- Terminal-Tabs mit Themes (68 Farbschemata, hell und dunkel)
- Jump-Host-Ketten beliebiger Länge
- Proxys: HTTP, SOCKS5, SOCKS4
- Schnellverbindung: `user@server:port` direkt ins Suchfeld
- Mehrere Sitzungen in einem Fenster: Tab aus der Leiste auf ein Terminal ziehen, Kanten ziehen, um die Größen zu ändern
- Sitzung teilen: ein Link, der in jedem Browser aufgeht (auch am Handy, ohne Shellport), Ende-zu-Ende verschlüsselt. Es geht über deinen Server oder, ohne Server, direkt von deinem PC
- Eingabe an mehrere Tabs gleichzeitig, mit roter Warnleiste
- tmux automatisch anhängen: laufende Befehle überleben eine abgebrochene Leitung
- Automatisches Wiederverbinden, Hinweis wenn die Leitung hängt, Meldung bei neuer Ausgabe in einem Hintergrund-Tab
- Einfügen mehrerer Zeilen mit Rückfrage, damit nichts ungesehen läuft
- Suche im Terminal-Verlauf, auch mit regulären Ausdrücken

</td>
<td width="50%" valign="top">

**Dateien & Tunnel**
- SFTP mit zwei Fenstern, Ordner-Upload und -Download
- Öffnen per Doppelklick, Ausschneiden, Kopieren, Einfügen
- Übertragungen mit Dauer, Tempo und Restzeit, jederzeit abbrechbar
- Remote-Dateien direkt im eigenen Editor bearbeiten: jedes Speichern geht zurück auf den Host
- Übertragungen schreiben zuerst in eine Temporärdatei: ein Abbruch hinterlässt keine halbe Datei
- Port-Forwarding: lokal, remote und dynamisch (SOCKS)
- Tunnel mit Status, automatischem Neuverbinden und Autostart
- Docker-Übersicht pro Host: Container ansehen, starten, stoppen, neu starten, Logs lesen

</td>
</tr>
<tr>
<td width="50%" valign="top">

**Schlüssel & Sicherheit**
- Schlüsselbund: ED25519, RSA, ECDSA erzeugen oder importieren
- Zertifikate und Identitäten
- Öffentlichen Schlüssel auf einem Host installieren
- Agent-Weiterleitung mit Schlüsseln aus dem Schlüsselbund
- Known Hosts mit Warnung bei geänderten Schlüsseln
- App-Passwort mit Sperre nach Leerlauf, optional mit Windows Hello
- Verschlüsseltes Backup als Datei, mit eigenem Passwort und Sicherheitskopie vor dem Wiederherstellen

</td>
<td width="50%" valign="top">

**Organisation & Sync**
- Hosts und Gruppen mit vererbten Einstellungen, Tags, Suche, Raster- oder Listenansicht
- Snippets, auch auf mehreren Hosts gleichzeitig, mit Platzhaltern (`{{name:Vorgabe}}`) und Starter-Snippets
- Konto-Sync über deinen Server, live zwischen Geräten, auch für deine Plugins
- Schnellwechsler (Strg+K, im Terminal Strg+Umschalt+P) für Hosts, Tabs, Snippets und Seiten, dazu Favoriten und zuletzt verbundene Hosts
- Punkt auf jeder Host-Karte, ob der Server antwortet, dazu Port-Test und Wake-on-LAN
- Import aus `~/.ssh/config` (mit ProxyJump), PuTTY, MobaXterm und CSV; Export als OpenSSH-Config, CSV und PuTTY (ohne Passwörter und Schlüssel)
- Logs aller Verbindungen, optional mit Sitzungsmitschnitt
- Tabs der letzten Sitzung wieder öffnen (Shellport fragt, verbindet nie von selbst)
- Shelly, ein kleines Pixel-Maskottchen auf der Hosts-Seite (abschaltbar, auch in „ruhig“)
- Deutsch und Englisch, Einstellungen mit Suche

</td>
</tr>
<tr>
<td width="50%" valign="top">

**KI**
- Assistent im Programm, lokal (Ollama) oder online, mit frei wählbarem Modell
- Claude im Terminal: fragt das Claude-Programm auf deinem PC, ohne dass Shellport deine Anmeldung sieht
- Befehle landen erst nach deinem OK im Terminal

</td>
<td width="50%" valign="top">

**KI-Agenten (MCP)**
- Dein Agent sieht nur die Hosts, die du freigibst
- Er sieht, welche Hosts gerade antworten, kann Rechner per Wake-on-LAN wecken und Docker-Container ansehen, starten, stoppen und Logs lesen
- Auf Wunsch arbeiten Agenten nach einmaligem Entsperren weiter, auch wenn Shellport geschlossen ist (bis zum PC-Neustart)
- Standardmäßig fragt Shellport vor jedem Befehl nach
- Braucht ein Befehl Administratorrechte, kann der Agent sudo anfragen: du wirst bei jedem einzelnen Befehl gefragt, und der Agent sieht nie ein Passwort
- Statusübersicht über alle Hosts in einem Schritt (nur lesend): Platten, RAM, Docker, Dienste, Updates, Temperaturen, SMART, USV, Netzwerk, Logs und Backups, mit Ampel, Vergleich zum letzten Lauf und Prognose, wann eine Platte voll ist
- Websites prüfen: Statuscode, Antwortzeit, wann Zertifikat und Domain ablaufen
- Ein Befehl auf mehreren Hosts gleichzeitig, Hintergrund-Jobs für lange Arbeiten, Sitzungen, die Ordner und Variablen behalten, Docker Compose
- Dateien lesen und gezielt ändern: du siehst vorher den Diff, die alte Datei bleibt als Kopie liegen
- Rechte pro Host oder Gruppe: nur lesen, normal oder voll
- Passwörter, Tokens und Schlüssel in Dateien und Logs sieht der Agent nur als `[redacted]`
- [Plugins](docs/plugins.md): feste Aufgaben für deine Server, die du einmal ansiehst und freigibst, für die KI und für andere Programme

</td>
</tr>
</table>

## Screenshots

<!-- BEGIN:SCREENSHOTS -->
<table>
<tr>
<td width="50%" valign="top">

**Hosts &amp; Gruppen**<br>Alle Server übersichtlich in Gruppen, mit Tags, Favoriten, zuletzt verbundenen Hosts und einem Punkt, der zeigt, ob der Server antwortet.

<a href="docs/screenshots/hosts.png"><img src="docs/screenshots/hosts.png" alt="Hosts &amp; Gruppen" width="100%"></a>

</td>
<td width="50%" valign="top">

**Terminal**<br>Mehrere Tabs, Suche im Verlauf, Links per Strg+Klick und eine schnelle Darstellung.

<a href="docs/screenshots/terminal.png"><img src="docs/screenshots/terminal.png" alt="Terminal" width="100%"></a>

</td>
</tr>
<tr>
<td width="50%" valign="top">

**68 Farbschemata**<br>Hell oder dunkel, mit Vorschau. Wechsel ohne Neustart.

<a href="docs/screenshots/themes.png"><img src="docs/screenshots/themes.png" alt="68 Farbschemata" width="100%"></a>

</td>
<td width="50%" valign="top">

**SFTP**<br>Zwei Fenster, Öffnen per Doppelklick, Ausschneiden, Kopieren und Einfügen. Jede Übertragung zeigt Dauer, Tempo und Restzeit und lässt sich abbrechen.

<a href="docs/screenshots/sftp.png"><img src="docs/screenshots/sftp.png" alt="SFTP" width="100%"></a>

</td>
</tr>
<tr>
<td width="50%" valign="top">

**Mehrere Sitzungen in einem Fenster**<br>Einen Tab auf ein Terminal ziehen und die Größen an den Kanten ändern.

<a href="docs/screenshots/geteilte-ansicht.png"><img src="docs/screenshots/geteilte-ansicht.png" alt="Mehrere Sitzungen in einem Fenster" width="100%"></a>

</td>
<td width="50%" valign="top">

**KI-Assistent**<br>Lokal mit Ollama oder online (OpenAI, Anthropic, OpenRouter, Groq). Befehle laufen auf deinem Host erst nach deinem OK.

<a href="docs/screenshots/assistent.png"><img src="docs/screenshots/assistent.png" alt="KI-Assistent" width="100%"></a>

</td>
</tr>
<tr>
<td width="50%" valign="top">

**Du behältst die Kontrolle**<br>Will deine KI etwas auf einem Server tun, fragt Shellport vorher: welcher Server, welcher Befehl, und ob Administratorrechte im Spiel sind.

<a href="docs/screenshots/freigabe.png"><img src="docs/screenshots/freigabe.png" alt="Du behältst die Kontrolle" width="100%"></a>

</td>
<td width="50%" valign="top">

**Sitzung teilen**<br>Ein Link, der in jedem Browser aufgeht, Ende-zu-Ende verschlüsselt. Dein Helfer sieht zu oder tippt mit, wenn du es erlaubst.

<a href="docs/screenshots/teilen.png"><img src="docs/screenshots/teilen.png" alt="Sitzung teilen" width="100%"></a>

</td>
</tr>
<tr>
<td width="50%" valign="top">

**Docker**<br>Container pro Host ansehen, starten, stoppen und ihre Logs lesen.

<a href="docs/screenshots/docker.png"><img src="docs/screenshots/docker.png" alt="Docker" width="100%"></a>

</td>
<td width="50%" valign="top">

**Plugins**<br>Feste Aufgaben für deine Server. Bevor ein Plugin irgendetwas tut, siehst du das ganze Skript und gibst es frei.

<a href="docs/screenshots/plugins.png"><img src="docs/screenshots/plugins.png" alt="Plugins" width="100%"></a>

</td>
</tr>
<tr>
<td width="50%" valign="top">

**Schnellwechsler**<br>Strg+K (im Terminal Strg+Umschalt+P): Host, Tab oder Seite tippen, Enter. Favoriten und zuletzt verbundene Hosts sind einen Klick entfernt.

<a href="docs/screenshots/schnellwechsler.png"><img src="docs/screenshots/schnellwechsler.png" alt="Schnellwechsler" width="100%"></a>

</td>
<td width="50%" valign="top">

**Port-Forwarding**<br>Tunnel mit Status, automatischem Neuverbinden und Autostart.

<a href="docs/screenshots/port-forwarding.png"><img src="docs/screenshots/port-forwarding.png" alt="Port-Forwarding" width="100%"></a>

</td>
</tr>
<tr>
<td width="50%" valign="top">

**Schlüsselbund**<br>Schlüssel und Identitäten zentral verwaltet, wiederverwendbar auf allen Hosts.

<a href="docs/screenshots/keychain.png"><img src="docs/screenshots/keychain.png" alt="Schlüsselbund" width="100%"></a>

</td>
<td width="50%" valign="top">

**Alles abschaltbar**<br>Unter Einstellungen → Funktionen lässt sich vieles einzeln ein- und ausschalten. Dazu eine Suche über alle Einstellungen.

<a href="docs/screenshots/funktionen.png"><img src="docs/screenshots/funktionen.png" alt="Alles abschaltbar" width="100%"></a>

</td>
</tr>
<tr>
<td width="50%" valign="top">

**Eigener Server**<br>Einrichten, aktualisieren und entfernen mit wenigen Klicks, direkt aus Shellport. Updates für deine Geräte kommen von dort.

<a href="docs/screenshots/server-update.png"><img src="docs/screenshots/server-update.png" alt="Eigener Server" width="100%"></a>

</td>
<td width="50%" valign="top">

**Verständliche Fehler**<br>Der Weg zum Host, der Schritt, an dem es scheiterte, und was jetzt hilft. Shelly kümmert sich mit dem Schraubenschlüssel um die Bruchstelle.

<a href="docs/screenshots/verbindungsfehler.png"><img src="docs/screenshots/verbindungsfehler.png" alt="Verständliche Fehler" width="100%"></a>

</td>
</tr>
</table>
<!-- END:SCREENSHOTS -->

## Eigener Server

Der Server ist optional. Mit ihm synchronisieren sich deine Geräte, du kannst Sitzungen übers Internet teilen und Shellport-Updates an deine Geräte verteilen. Er läuft mit Docker Compose und speichert ausschließlich verschlüsselte Daten.

**Der einfache Weg:** In Shellport unter *Einstellungen → Server* einen deiner Hosts mit Docker wählen (ein NAS, ein Heimserver, ein gemieteter Server) und „Einrichten…“ klicken. Shellport meldet sich per SSH an, kopiert den Server dorthin, startet ihn und trägt Adresse und Einladungscode ein. Danach legst du unter *Einstellungen → Sync* nur noch dein Konto an. Dort lässt sich der Server später auch aktualisieren, mit HTTPS und eigener Domain erreichbar machen, hinter einen vorhandenen Webserver stellen und wieder entfernen.

**Von Hand:**

1. Den Ordner `app/server/` auf deinen Server kopieren.
2. In `server/` die Datei `.env.example` nach `.env` kopieren, Einladungscode und Name eintragen, dann `docker compose up -d --build` ausführen.
3. In Shellport unter *Einstellungen → Sync* die Serveradresse eintragen und „Konto erstellen“ wählen.

Für das Internet empfehlen wir HTTPS. Die genaue Anleitung steht in [`app/server/ANLEITUNG.md`](app/server/ANLEITUNG.md), für TrueNAS SCALE in [`app/server/truenas/ANLEITUNG-TRUENAS.md`](app/server/truenas/ANLEITUNG-TRUENAS.md).

> Das Konto-Passwort kann niemand zurücksetzen. Bitte gut aufbewahren.

## Für Entwickler

Der Rust-Workspace liegt im Ordner `app/`, mit drei Teilen:

| Ordner | Inhalt |
|---|---|
| `app/src/` | Die Desktop-App (egui) |
| `app/crates/proto` | Gemeinsames Protokoll |
| `app/server/` | Sync- und Update-Server |

```bash
cd app
cargo build --release -p shellport      # Programm
cargo test --workspace                  # alle Tests
```

- Die SSH-Bibliothek `russh` kommt von crates.io. Der Build braucht einen C-Compiler (für `ring`).
- Unter Windows reicht die übliche MSVC-Toolchain. Mit der GNU-Toolchain vorher einmal `cargo install --path tools/dlltool` ausführen.
- Das Terminal-Modul `vt100` liegt angepasst unter `app/vendor/vt100`, die Änderungen stehen in [`app/vendor/README.md`](app/vendor/README.md).
- Alle Texte der Oberfläche stehen auf Englisch im Code, die deutschen in `app/src/i18n/de.tsv`. Ein Test prüft, dass keine Übersetzung fehlt.
- Bekannte, bewusst akzeptierte Sicherheitshinweise stehen in [`app/.cargo/audit.toml`](app/.cargo/audit.toml) mit Begründung.
- Installer bauen (im Ordner `app/`): `build-release.ps1` (Windows, Setup und MSI), `build-linux.ps1` (deb, rpm, tar.gz, in WSL).

### Automatisierung

| Workflow | Was er prüft |
|---|---|
| [Tests](.github/workflows/tests.yml) | Alle Tests auf Linux und Windows, Formatierung und Clippy als Hinweis |
| [Sicherheit](.github/workflows/security.yml) | Abhängigkeiten auf bekannte Lücken, Suche nach eingecheckten Geheimnissen |
| [Build](.github/workflows/build.yml) | Programm für Windows und Linux, Sync-Server |
| [README](.github/workflows/readme.yml) | Download-Tabelle und Screenshot-Galerie dieser README aktuell halten |
| [Dependabot](.github/dependabot.yml) | Wöchentliche Updates für Rust-Pakete und Actions |

## Mitwirkende

- **Lenny Godart** ([@LennyGodart](https://github.com/LennyGodart)): Shellport, Design, Server, Teilen, geteilte Ansicht, Docker, KI-Agenten, Plugins
- **Oliver Sitz** ([@Star-2050](https://github.com/Star-2050)): Terminal (Suche, Maus, Links), SFTP, Assistent, Übersetzungen
- **Claude** (KI von [Anthropic](https://www.anthropic.com)): Code, Tests und Dokumentation

### Mit KI entwickelt

Ein großer Teil von Shellport wurde mit KI geschrieben, vor allem mit Claude von Anthropic: Code, Tests und Texte. Was gebaut und was veröffentlicht wird, entscheiden wir.

## Lizenz

Shellport steht unter der [MIT-Lizenz](LICENSE), © 2026 Lenny Godart und Oliver Sitz. Du darfst es benutzen, ändern und weitergeben, solange dieser Hinweis dabei bleibt.
