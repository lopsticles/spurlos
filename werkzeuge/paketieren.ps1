# Baut den portablen Programmordner:
#
#   release\VideoEditor-nativ\
#   ├─ VideoEditor.exe
#   ├─ ffmpeg.exe              (Export)
#   ├─ avcodec-*.dll, …        FFmpeg (gpl-shared, Version fest in nativ\ffmpeg)
#   ├─ FFMPEG-LICENSE.txt
#   └─ daten\                  Projekte (nur Pfade+Zeiten), Einstellungen
#
# Gebaut wird ohne Internet (Abhaengigkeiten liegen in nativ\crates).
# Aufruf: powershell -ExecutionPolicy Bypass -File werkzeuge\paketieren.ps1
#
# Der Ordnername bleibt bewusst gleich: Norton sperrt auf dem Entwicklungs-PC neue,
# unsignierte exe-Dateien in frischen Ordnern, in diesem bekannten Ordner nicht.

$ErrorActionPreference = "Stop"
$env:Path = "$env:USERPROFILE\.cargo\bin;" + [Environment]::GetEnvironmentVariable('Path','Machine') + ';' + [Environment]::GetEnvironmentVariable('Path','User')
$wurzel = Split-Path $PSScriptRoot -Parent
Set-Location (Join-Path $wurzel "nativ")

cargo build --release --offline --locked
if ($LASTEXITCODE -ne 0) { throw "Build fehlgeschlagen" }

$ziel = Join-Path $wurzel "release\VideoEditor-nativ"
if (Test-Path $ziel) {
    # daten\ des Nutzers bleibt erhalten
    Get-ChildItem -LiteralPath $ziel | Where-Object Name -ne "daten" |
        ForEach-Object { Remove-Item -LiteralPath $_.FullName -Recurse -Force }
} else {
    New-Item -ItemType Directory -Force $ziel | Out-Null
}
New-Item -ItemType Directory -Force (Join-Path $ziel "daten") | Out-Null

Copy-Item "target\release\VideoEditor.exe" $ziel
Copy-Item "ffmpeg\bin\*.dll", "ffmpeg\bin\ffmpeg.exe" $ziel
Copy-Item "ffmpeg\LICENSE.txt" (Join-Path $ziel "FFMPEG-LICENSE.txt")
Copy-Item (Join-Path $wurzel "LICENSE") (Join-Path $ziel "LICENSE.txt")
Copy-Item (Join-Path $wurzel "README.md") $ziel

# GPL: woher die mitgelieferten FFmpeg-Dateien stammen (Version aus der exe selbst)
$ffv = (& "ffmpeg\bin\ffmpeg.exe" -hide_banner -version | Select-Object -First 1)
@"
Die mitgelieferten FFmpeg-Dateien (ffmpeg.exe, av*.dll, sw*.dll) sind unveraendert
aus den Builds von BtbN (gpl-shared, GPL Version 3) uebernommen.

$ffv

Quellcode FFmpeg:          https://git.ffmpeg.org/ffmpeg.git  (Tag/Commit aus der Versionszeile oben)
Build-Skripte und Quellen: https://github.com/BtbN/FFmpeg-Builds
Lizenz:                    FFMPEG-LICENSE.txt
"@ | Set-Content -Encoding utf8 (Join-Path $ziel "FFMPEG-QUELLEN.txt")

$groesse = (Get-ChildItem $ziel -Recurse -File | Measure-Object Length -Sum).Sum / 1MB
"Fertig: $ziel  ({0:N0} MB)" -f $groesse
