# Shellport-Sync-Server als App auf TrueNAS SCALE

Diese Anleitung bringt den Shellport-Server als eigene App auf ein TrueNAS
SCALE ab Version **24.10** („Electric Eel“, auch 25.04 „Fangtooth“, 25.10
„Goldeye“ und neuer). Dort laufen Apps mit Docker.

TrueNAS kann den Server nicht selbst aus dem Quellcode bauen. Deshalb wird das
Image **auf deinem PC gebaut** und per SSH aufs TrueNAS übertragen. Die App in
TrueNAS startet dann genau dieses Image.

> Die Version prüfst du in TrueNAS unter **System → Update** (oder oben rechts
> im Dashboard). Bei 24.04 oder älter funktioniert dieser Weg nicht.

## 1. Was du brauchst

- Auf dem PC: Docker (`docker --version`) und SSH.
- Auf TrueNAS: den Ordner `/mnt/tank/shellport`.
- Einen Benutzer auf TrueNAS, der sich per SSH anmelden und `sudo` benutzen
  darf (meist `truenas_admin`).

## 2. SSH auf TrueNAS einschalten

1. **System → Services → SSH**: einschalten und „Start Automatically“ anhaken.
2. **Credentials → Users → truenas_admin → Edit**:
   - Deinen öffentlichen SSH-Schlüssel bei **„Authorized Keys“** einfügen
     (die ganze Zeile aus `cat ~/.ssh/id_ed25519.pub` auf dem PC; noch keiner
     da: `ssh-keygen -t ed25519`). TrueNAS lässt per SSH standardmäßig nur
     Schlüssel zu – ohne ihn kommt „Permission denied (publickey)“.
   - Bei „Allowed sudo commands“ `ALL` erlauben (oder „Allow all sudo
     commands“ anhaken).
3. Test vom PC aus:

```
ssh truenas_admin@IP-DES-NAS "sudo docker version"
```

## 3. Ordner anlegen

Die Daten liegen unter **`/mnt/tank/shellport`**. Darin braucht die App zwei
Unterordner, die dem TrueNAS-Benutzer **apps** (Nummer 568) gehören. Am
einfachsten in der TrueNAS-Shell (**System → Shell**) oder per SSH:

```
sudo mkdir -p /mnt/tank/shellport/data /mnt/tank/shellport/releases
sudo chown -R 568:568 /mnt/tank/shellport
```

Ist `/mnt/tank/shellport` ein eigenes Dataset mit ACL (z. B. für eine
SMB-Freigabe angelegt), stattdessen unter **Datasets → tank → shellport →
Edit Permissions** Besitzer und Gruppe auf **apps** setzen, „Apply
permissions recursively“ anhaken und speichern.

Ergebnis:

```
/mnt/tank/shellport/data       ← Konten und verschlüsselte Daten
/mnt/tank/shellport/releases   ← optional: Installer für Updates
```

## 4. Image bauen und aufs NAS bringen

Auf dem PC im Shellport-Projektordner (`app/`):

```
./server/truenas/deploy-truenas.sh truenas_admin@IP-DES-NAS
```

Das Skript

1. baut das Server-Image (beim ersten Mal einige Minuten),
2. kopiert es per SSH aufs NAS und
3. lädt es dort mit `sudo docker load` (fragt evtl. nach dem TrueNAS-Passwort).

Anderer SSH-Port: `SSH_OPTS="-p 2222" ./server/truenas/deploy-truenas.sh …`

## 5. Die App in TrueNAS anlegen

1. Einen Einladungscode erzeugen, z. B. am PC mit `openssl rand -hex 16`.
2. TrueNAS → **Apps → Discover Apps** → oben rechts **⋮ → Install via YAML**.
3. Name: `shellport`.
4. Den Inhalt von [`shellport-app.yaml`](shellport-app.yaml) einfügen und
   anpassen (die Pfade `/mnt/tank/shellport/…` stehen schon drin):
   - `SHELLPORT_INVITE_CODE` auf deinen Einladungscode setzen.
   - Port `18080` nur ändern, wenn er auf dem NAS schon belegt ist (die Zahl
     **vor** dem Doppelpunkt).
