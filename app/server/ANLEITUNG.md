# Eigener Sync-Server: Schritt für Schritt

Mit dem Sync-Server hast du deine Hosts, Schlüssel, Tunnel und Snippets auf
allen Geräten gleich. Der Server bekommt nur verschlüsselte Daten zu sehen:
Ohne dein Konto-Passwort kann niemand – auch nicht der Server – etwas lesen.

## Der schnelle Weg: Shellport richtet ihn ein

Hast du einen NAS oder Server mit Docker schon als Host in Shellport, geht es
ohne Befehle:

1. Menü (☰) oben links → **Account & Sync**.
2. Bei **Set up the server automatically** deinen Host wählen und den Port
   (vorgeschlagen 18080, jeder freie Port geht) einstellen.
3. **Set up server** drücken. Shellport meldet sich per SSH an, kopiert den
   Server in den Ordner `shellport-server`, baut und startet ihn mit Docker.
   Beim ersten Mal dauert das einige Minuten.
4. Danach sind Serveradresse und Einladungscode schon eingetragen: E-Mail und
   ein Passwort eingeben, **Create account** – fertig.

Braucht Docker auf dem Host Administratorrechte, nimmt Shellport dafür das
gespeicherte Passwort des Hosts (sudo). Die Schritte unten beschreiben
dasselbe von Hand.

## 1. Was du brauchst

- Einen Rechner, der dauernd läuft: einen Linux-Server, einen gemieteten
  Server (VPS) oder ein NAS mit Docker.
- Docker mit „Docker Compose“ darauf. Prüfen kannst du das mit:

```
docker compose version
```

## 2. Dateien auf den Server bringen

Kopiere den ganzen Shellport-Projektordner (den Ordner, in dem `server`,
`src` und `Cargo.toml` liegen) auf den Server, zum Beispiel nach
`/opt/shellport`. Das geht auch mit Shellport selbst: SFTP-Tab öffnen, Server
wählen, Ordner hochladen. Die Ordner `target` und `dist` brauchst du nicht.

## 3. Einstellungen festlegen

Melde dich per SSH am Server an (in Shellport einfach den Host verbinden) und
gehe in den Server-Ordner:

```
cd /opt/shellport/server
cp .env.example .env
nano .env
```

Wichtig in der Datei `.env`:

- `SHELLPORT_SERVER_NAME`: ein Name, den die App anzeigt.
- `SHELLPORT_SIGNUP=invite`: neue Konten nur mit Einladungscode.
- `SHELLPORT_INVITE_CODE`: einen langen, zufälligen Code eintragen. Einen
  bekommst du zum Beispiel mit `openssl rand -hex 16`.

Speichern mit Strg+O, Enter, dann Strg+X.

## 4. Server starten

```
docker compose up -d --build
```

Beim ersten Mal dauert das einige Minuten, weil der Server gebaut wird. Danach
prüfen:

```
docker compose ps
```

Steht bei `shellport-server` „running“ oder „healthy“, läuft er. Im Browser
zeigt `http://IP-DES-SERVERS:18080` eine kleine Statusseite.

## 5. Die App verbinden

1. In Shellport oben links auf das Menü (☰) klicken: das öffnet die
   Einstellungen.
2. Bei **Account & Sync** als Serveradresse `http://IP-DES-SERVERS:18080`
   eintragen.
3. **Create account** wählen, E-Mail, ein gutes Passwort und den
   Einladungscode eingeben.
4. Auf jedem weiteren Gerät dieselbe Serveradresse eintragen und mit
   **Sign in** und denselben Daten anmelden.

Ab jetzt gleichen sich alle Geräte von selbst ab, auch während Shellport offen
ist.

> Das Konto-Passwort ist der Schlüssel zu deinen Daten. Geht es verloren,
> kann niemand die Daten wiederherstellen – schreib es dir sicher auf.

## 6. Öffentlich im Internet, mit HTTPS (empfohlen)

**Der einfache Weg in der App:** Einstellungen → Account & sync → *Your server*
→ *Public address with HTTPS*. Domain eintragen, **Switch to HTTPS** drücken.
Shellport richtet alles ein (siehe unten) und stellt dein Konto auf die Domain um.
Vorher nötig:

1. Die Domain (oder DynDNS-Adresse) zeigt auf die öffentliche IP deines Anschlusses.
2. Im Router sind die Ports **80** und **443** an den Server weitergeleitet.

**Von Hand** geht es so: In .env eintragen

