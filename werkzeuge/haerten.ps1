# Windows-Reste abdichten (aus dem Videoeditor-Plan). Braucht Adminrechte.
#
# 1. Auslagerungsdatei beim Herunterfahren leeren (ClearPageFileAtShutdown).
#    Nebenwirkung: Herunterfahren dauert etwas laenger (je nach RAM einige Sekunden
#    bis wenige Minuten). Gilt systemweit, wirkt nach dem naechsten Neustart.
# 2. Windows-Fehlerberichterstattung legt fuer VideoEditor.exe und die
#    WebView2-Prozesse keine Speicherabbilder an (WER LocalDumps, DumpCount=0).
#    Der Videoeditor selbst schaltet zusaetzlich WER fuer sich ab und legt keine
#    eigenen Dumps an.
#
# Empfohlen dazu: BitLocker auf dem Laufwerk mit den Videos und dem Systemlaufwerk.
#
# Aufruf (als Administrator):
#   powershell -ExecutionPolicy Bypass -File werkzeuge\haerten.ps1
#   powershell -ExecutionPolicy Bypass -File werkzeuge\haerten.ps1 -Rueckgaengig

# 3. Windows-Firewall: ausgehender und eingehender Verkehr wird fuer alle
#    Programmdateien des Videoeditors gesperrt (VideoEditor.exe, ffmpeg, ffprobe,
#    die eigene WebView2 im Unterordner webview2\). Die System-WebView2 anderer
#    Programme bleibt unberuehrt. Regeln haengen am Pfad: nach dem Verschieben
#    des Programmordners das Skript erneut ausfuehren.
#
# -Programmordner: Ordner mit VideoEditor.exe (Standard: release\VideoEditor)

param(
    [switch]$Rueckgaengig,
    [string]$Programmordner = (Join-Path (Split-Path $PSScriptRoot -Parent) "release\VideoEditor")
)

$istAdmin = ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
if (-not $istAdmin) {
    Write-Host "Bitte als Administrator starten." -ForegroundColor Yellow
    exit 1
}

$mm  = "HKLM:\SYSTEM\CurrentControlSet\Control\Session Manager\Memory Management"
$wer = "HKLM:\SOFTWARE\Microsoft\Windows\Windows Error Reporting\LocalDumps"
$programme = @("VideoEditor.exe", "msedgewebview2.exe")

$regelGruppe = "VideoEditor offline"

if ($Rueckgaengig) {
    Remove-NetFirewallRule -Group $regelGruppe -ErrorAction SilentlyContinue
    Set-ItemProperty $mm -Name ClearPageFileAtShutdown -Value 0 -Type DWord
    foreach ($p in $programme) { Remove-Item (Join-Path $wer $p) -Recurse -ErrorAction SilentlyContinue }
    Write-Host "Zurueckgesetzt." -ForegroundColor Green
    exit 0
}

Set-ItemProperty $mm -Name ClearPageFileAtShutdown -Value 1 -Type DWord
foreach ($p in $programme) {
    $k = Join-Path $wer $p
    New-Item $k -Force | Out-Null
    Set-ItemProperty $k -Name DumpCount -Value 0 -Type DWord
    Set-ItemProperty $k -Name DumpType  -Value 0 -Type DWord
}

# Firewall: alte Regeln der Gruppe ersetzen
$Programmordner = (Resolve-Path $Programmordner -ErrorAction Stop).Path
Remove-NetFirewallRule -Group $regelGruppe -ErrorAction SilentlyContinue
$dateien = @("VideoEditor.exe", "ffmpeg.exe", "ffprobe.exe") | ForEach-Object { Join-Path $Programmordner $_ }
$wv = Join-Path $Programmordner "webview2"
if (Test-Path $wv) { $dateien += Get-ChildItem $wv -Recurse -Filter *.exe | ForEach-Object FullName }
else { Write-Host "Hinweis: kein eigener webview2\-Ordner - die System-WebView2 wird NICHT gesperrt." -ForegroundColor Yellow }
foreach ($d in $dateien | Where-Object { Test-Path $_ }) {
    foreach ($richtung in "Outbound", "Inbound") {
        New-NetFirewallRule -DisplayName "VideoEditor sperren ($richtung): $(Split-Path $d -Leaf)" `
            -Group $regelGruppe -Direction $richtung -Program $d -Action Block -Profile Any | Out-Null
    }
}
Write-Host "Firewall: $(@($dateien).Count) Programmdateien gesperrt (ein- und ausgehend)" -ForegroundColor Green
$fremd = Get-CimInstance -Namespace root/SecurityCenter2 -ClassName FirewallProduct -ErrorAction SilentlyContinue |
    Where-Object displayName -notmatch "Windows"
if ($fremd) {
    Write-Host ("ACHTUNG: Aktive Fremd-Firewall ({0}) - die Windows-Firewall-Regeln oben werden dann NICHT angewendet." -f ($fremd.displayName -join ", ")) -ForegroundColor Yellow
    Write-Host "Das Programm sperrt sein Netz zusaetzlich selbst (toter Proxy + keine Namensaufloesung)." -ForegroundColor Yellow
    Write-Host "Fuer die zweite Schicht dort sperren: VideoEditor.exe, ffmpeg.exe, ffprobe.exe, webview2\msedgewebview2.exe" -ForegroundColor Yellow
}

Write-Host "Auslagerungsdatei wird beim Herunterfahren geleert:  ja" -ForegroundColor Green
Write-Host "Keine Absturzabbilder fuer: $($programme -join ', ')" -ForegroundColor Green

$bl = Get-BitLockerVolume -ErrorAction SilentlyContinue | Select-Object MountPoint, ProtectionStatus
if ($bl) {
    Write-Host "`nBitLocker-Status:"
    $bl | Format-Table -AutoSize | Out-String | Write-Host
}
Write-Host "Wirksam nach dem naechsten Neustart."
