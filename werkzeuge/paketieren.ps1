# Baut den portablen Programmordner:
#
#   release\VideoEditor\
#   ├─ VideoEditor.exe
#   ├─ ffmpeg.exe / ffprobe.exe
#   ├─ webview2\        (optional, wenn unter vendor\webview2 vorhanden)
#   └─ daten\
#
# Aufruf: powershell -ExecutionPolicy Bypass -File werkzeuge\paketieren.ps1

$ErrorActionPreference = "Stop"
$env:Path = [Environment]::GetEnvironmentVariable('Path','Machine') + ';' + [Environment]::GetEnvironmentVariable('Path','User')
$wurzel = Split-Path $PSScriptRoot -Parent
Set-Location $wurzel

npx tauri build --no-bundle
if ($LASTEXITCODE -ne 0) { throw "Build fehlgeschlagen" }

$ziel = Join-Path $wurzel "release\VideoEditor"
if (Test-Path $ziel) {
    # daten\ des Nutzers (Projekte, Einstellungen) bleibt erhalten
    Get-ChildItem -LiteralPath $ziel | Where-Object Name -ne "daten" |
        ForEach-Object { Remove-Item -LiteralPath $_.FullName -Recurse -Force }
} else {
    New-Item -ItemType Directory -Force $ziel | Out-Null
}
New-Item -ItemType Directory -Force (Join-Path $ziel "daten") | Out-Null

Copy-Item "src-tauri\target\release\VideoEditor.exe" $ziel
Copy-Item "vendor\ffmpeg.exe", "vendor\ffprobe.exe" $ziel
if (Test-Path "vendor\FFMPEG-LICENSE.txt") { Copy-Item "vendor\FFMPEG-LICENSE.txt" $ziel }
if (Test-Path "vendor\webview2\msedgewebview2.exe") {
    Copy-Item "vendor\webview2" (Join-Path $ziel "webview2") -Recurse
}

$groesse = (Get-ChildItem $ziel -Recurse -File | Measure-Object Length -Sum).Sum / 1MB
"Fertig: $ziel  ({0:N0} MB)" -f $groesse
