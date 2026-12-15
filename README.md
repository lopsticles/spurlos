# Spurlos – privater Videoeditor für Windows

Ein Videoeditor, der **keine Spuren hinterlässt**: Er legt keine Vorschaubilder,
Zwischendateien oder Caches auf der Platte an, öffnet keine Netzwerkverbindung und
schreibt keine Metadaten der Quellen (z. B. den GPS-Ort von Handyvideos) in den Export.
Auf die Platte geschrieben wird genau eine Datei: das fertige Video.

*English summary: a private, portable video editor for Windows. Native Rust UI on
Win32/Direct3D 11/Direct2D/WASAPI, FFmpeg for decoding and export. It never writes
thumbnails, caches or temp files, contains no network code and strips source metadata
(e.g. GPS) from exports. UI and docs are in German.*

## Was es kann

- **Import** von Videos, Fotos und Ton (Dialog oder Drag & Drop): Handyvideos mit
  Drehung, variabler Bildrate, HDR (HLG/PQ) und 10 Bit
- **Player** direkt aus dem Original, Dekodierung auf der Grafikkarte (D3D12 → D3D11 →
  Software), eigener Shader für YUV → RGB und HDR → SDR
- **Timeline** als magnetische Hauptspur: teilen, trimmen, verschieben, Rückgängig/
  Wiederholen (200 Schritte), Zoom, Filmstreifen
- **Ton**: Tonspuren, Ton abtrennen, Lautstärke, Ein-/Ausblenden, Wellenform
- **Bild**: Helligkeit, Kontrast, Sättigung, Drehen, Zuschnitt, Tempo (Ton mit gleicher Tonhöhe)
- **Bild-in-Bild**: mehrere Überlagerungsspuren mit Lage, Größe, Deckkraft, transparente PNGs
- **Texte**: Schrift, Farbe, Schatten, Kasten, Ein-/Ausblenden, im Bild verschieben und skalieren
- **Übergänge**: Überblenden, Schwarzblende, Wischen, Schieben, Zoom
- **Projekte**: Speichern/Öffnen (reiner Text: nur Pfade und Schnittdaten),
  automatische Sicherung
- **Export** als MP4 (H.264, HEVC, AV1) mit Hardware-Kodierung über Intel QSV, NVIDIA NVENC
  oder AMD AMF, sonst Software; HDR in SDR umrechnen oder (HEVC/AV1) behalten.
  Vorschau und Export rechnen mit denselben Formeln, was man sieht, kommt heraus.

## Datenschutz: die Regeln

- **Keine Kopien der Videos.** Vorschau, Filmstreifen und Wellenform entstehen nur im
  Arbeitsspeicher bzw. auf der Grafikkarte. Es gibt keinen Zwischenspeicher auf der Platte.
- **Export direkt aus den Originalen** in die Zieldatei. Bricht er ab oder scheitert er,
  wird die unfertige Datei gelöscht. Originale werden nie überschrieben.
- **Kein Windows-Dateidialog.** Der würde Vorschaubilder im `thumbcache` ablegen und
  „Zuletzt verwendet“ füllen. Der eigene Datei-Browser liest nur Name, Größe und Datum.
  Netzlaufwerke werden nicht angezeigt, Cloud-Platzhalter sind nicht wählbar.
- **Keine Metadaten der Quellen im Export.**
- **Kein Netz.** Das Programm enthält keinen Netzwerkcode; FFmpeg öffnet nur lokale
  Dateien (`protocol_whitelist=file`).