5. **Save**. Nach kurzer Zeit steht die App unter **Apps → Installed** auf
   „Running“. Bei Problemen dort auf die App → **Logs**.

Test im Browser: `http://IP-DES-NAS:18080` zeigt eine kleine Statusseite.

## 6. Shellport verbinden

1. In Shellport: Menü (☰) → **Settings → Account & sync**.
2. Serveradresse: `http://IP-DES-NAS:18080`
3. **Create account**: E-Mail, gutes Passwort, Einladungscode.
4. Auf allen weiteren Geräten dieselbe Adresse → **Sign in**.

> Den Knopf **Set up server / Update server** in der App bitte **nicht** für
> das TrueNAS benutzen: Er baut einen zweiten Server mit `docker compose` im
> Home-Ordner, an der TrueNAS-App vorbei. Updates gehen wie in Schritt 8.

## 7. Anmeldung schließen

Wenn alle Konten angelegt sind: **Apps → shellport → Edit**, im YAML
`SHELLPORT_SIGNUP: invite` in `SHELLPORT_SIGNUP: closed` ändern, **Save**.
Bestehende Konten funktionieren weiter.

## 8. Server aktualisieren

1. Neue Version des Projekts auf den PC holen.
2. Wieder `./server/truenas/deploy-truenas.sh truenas_admin@IP-DES-NAS`.
3. TrueNAS → **Apps → shellport → Stop**, dann **Start**. Läuft danach noch
   die alte Version (siehe Logs: „Shellport sync server 1.x.y“), einmal
   **Edit → Save** – das erstellt den Container mit dem neuen Image neu.

Konten, Daten und Einstellungen bleiben dabei erhalten (sie liegen im
Ordner `/mnt/tank/shellport/data`).

## 9. App-Updates verteilen (optional)

Installer (z. B. `Shellport-Setup-1.2.1.exe`) in den Ordner
`/mnt/tank/shellport/releases/windows-x86_64/` legen, Linux-Pakete nach
`releases/linux-x86_64/`. Die Shellport-Apps finden das Update von selbst.

## 10. Sicherung

Alles liegt in `/mnt/tank/shellport/data`. Am einfachsten:
**Data Protection → Periodic Snapshot Tasks** für das Dataset anlegen, in dem
dieser Ordner liegt (`tank/shellport` bzw. `tank`).
Die Daten sind Ende-zu-Ende-verschlüsselt; ohne Konto-Passwort kann niemand
etwas damit anfangen.

Zusätzlich kannst du in der App unter **Settings → Backup** jederzeit eine
verschlüsselte Exportdatei aller Hosts, Schlüssel und Snippets speichern.

## 11. Von unterwegs (HTTPS)

Läuft auf dem NAS schon ein Reverse-Proxy (Nginx Proxy Manager, Traefik,
Caddy …), dort einen Eintrag auf `http://IP-DES-NAS:18080` anlegen und
im YAML `SHELLPORT_TRUST_PROXY: "true"` setzen. Wichtig: Der Proxy muss
Anfragen bis zu 90 Sekunden offen halten (der Sync wartet bis zu 30 Sekunden
auf Änderungen). In der App lautet die Adresse dann `https://deine-domain`.

## 12. Wenn etwas nicht geht

- **App startet nicht, Log sagt „Permission denied“**: Die Ordner unter
  `/mnt/tank/shellport` gehören nicht `apps` (568) – Schritt 3 prüfen
  (`ls -ln /mnt/tank/shellport` muss `568 568` zeigen).
- **„bind source path does not exist“**: Die Ordner `data` und `releases`
  fehlen – Schritt 3.
- **„No such image“ / „pull access denied“**: Das Image fehlt auf dem NAS –
  Schritt 4 wiederholen. Prüfen: `ssh truenas_admin@IP sudo docker images | grep shellport`.
- **„SHELLPORT_SIGNUP=invite needs SHELLPORT_INVITE_CODE“**: Einladungscode
  im YAML eintragen.
- **Port belegt**: im YAML z. B. `"18081:8080"` eintragen und in der App die
  Adresse anpassen.
- **Konten verwalten**: im YAML `SHELLPORT_ADMIN_TOKEN` setzen, dann in der
  TrueNAS-Shell `sudo docker exec shellport-server shellport-server admin users`.