`
SHELLPORT_DOMAIN=sync.deine-domain.de
SHELLPORT_TRUST_PROXY=true
SHELLPORT_PUBLISH=127.0.0.1:18080
SHELLPORT_SIGNUP=invite
`

und neu starten, diesmal mit HTTPS:

`
docker compose --profile https up -d --build
`

Das Zertifikat holt sich der Server automatisch. In der App lautet die
Serveradresse dann https://sync.deine-domain.de.

### Was den Server im Internet absichert

- **Alles Gespeicherte ist Ende-zu-Ende verschlüsselt**: Hosts, Schlüssel und
  Passwörter verlassen dein Gerät nur verschlüsselt, der Server kennt weder
  Inhalt noch Schlüssel. Das Konto-Passwort wird nie gesendet (nur ein daraus
  abgeleiteter Beweis, auf dem Server nochmals mit Argon2id gehasht).
- **HTTPS mit automatischem Zertifikat**, HSTS, und der normale Port 18080
  ist von außen nicht mehr erreichbar (nur noch für den Server selbst).
- **Anmeldung nur mit Einladungscode** (nie offen): Fremde können kein Konto anlegen.
- **Grenzen gegen Missbrauch**: Anfragen pro Adresse, falsche Passwörter pro
  Konto (10 in 15 Minuten, danach Pause), Größe und Dauer jeder Anfrage,
  Gesamtzahl gleichzeitiger Anfragen.
- **Konsole teilen** kann nur starten, wer auf diesem Server angemeldet ist;
  Fremde können ihn nicht als Vermittler benutzen.
- **Sicherheits-Kopfzeilen** in jeder Antwort (kein Zwischenspeichern, keine
  Einbettung, kein Raten des Inhaltstyps).
- **Docker**: der Server läuft ohne Root-Rechte, mit schreibgeschütztem
  Dateisystem, ohne zusätzliche Rechte, mit Speicher- und Prozessgrenze.
- **Admin-Funktionen** gibt es nur mit einem langen Token (mindestens 24 Zeichen).
- Die Installer-Ordner liefern nur Programmdateien aus, nie andere Dateien.

Wichtig für dich: einen langen, zufälligen Einladungscode lassen (Shellport
erzeugt einen mit 24 Zeichen), das Konto-Passwort lang wählen, den Server
aktuell halten (**Update server** in der App) und nach dem Anlegen deiner
Konten SHELLPORT_SIGNUP=closed setzen.

### Hinter deinem eigenen Webserver (nginx, Apache, Caddy)

Läuft auf demselben Rechner schon eine Webseite, braucht der Sync-Server keine
eigene öffentliche Adresse. In der App: **Settings → Sync → Behind your own
web server**. Shellport legt den Server dann auf einen zufälligen hohen Port,
der nur von diesem Rechner selbst erreichbar ist (127.0.0.1), und erzeugt
einen **Zugangsschlüssel** (SHELLPORT_ACCESS_KEY). Der Server antwortet nur
auf Anfragen, die diesen Schlüssel im Header `x-shellport-key` mitschicken;
alle anderen bekommen eine leere 404-Seite, so als gäbe es nichts. Die App
sendet den Schlüssel selbst mit. Fertige Einträge für nginx, Apache und Caddy
zeigt die App an; sie leiten nur `/api/v1/` und `/releases/` weiter.

### Zurück ins eigene Netzwerk

Wer den Server doch wieder einfach im Heimnetz haben will (zum Beispiel unter
`http://192.168.1.20:18080`): **Settings → Sync → Back to my own network**.
Der Server hört dann wieder auf dem normalen Port (18080 oder ein anderer, den
du wählst), der Zugangsschlüssel wird abgeschaltet, Konten und Daten bleiben.
Dieses Gerät benutzt danach die einfache Adresse; andere Geräte bekommen sie in
den Einstellungen eingetragen. Diesen Port nicht ins Internet freigeben.

### Server wieder entfernen

**Settings → Sync → Remove the server** löscht auf dem Rechner alles, was
Shellport dort angelegt hat: die Container, die Daten (alle verschlüsselten
Konten), das Image und den Ordner. Zur Sicherheit muss man DELETE eintippen.
Das lässt sich nicht rückgängig machen. Deine Hosts bleiben in der App.
## Anhang: App-Sperre

Das App-Passwort kann nur nach einem PC-Neustart statt bei jedem Start
verlangt werden (**Settings → Security → Ask for the password**). Unter
Windows lässt sich zusätzlich Windows Hello (Fingerabdruck, Gesicht oder PIN)
zum Entsperren einschalten. Das Passwort bleibt der eigentliche Schlüssel:
Hello ist eine Bequemlichkeit für diesen PC.

