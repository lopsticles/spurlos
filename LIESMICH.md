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

## Tasten

| Taste | Funktion |
|---|---|
| Leertaste | Abspielen / Pause |
| ← / → | ein Bild zurück / vor |
| Umschalt + ← / → | eine Sekunde |
| J / K / L | 5 s zurück / Pause / abspielen |
| Pos1 / Ende | Anfang / Ende |
| M | Ton an/aus |
| I | Wiedergabe-Statistik |
| Strg + I | Importieren |
