# VideoEditor

Portabler, CapCut-ähnlicher Videoeditor für Windows. Tauri 2 (Rust) + Web-Oberfläche,
FFmpeg mit Intel QSV (Arc B580). Plan: Obsidian-Vault `Projekte/Videoeditor/Videoeditor-Plan.md`.

## Harte Regel: keine Kopien der Videos

- Vorschau liest das Original per internem `media:`-Protokoll in 4-MB-Blöcken (nur RAM,
  `Cache-Control: no-store`). Die Oberfläche kennt nur IDs, keine Pfade.
- Nur Dateien, die der Nutzer im Dialog wählt oder ins Fenster zieht, sind lesbar.
- Vorschaubilder entstehen nur in `<canvas>` im RAM.
- WebView2-Profil (`daten\webview2-profil`) wird bei jedem Start gelöscht,
  Disk- und Media-Cache sind abgeschaltet, kein Crash-Reporter.
- Die exe ist von der Windows-Fehlerberichterstattung ausgenommen, Panik = sofortiges Ende.

## Ordner

| Pfad | Inhalt |
|---|---|
| `src/` | Oberfläche (TypeScript, ohne Framework) |
| `src-tauri/src/` | Rust-Kern: `medien.rs` (ffprobe, Protokoll), `haertung.rs`, `pfade.rs` |
| `werkzeuge/paketieren.ps1` | baut `release\VideoEditor\` (portabel) |
| `werkzeuge/haerten.ps1` | **als Admin**: Firewall-Sperre, Auslagerungsdatei, WER-Dumps |
| `vendor/` | ffmpeg/ffprobe (BtbN GPL 9.0, mit libvpl) und fester WebView2-Stand – nicht im Git |

## Entwickeln

```powershell
npm install
npx tauri dev          # Debug mit Live-Reload
powershell -ExecutionPolicy Bypass -File werkzeuge\paketieren.ps1   # portabler Ordner
```

Automatischer Test im Debug-Build: `$env:VIDEOEDITOR_TESTIMPORT = "C:\a.mp4;C:\b.mp4"`
importiert beim Start und spielt ab (Statistik mit verworfenen Bildern eingeblendet).
Im Release-Build ist das ausgebaut.

## Netz

- WebView2 startet mit totem Proxy (`127.0.0.1:9`) und `--host-resolver-rules=MAP * ~NOTFOUND`
  – alles, was über den Chromium-Netzstapel läuft, kommt nicht raus.
- ffmpeg/ffprobe nur mit `-protocol_whitelist file`.
- Konto-Anbindung abgeschaltet: Der WebView2-Browserprozess fragte über den Windows-
  Kontomanager (WAM → WinHTTP, also am Proxy vorbei) Kontodaten bei Microsoft 365 ab
  (`substrate.office.com`, 52.97/52.98.x.x). Abgeschaltet über `--disable-features=
  msEdgeOSAccountInfoSubstrate,msImplicitSignin,msOneAuthWAM,…` (siehe `haertung.rs`).
  Ergebnis 2026-11-24: 10 von 10 Starts ohne Verbindung (vorher etwa jeder zweite).
- Weil der WebView2-Stand fest im Programmordner liegt, gilt das auf jedem PC gleich –
  keine Firewall-Einstellung nötig. Eine Firewall-Regel (`werkzeuge\haerten.ps1` bzw. in
  einer Fremd-Firewall wie Norton) bleibt als zweite Schicht sinnvoll.
- **Wichtig beim Aktualisieren des WebView2-Stands:** Feature-Namen können sich ändern →
  danach die Netzprüfung wiederholen.

## Tasten

| Taste | Funktion |
|---|---|
| Leertaste | Abspielen / Pause (Quelle oder Timeline) |
| ← / → | ein Bild zurück / vor |
| Umschalt + ← / → | eine Sekunde |
| J / K / L | 5 s zurück / Pause / abspielen |
| Pos1 / Ende | Anfang / Ende |
| S | am Abspielkopf teilen |
| Entf | ausgewählten Clip löschen (Lücke schließt sich) |
| Strg + Z / Strg + Y | Rückgängig / Wiederholen |
| + / − , Strg + Mausrad | Timeline zoomen |
| Umschalt + Z | ganze Timeline zeigen |
| M | Ton an/aus |
| I | Wiedergabe-Statistik |
| Strg + I | Importieren |
| Strg + E | Exportieren |

## Timeline (Stufe 2)

- Magnetische Hauptspur: Clips liegen lückenlos hintereinander.
- Clip aus dem Medienbereich ziehen (Einfügemarke zeigt die Stelle), doppelklicken oder ＋ (anhängen).
- Clip ziehen = verschieben, Kante ziehen = trimmen (rechte Kante rastet am Abspielkopf ein).
- Export: ein ffmpeg-Aufruf, Filtergraph aus der Timeline, Hardware-Dekodierung (d3d11va)
  und -Kodierung (QSV) auf der Arc, VFR → feste Bildrate, HDR → SDR per Tonemapping
  (oder HDR behalten bei HEVC/AV1), keine Metadaten der Quellen (GPS!). Abbruch oder Fehler
  löschen die unfertige Zieldatei.
- Debug-Test: `VIDEOEDITOR_TESTEXPORT=C:\ziel.mp4` zusätzlich zu `VIDEOEDITOR_TESTIMPORT`
  teilt, löscht und exportiert automatisch.
