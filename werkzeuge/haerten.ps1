# Windows-Reste abdichten fuer Spurlos. Braucht Adminrechte.
#
# 1. Auslagerungsdatei beim Herunterfahren leeren (ClearPageFileAtShutdown).
#    Nebenwirkung: Herunterfahren dauert etwas laenger (je nach RAM einige Sekunden
#    bis wenige Minuten). Gilt systemweit, wirkt nach dem naechsten Neustart.
# 2. Windows-Fehlerberichterstattung legt fuer Spurlos.exe und ffmpeg.exe
#    keine Speicherabbilder an (WER LocalDumps, DumpCount=0).
#    Der Videoeditor selbst nimmt sich zusaetzlich von WER aus und legt keine
#    eigenen Dumps an.
# 3. Windows-Firewall: ein- und ausgehender Verkehr wird fuer Spurlos.exe und
#    ffmpeg.exe gesperrt. Das Programm enthaelt keinen Netzwerkcode und ffmpeg liest
#    nur lokale Dateien (protocol_whitelist=file) - die Regeln sind die zweite
#    Schicht. Sie haengen am Pfad: nach dem Verschieben des Programmordners das
#    Skript erneut ausfuehren.
#
# Empfohlen dazu: BitLocker auf dem Laufwerk mit den Videos und dem Systemlaufwerk.
#
# Aufruf (als Administrator):
#   powershell -ExecutionPolicy Bypass -File werkzeuge\haerten.ps1
#   powershell -ExecutionPolicy Bypass -File werkzeuge\haerten.ps1 -Rueckgaengig
#
# -Programmordner: Ordner mit Spurlos.exe (Standard: release\VideoEditor-nativ)

param(
    [switch]$Rueckgaengig,
    [string]$Programmordner = (Join-Path (Split-Path $PSScriptRoot -Parent) "release\VideoEditor-nativ")
)

$istAdmin = ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
if (-not $istAdmin) {
    Write-Host "Bitte als Administrator starten." -ForegroundColor Yellow
    exit 1
}

$mm  = "HKLM:\SYSTEM\CurrentControlSet\Control\Session Manager\Memory Management"
$wer = "HKLM:\SOFTWARE\Microsoft\Windows\Windows Error Reporting\LocalDumps"
$programme = @("Spurlos.exe", "ffmpeg.exe")
# Eintraege frueherer Versionen (WebView2, Name "VideoEditor"), werden mit entfernt
$alt = @("msedgewebview2.exe", "VideoEditor.exe")

$regelGruppe = "Spurlos offline"
Remove-NetFirewallRule -Group "VideoEditor offline" -ErrorAction SilentlyContinue
foreach ($p in $alt) { Remove-Item (Join-Path $wer $p) -Recurse -ErrorAction SilentlyContinue }

if ($Rueckgaengig) {
    Remove-NetFirewallRule -Group $regelGruppe -ErrorAction SilentlyContinue
    Set-ItemProperty $mm -Name ClearPageFileAtShutdown -Value 0 -Type DWord
    foreach ($p in $programme + $alt) { Remove-Item (Join-Path $wer $p) -Recurse -ErrorAction SilentlyContinue }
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
$dateien = $programme | ForEach-Object { Join-Path $Programmordner $_ } | Where-Object { Test-Path $_ }
foreach ($d in $dateien) {
    foreach ($richtung in "Outbound", "Inbound") {
        New-NetFirewallRule -DisplayName "Spurlos sperren ($richtung): $(Split-Path $d -Leaf)" `
            -Group $regelGruppe -Direction $richtung -Program $d -Action Block -Profile Any | Out-Null
    }
}
Write-Host "Firewall: $(@($dateien).Count) Programmdateien gesperrt (ein- und ausgehend)" -ForegroundColor Green
$fremd = Get-CimInstance -Namespace root/SecurityCenter2 -ClassName FirewallProduct -ErrorAction SilentlyContinue |
    Where-Object displayName -notmatch "Windows"
if ($fremd) {
    Write-Host ("ACHTUNG: Aktive Fremd-Firewall ({0}) - die Windows-Firewall-Regeln oben werden dann NICHT angewendet." -f ($fremd.displayName -join ", ")) -ForegroundColor Yellow
    Write-Host "Das Programm enthaelt keinen Netzwerkcode; ffmpeg liest nur lokale Dateien." -ForegroundColor Yellow
    Write-Host "Fuer die zweite Schicht dort sperren: Spurlos.exe, ffmpeg.exe" -ForegroundColor Yellow
}

Write-Host "Auslagerungsdatei wird beim Herunterfahren geleert:  ja" -ForegroundColor Green
Write-Host "Keine Absturzabbilder fuer: $($programme -join ', ')" -ForegroundColor Green

$bl = Get-BitLockerVolume -ErrorAction SilentlyContinue | Select-Object MountPoint, ProtectionStatus
if ($bl) {
    Write-Host "`nBitLocker-Status:"
    $bl | Format-Table -AutoSize | Out-String | Write-Host
}
Write-Host "Wirksam nach dem naechsten Neustart."
