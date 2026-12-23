# Installs an app for the current user, starts its window from the Start menu entry, waits for it, closes it
# and removes the app (spec node ECO.REL.PKG.WIN). For a throw-away machine with a desktop.
#
#   packaging/windows/window.ps1 -Dist <package dir> -Package <id> -Program <name>
param(
    [Parameter(Mandatory)][string]$Dist,
    [Parameter(Mandatory)][string]$Package,
    [Parameter(Mandatory)][string]$Program
)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
$msi = @(Get-ChildItem $Dist -Filter "metrologymaven-$Package-*.msi" | Where-Object { $_.Name -match "^metrologymaven-$Package-\d" })
if ($msi.Count -ne 1) { throw "window.ps1: expected one MSI of $Package in $Dist" }
function Msi($Verb) {
    $p = Start-Process msiexec.exe -ArgumentList @("/$Verb", "`"$($msi[0].FullName)`"", '/qn', '/norestart') -Wait -PassThru
    if ($p.ExitCode -ne 0) { throw "window.ps1: msiexec /$Verb exit code $($p.ExitCode)" }
}
Msi 'i'
$menu = @(Get-ChildItem -Recurse ([Environment]::GetFolderPath('Programs')) -Filter 'Metrology Maven*.lnk')
if ($menu.Count -ne 1) { throw "window.ps1: expected one entry in the Start menu: $($menu.FullName)" }
$link = (New-Object -ComObject WScript.Shell).CreateShortcut($menu[0].FullName)
"Start menu: $($menu[0].BaseName) -> $($link.TargetPath), icon $($link.IconLocation)"
if (-not (Test-Path $link.TargetPath)) { throw 'window.ps1: the entry leads nowhere' }
if (-not (Test-Path ($link.IconLocation -replace ',-?\d+$'))) { throw "window.ps1: there is no icon: $($link.IconLocation)" }
"installed: {0:n1} MB" -f ((Get-ChildItem -Recurse (Split-Path (Split-Path $link.TargetPath)) | Measure-Object Length -Sum).Sum / 1MB)

$out = Join-Path ([IO.Path]::GetTempPath()) "mm-window-$PID.txt"
function Say([string]$Option) {
    $p = Start-Process $link.TargetPath -ArgumentList $Option -RedirectStandardOutput $out -RedirectStandardError "$out.err" -PassThru
    $null = $p.Handle
    if (-not $p.WaitForExit(60000)) { $p.Kill(); throw "window.ps1: $Option did not end within a minute" }
    @{ Code = $p.ExitCode; Text = "$(Get-Content -Raw $out)$(Get-Content -Raw "$out.err")".Trim() }
}
function Remove-App {
    Msi 'x'
    if (Test-Path $menu[0].FullName) { throw 'window.ps1: the entry is still in the Start menu' }
    if (Test-Path $link.TargetPath) { throw 'window.ps1: the program is still there' }
}
# A program that has no start screen says itself that it needs a project; from the Start menu it opens nothing.
# Then only installing and removing is tried, and the result says so.
if ((Say '--help').Text.Contains("usage: $Program <root:")) {
    "::warning title=window not on this base yet::$Program asks for a project and has no start screen"
    Remove-App
    "window.ps1: $Package installed and removed; its window was not tried"
    exit 0
}

$clock = [Diagnostics.Stopwatch]::StartNew()
Invoke-Item $menu[0].FullName
$shown = $null
while (-not $shown -and $clock.Elapsed.TotalSeconds -lt 60) {
    Start-Sleep -Milliseconds 50
    $shown = Get-Process $Program -ErrorAction SilentlyContinue | Where-Object MainWindowHandle -ne 0
}
if (-not $shown) {
    # What the program says for itself, and whether it is there at all.
    $all = @(Get-Process $Program -ErrorAction SilentlyContinue)
    "running: $($all.Count); $($all | ForEach-Object { "id $($_.Id), $([int]($_.WorkingSet64 / 1MB)) MB, processor $($_.CPU) s" })"
    $all | Stop-Process -Force
    $said = Join-Path ([IO.Path]::GetTempPath()) "mm-window-$PID.err"
    $p = Start-Process $link.TargetPath -RedirectStandardError $said -PassThru
    $null = $p.Handle
    if ($p.WaitForExit(20000)) { "it ends with $($p.ExitCode)" } else { 'it goes on running'; $p.Kill() }
    Get-Content $said
    throw "window.ps1: no window of $Program within a minute"
}
"window '$($shown.MainWindowTitle)' after $($clock.ElapsedMilliseconds) ms"
Start-Sleep 5
$shown.Refresh()
if ($shown.HasExited) { throw 'window.ps1: the program ended by itself' }
[void]$shown.CloseMainWindow()
if (-not $shown.WaitForExit(15000)) { $shown.Kill(); throw 'window.ps1: the program did not end when its window was closed' }

foreach ($i in 1..5) {
    $said = Say '--exit-after-first-frame'
    if ($said.Code -ne 0 -or $said.Text -notmatch '^first frame after \d+ ms') { throw "window.ps1: $($said.Code): $($said.Text)" }
    $said.Text
}
Remove-App
"window.ps1: $Package passed"
exit 0