## 7. Nach dem eigenen Konto: Anmeldung schließen

Wenn alle deine Konten angelegt sind, in `.env` `SHELLPORT_SIGNUP=closed`
setzen und den Server neu starten (`docker compose up -d`, bei HTTPS mit
`--profile https`). Bestehende Konten funktionieren weiter.

## 8. Updates an alle Geräte verteilen

**In der App:** auf dem Rechner, auf dem die neue Version läuft, unter
Einstellungen → Updates → *Publish this version* den Host wählen, auf dem
der Server läuft, und **Publish** drücken. Shellport legt sich selbst in den
Ordner server/releases/<system>/ auf dem Host. Alle anderen Geräte, die mit
dem Server verbunden sind, finden das Update nach spätestens ein paar Stunden
(oder sofort mit *Check now*) und installieren es von selbst, wenn
*Install updates by itself* an ist (Standard: gleich nach dem Start, bevor eine
Sitzung offen ist). Sonst erscheint oben der Knopf **Update**.

**Von Hand:** den Installer, zum Beispiel Shellport-Setup-1.0.1.exe, in
server/releases/windows-x86_64 legen (für Linux: eine Datei ohne Endung wie
Shellport-linux-x86_64-1.0.1 nach server/releases/linux-x86_64). Die
Versionsnummer im Dateinamen zählt. Pakete (.msi, .deb, .rpm) und
Archive werden nicht als Update angeboten.

Mit einem Signaturschlüssel (siehe README) installieren Geräte nur Updates,
die du selbst signiert hast.
## 9. Sicherung

Alle Daten liegen im Docker-Volume `server_shellport_data`. Eine Sicherung
als Datei:

```
docker run --rm -v server_shellport_data:/data -v "$PWD":/backup alpine \
  tar czf /backup/shellport-backup.tgz -C /data .
```

Die Daten sind verschlüsselt; die Sicherung kannst du ohne Bedenken auf ein
anderes Laufwerk legen.

## 10. Konsole teilen (Hilfe aus der Ferne)

Wer Hilfe braucht, klickt im offenen Terminal mit der rechten Maustaste und
wählt **Share this session** (oder Seitenleiste → Terminal → **Share this
session**). Oben erscheint ein Code wie `7F3A-91C2-K4WP-QX8M-T2ZD-H6NB`; ein
Klick darauf kopiert ihn.

Der Helfer klickt auf der Seite **Hosts** oben auf **Join session**, gibt
den Code ein und sieht dieselbe Konsole live. Genauso geht es, wenn er den
Code ins Suchfeld oben einfügt und **Join** drückt, oder über **+** in der
Tableiste → **Join shared session…**. Solange **Helper may type**
angehakt ist, kann er auch tippen; ohne Haken schaut er nur zu.
**Stop sharing** beendet es sofort, danach gilt der Code nicht mehr.

- Beide Apps müssen denselben Server benutzen (der Helfer sieht die Adresse
  im Beitreten-Fenster und kann sie dort ändern).
- Der Server reicht nur verschlüsselte Nachrichten weiter; der Schlüssel
  steckt im Code und erreicht den Server nie.
- Ein Server, der vor dieser Funktion eingerichtet wurde (Version 1.0), muss
  einmal aktualisiert werden: in der App **Settings → Account & sync → Your
  server → Update server**. Shellport wählt dort den Host, auf dem der Server
  läuft, kopiert die neue Version hin und baut sie neu; Konten, Daten,
  Einladungscode und Port bleiben, wie sie sind. Wer ihn von Hand
  eingerichtet hat: neue Dateien in den Server-Ordner kopieren und dort
  `docker compose up -d --build` ausführen.

## 11. Wenn etwas nicht geht

- **App sagt „nicht erreichbar“**: Läuft der Server (`docker compose ps`)?
  Ist Port 18080 (oder 443) in der Firewall offen? Stimmt die Adresse mit
  `http://` bzw. `https://`?
- **„Invite code“ falsch**: genau den Code aus `.env` eingeben; nach einer
  Änderung den Server neu starten.
- **Was macht der Server?**: `docker compose logs -f shellport` zeigt die
  Meldungen live (Strg+C beendet die Anzeige).
- **Konten verwalten**: `SHELLPORT_ADMIN_TOKEN` in `.env` setzen, neu
  starten, dann zum Beispiel `docker compose exec shellport shellport-server
  admin users`.