- **Keine Absturzabbilder.** Die exe nimmt sich von der Windows-Fehlerberichterstattung aus.
- **Portabel.** Alles liegt in einem Ordner; Projekte und Einstellungen in `daten\`
  daneben. Löschen des Ordners entfernt das Programm vollständig.

Optional, als Administrator: `werkzeuge\haerten.ps1` lässt Windows die Auslagerungsdatei
beim Herunterfahren leeren, schaltet Absturzabbilder für `VideoEditor.exe` und
`ffmpeg.exe` ab und sperrt beide zusätzlich in der Windows-Firewall
(`-Rueckgaengig` macht alles rückgängig).

## Herunterladen und starten

Unter [Releases](../../releases) liegt eine Zip-Datei: entpacken, `VideoEditor.exe`
starten. Keine Installation nötig. Voraussetzung: Windows 10/11 (64 Bit) mit einer
Direct3D-11-fähigen Grafikkarte.

**Hinweis:** Die exe ist nicht signiert. Windows SmartScreen zeigt deshalb beim ersten
Start „Der Computer wurde durch Windows geschützt“ (→ *Weitere Informationen* →
*Trotzdem ausführen*), und manche Virenscanner melden neue, unbekannte Programme.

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
| Strg+N / Strg+O / Strg+S | Neues Projekt / Öffnen / Speichern |
| Strg+I | Importieren |
| Strg+E | Exportieren |
| I | Statistik (Dekoder, verworfene Bilder, Puffer, A/V) |

## Selbst bauen

Voraussetzungen: [Rust](https://rustup.rs) (Toolchain `x86_64-pc-windows-msvc`) und die
Visual Studio Build Tools mit C++ (für die C-Brücke zu FFmpeg).

1. **Abhängigkeiten einfrieren** (einmalig, braucht Internet). Einzige Crate ist
   `windows` von Microsoft; danach wird ohne Internet gebaut:
   ```powershell
   cd nativ
   cargo vendor crates
   ```
2. **FFmpeg** (gpl-shared, Version 9.0) von
   [BtbN/FFmpeg-Builds](https://github.com/BtbN/FFmpeg-Builds/releases) laden, z. B.
   `ffmpeg-n9.0-latest-win64-gpl-shared-9.0.zip`, und so nach `nativ\ffmpeg\` entpacken,
   dass dort `bin\`, `include\`, `lib\` und `LICENSE.txt` liegen.
3. **Bauen:**
   ```powershell
   cargo build                 # Debug
   cargo test                  # Unit-Tests
   powershell -ExecutionPolicy Bypass -File ..\werkzeuge\paketieren.ps1   # portabler Ordner
   ```
   Das Ergebnis liegt in `release\VideoEditor-nativ\`.

### Ordner

| Pfad | Inhalt |
|---|---|
| `nativ/src/` | Rust: Oberfläche, Player, Timeline, Export |
| `nativ/bruecke/` | eigene C-Brücke zu FFmpeg (Analyse, Dekodieren, Vorschaubilder, Tempo) |
| `nativ/ressourcen/` | Versionsangaben und Manifest der exe |
| `nativ/crates/` | eingefrorene Crates (`cargo vendor`), nicht im Git |
| `nativ/ffmpeg/` | FFmpeg-Header, -Bibliotheken und -DLLs, nicht im Git |
| `werkzeuge/paketieren.ps1` | baut `release\VideoEditor-nativ\` (portabel, ca. 185 MB) |
| `werkzeuge/haerten.ps1` | optional, **als Admin**: Auslagerungsdatei, Absturzabbilder, Firewall |

### Automatische Tests im Debug-Build

Im Release-Build sind diese Haken ausgebaut.

| Variable | Wirkung |
|---|---|
| `VIDEOEDITOR_TESTIMPORT=a.mp4;b.mp4` | beim Start importieren |
| `VIDEOEDITOR_TESTTIMELINE=n` | alles an die Timeline, jeden Clip in n Teile |
| `VIDEOEDITOR_TESTABSPIELEN=1` | sofort abspielen, am Ende Statistik auf stderr |
| `VIDEOEDITOR_TESTEXPORT=ziel.mp4` | Timeline sofort exportieren |
| `VIDEOEDITOR_TESTHDR=1` | Test-Export als HEVC mit „HDR behalten“ |
| `VIDEOEDITOR_TESTPROJEKT=p.veprojekt` | Projekt beim Start öffnen |
| `VIDEOEDITOR_TESTUEBERGANG=art,dauer` | Übergang an allen Schnitten (1 Überblenden … 5 Zoom) |
| `VIDEOEDITOR_TESTKOPF=sek` | Abspielkopf setzen |
| `VIDEOEDITOR_MESSEN=1` | Zeitmessung (Dekodieren, Hochladen) alle 2 s |

## Technik in Kürze

- **Oberfläche:** Win32-Fenster, Direct2D/DirectWrite zum Zeichnen, keine UI-Bibliothek.
- **Dekodieren:** GPU in der Reihenfolge D3D12 → D3D11 → Software. Ein eigener Shader
  rechnet YUV → RGB, dreht und bildet HDR mit derselben Kurve wie der Export auf SDR ab.
- **Ton:** WASAPI, ein durchgehender Tonstrom über alle Clips; die Geräteposition ist
  die Uhr, das Bild folgt ihr.
- **Export:** ein `ffmpeg.exe`-Aufruf mit einem Filtergraph aus der Timeline. Texte werden
  mit demselben Renderer wie in der Vorschau gezeichnet und als Rohbilder übergeben.

## Lizenz

[GPL-3.0](LICENSE). Das Programm nutzt [FFmpeg](https://ffmpeg.org) in der
GPL-Fassung (v3) von [BtbN/FFmpeg-Builds](https://github.com/BtbN/FFmpeg-Builds);
dessen Lizenz liegt dem Release als `FFMPEG-LICENSE.txt` bei, die Quellangaben in
`FFMPEG-QUELLEN.txt`.
