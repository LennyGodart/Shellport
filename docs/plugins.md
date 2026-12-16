# Plugins

Ein Plugin ist eine feste Aufgabe für deine Server: ein Skript, das Shellport per SSH laufen lässt, und wenn gewünscht ein Programm auf deinem PC, das die Antwort liest. Auf dem Server wird nichts installiert.

## Aufbau

Ein Plugin ist ein Ordner mit einer `plugin.json` und seinem Skript:

```text
wiz/
├── plugin.json
└── scan.sh
```

```json
{
  "id": "wiz",
  "name": "Speicherplatz",
  "version": "1.0.0",
  "description": "Zeigt, was auf dem Server den Platz belegt",
  "actions": [
    {
      "id": "scan",
      "title": "Speicherplatz anzeigen",
      "script": "scan.sh",
      "sudo": true,
      "read_only": true,
      "timeout_seconds": 900,
      "max_output_mb": 64,
      "params": [
        { "name": "path", "type": "path", "default": "/" },
        { "name": "depth", "type": "integer", "default": 2, "min": 1, "max": 6, "local": true }
      ],
      "handler": ["C:\\Tools\\wiz.exe", "--shellport"],
      "open": ["C:\\Tools\\wizgui.exe", "{host}:{path}"]
    }
  ]
}
```

| Feld | Bedeutung |
|---|---|
| `script` | Datei im Plugin-Ordner, läuft auf dem Server mit `sh` (höchstens 96 KB) |
| `sudo` | braucht Administratorrechte. Ist der Benutzer schon root, wird kein sudo benutzt |
| `read_only` | nur eine Angabe des Plugins (geht als `readOnlyHint` an die KI). Sie schützt nichts |
| `timeout_seconds` | 1 bis 3600, danach wird das Skript auf dem Server beendet (Standard 120) |
| `max_output_mb` | 1 bis 64 (Standard 64) |
| `params` | `path` (beginnt mit `/`), `integer` (`min`, `max`), `choice` (`choices`), `text` (bis 200 Zeichen). Mit `"local": true` geht der Wert nur an das Programm am PC |
| `handler` | Programm am PC mit vollem Pfad. Bekommt die Ausgabe des Skripts auf stdin, seine Ausgabe ist das Ergebnis. Es startet in seinem eigenen Ordner; ein Argument, das eine Datei im Plugin-Ordner nennt (z. B. `lesen.py`), bekommt es mit vollem Pfad |
| `open` | Programm, das ein Rechtsklick auf einen Server startet. `{host}` und `{path}` werden eingesetzt |

## Im Skript

Die Werte kommen als Argumente, in der Reihenfolge aus `params` (ohne die mit `local`). Sie werden nie in den Skripttext eingesetzt.

```sh
du -x -d 1 -k "$1" | sort -rn | head -n 20
```

## Im Programm am PC

| Variable | Inhalt |
|---|---|
| `SHELLPORT_HOST` | Name des Servers |
| `SHELLPORT_EXIT` | Exit-Code des Skripts |
| `SHELLPORT_STDERR` | Pfad einer Datei mit der Fehlerausgabe des Skripts |
| `SHELLPORT_PARAM_<NAME>` | die Werte, z. B. `SHELLPORT_PARAM_DEPTH` |

Passwörter und Schlüssel bekommt es nie.

## Einrichten und erlauben

1. **Einstellungen → Plugins → Plugin hinzufügen**, Ordner wählen.
2. Shellport zeigt das ganze Skript, ob es sudo braucht und welches Programm startet. Erst nach **Einrichten** gibt es das Plugin.
3. Vor jedem Lauf fragt Shellport. Pro Server kannst du **Immer** wählen.
4. Ändert sich die `plugin.json`, das Skript oder das Programm, fragt Shellport wieder und zeigt, was sich geändert hat. Dauerhaft erlaubt wird die neue Version nur unter **Einstellungen → Plugins**.
5. Auf Servern, die für die KI „nur lesen“ sind, läuft kein Plugin, bis du es dort einzeln erlaubst.

Eine KI kann Plugins benutzen, aber nicht einrichten, ändern oder freigeben. Jeder Lauf steht im Protokoll.

## Auf mehreren Geräten

Bist du beim Sync angemeldet, kommen deine Plugins auf alle deine Geräte mit, verschlüsselt wie deine Hosts (abschaltbar unter **Einstellungen → Sync → Plugins synchronisieren**).

- Ein neues Plugin, eine neue Version und auch das Entfernen gehen an alle Geräte. Ersetzte und entfernte Ordner bleiben im Shellport-Datenordner unter `plugin-backups`.
- Erlaubt wird auf jedem Gerät einzeln. Bei einer neuen Version kannst du beim Erlauben deine bisherigen Freigaben behalten.
- Mit geht der Plugin-Ordner (bis 500 KB). Programme aus `handler` und `open` musst du auf jedem PC selbst installieren.

## Benutzen

**Aus einer KI** (über den MCP-Server von Shellport): Jede Aktion ist ein Werkzeug `plugin_<id>_<aktion>`, hier `plugin_wiz_scan`.

**Aus einem anderen Programm:**

```powershell
Shellport.exe --plugin-run wiz scan --host NAS --param path=/volume1 --raw
```

`--raw` gibt die Ausgabe des Skripts unverändert aus, ohne das Programm am PC. Es gelten dieselben Erlaubnisse wie für die KI.

| Exit-Code | Bedeutung |
|---|---|
| 0 | gut |
| 2 | falsche Argumente |
| 3 | nicht freigegeben oder abgelehnt |
| 4 | Server nicht erreichbar |
| 5 | Zeit abgelaufen (Lauf zu lang oder niemand hat die Frage beantwortet) |
| sonst | der Code des Skripts |

Die freigegebenen Server, mit Name, Benutzer und ob sie gerade antworten:

```powershell
Shellport.exe --hosts-json
```
