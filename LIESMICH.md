# VideoEditor

Portabler, privater Videoeditor für Windows. Native Oberfläche in Rust direkt auf
den in Windows eingebauten Schnittstellen (Win32, Direct3D 11/12, Direct2D,
DirectWrite, WASAPI). Einziger fremder Baustein ist **FFmpeg** (Dekodieren,
Export). Plan und Stand: Obsidian-Vault `Projekte/Videoeditor/`.

Die frühere Fassung mit Tauri/WebView2 liegt im Git unter dem Tag `webview-stand`.

## Harte Regel: keine Kopien der Videos

- Vorschau, Filmstreifen und Ton entstehen nur im Arbeitsspeicher bzw. auf der
  Grafikkarte. Es gibt keinen Zwischenspeicher auf der Platte.
- Geschrieben wird nur der Export – direkt aus den Originalen in die Zieldatei.
  Bricht er ab oder scheitert er, wird die unfertige Datei gelöscht.
- Kein Windows-Dateidialog: Der würde Vorschaubilder im `thumbcache` ablegen und
  „Zuletzt verwendet“ füllen. Der eigene Datei-Browser liest nur Name, Größe, Datum.
  Netzlaufwerke werden nicht angezeigt, Cloud-Platzhalter sind nicht wählbar.
- Keine Metadaten der Quellen im Export (Handyvideos enthalten oft den GPS-Ort).
- Das Programm enthält keinen Netzwerkcode; FFmpeg öffnet nur lokale Dateien
  (`protocol_whitelist=file`). Geprüft: 10 Starts mit Wiedergabe → 0 Verbindungen.
- Die exe ist von der Windows-Fehlerberichterstattung ausgenommen, keine Dumps.

## Ordner

| Pfad | Inhalt |
|---|---|
| `nativ/src/` | Rust: Oberfläche, Player, Timeline, Export |
| `nativ/bruecke/` | eigene C-Brücke zu FFmpeg (Analyse, Dekodieren, Vorschaubilder) |
| `nativ/ressourcen/` | Versionsangaben und Manifest der exe |
| `nativ/crates/` | eingefrorene `windows`-Crate (`cargo vendor`) – nicht im Git |
| `nativ/ffmpeg/` | FFmpeg 9.0 gpl-shared (BtbN), Header + DLLs – nicht im Git |
| `werkzeuge/paketieren.ps1` | baut `release\VideoEditor-nativ\` (portabel, ~183 MB) |
| `werkzeuge/haerten.ps1` | **als Admin**: Firewall-Sperre, Auslagerungsdatei, WER-Dumps |

## Bauen

Voraussetzungen: Rust (MSVC), Visual Studio Build Tools (C-Compiler für die Brücke).
Gebaut wird ohne Internet.

```powershell
cd nativ
cargo build                 # Debug
cargo test                  # Unit-Tests
powershell -ExecutionPolicy Bypass -File ..\werkzeuge\paketieren.ps1   # portabler Ordner
```

Automatische Tests im Debug-Build (im Release ausgebaut):

| Variable | Wirkung |
|---|---|
| `VIDEOEDITOR_TESTIMPORT=a.mp4;b.mp4` | beim Start importieren |
| `VIDEOEDITOR_TESTABSPIELEN=1` | sofort abspielen, am Ende Statistik auf stderr |
| `VIDEOEDITOR_TESTTIMELINE=n` | alles an die Timeline, jeden Clip in n Teile |
| `VIDEOEDITOR_TESTEXPORT=ziel.mp4` | Timeline sofort exportieren |
| `VIDEOEDITOR_MESSEN=1` | Zeitmessung (Dekodieren, Hochladen) alle 2 s |

**Virenscanner:** Neue, unsignierte Builds können als unbekannt blockiert werden
(Norton: „IDP.HELU“). Für die Weitergabe ist eine Code-Signatur vorgesehen.

## Technik in Kürze

- **Dekodieren:** GPU in der Reihenfolge D3D12 → D3D11 → Software. D3D12-Bilder
  holt die Brücke über einen Puffer im Grafikspeicher in den RAM (4–7 ms je
  4K-Bild); ein eigener Shader rechnet YUV → RGB, dreht und bildet HDR mit
  derselben Kurve wie der Export auf SDR ab.
- **Ton:** WASAPI, ein durchgehender Tonstrom über alle Clips; die Geräteposition
  ist die Uhr, das Bild folgt ihr.
- **Timeline:** magnetische Hauptspur; immer aktueller + nächster Clip vorbereitet.
- **Export:** ein `ffmpeg.exe`-Aufruf mit Filtergraph. Dekodierung erst schnell
  (d3d11va); meldet FFmpeg kaputte Bilder (sehr hohe Bitraten), automatischer
  Neustart mit d3d12va. Kodierer: Intel QSV → NVIDIA NVENC → AMD AMF → Software.
  HDR wird in SDR umgerechnet oder (HEVC/AV1) behalten; VFR → feste Bildrate.

## Tasten

| Taste | Funktion |
|---|---|
| Leertaste, K / L | Abspielen / Pause |
| ← / → | ein Bild zurück / vor |
| Umschalt + ← / → | eine Sekunde |
| J | 5 Sekunden zurück |
| Pos1 / Ende | Anfang / Ende |
| S | Clip am Kopf teilen |
| Entf | gewählten Clip löschen (bzw. Medium im Medienbereich) |
| Strg+Z / Strg+Y | Rückgängig / Wiederholen |
| + / − , Strg+Mausrad | Timeline-Zoom |
| Strg+I | Importieren |
| Strg+E | Exportieren |
| I | Statistik (Dekoder, verworfene Bilder, Puffer, A/V) |
