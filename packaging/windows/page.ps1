# Installs the built `fid` and follows docs/cli/first-report.md with it: every command, compared with the
# answer that the page shows. Run it as an administrator on a throw-away machine.
#
#   packaging/windows/page.ps1 -Dist <package dir> -Xtask <fid-xtask program>
param(
    [Parameter(Mandatory)][string]$Dist,
    [Parameter(Mandatory)][string]$Xtask
)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
$msi = @(Get-ChildItem $Dist -Filter 'metrologymaven-fid-*.msi' | Where-Object { $_.Name -match '^metrologymaven-fid-\d' })
if ($msi.Count -ne 1) { throw "page.ps1: expected one MSI of fid in $Dist" }
$xtask = (Resolve-Path $Xtask).Path
$page = (Resolve-Path (Join-Path $PSScriptRoot '..\..\docs\cli\first-report.md')).Path
$folder = Join-Path $env:USERPROFILE 'metrology'

function Msi($Verb) {
    $p = Start-Process msiexec.exe -ArgumentList @("/$Verb", "`"$($msi[0].FullName)`"", '/qn', '/norestart') -Wait -PassThru
    if ($p.ExitCode -ne 0) { throw "page.ps1: msiexec /$Verb exit code $($p.ExitCode)" }
}
Msi 'i'
# What a new terminal has.
$env:PATH = "$([Environment]::GetEnvironmentVariable('PATH', 'Machine'));$([Environment]::GetEnvironmentVariable('PATH', 'User'))"
"fid: $((Get-Command fid).Source)"
# The settings are only of this test, and the tests after it look at what an installation leaves there.
$settings = Join-Path $env:ProgramFiles 'Fiducial\settings.json'
if (Test-Path $settings) { throw "page.ps1: $settings is there already" }
function Remove-Settings {
    Remove-Item $settings
    $parent = Split-Path $settings
    if (-not (Get-ChildItem -Force $parent)) { Remove-Item $parent }
}
& $xtask page-run --page $page --folder $folder --settings
if ($LASTEXITCODE -ne 0) { throw 'page.ps1: the settings were not written' }
if (-not (Test-Path $settings)) { throw "page.ps1: the page does not name $settings" }
# While the page says that Windows cannot do it yet, the program has to say the same, and nothing else is tried.
# When one of the two changes alone, this fails.
if ([IO.File]::ReadAllText($page).Contains('**On Windows this version cannot allow a folder yet.**')) {
    $said = & fid project create-project --target root:work/try --label Try 2>&1 | Out-String
    $code = $LASTEXITCODE
    $said
    if ($code -ne 3 -or -not ($said -replace '\s+', ' ').Contains('cannot be approved on Windows yet')) {
        throw "page.ps1: exit code $code; the page says that Windows cannot allow a folder yet, and the program does not"
    }
    '::warning title=no project on Windows on this base yet::fid approves no folder on Windows, so the page was not followed'
    Remove-Settings
    Msi 'x'
    'page.ps1: the program and the page agree that Windows comes later'
    exit 0
}
# In Windows PowerShell 5.1, which every Windows has, and in PowerShell 7.
foreach ($shell in 'powershell', 'pwsh') {
    & $shell -NoProfile -Command '"PowerShell $($PSVersionTable.PSVersion)"'
    & $xtask page-run --page $page --folder $folder --shell $shell
    if ($LASTEXITCODE -ne 0) { throw "page.ps1: the page is wrong in $shell" }
    Remove-Item -Recurse -Force (Join-Path $folder 'projects')
}
# And as somebody who is no administrator, with the program that was installed.
Remove-Settings
$both = Join-Path ([IO.Path]::GetTempPath()) "mm-page-$PID"
New-Item -ItemType Directory $both | Out-Null
Copy-Item (Get-Command fid).Source, $xtask $both
& (Join-Path $PSScriptRoot 'page-user.ps1') -Programs $both
if ($LASTEXITCODE -ne 0) { throw 'page.ps1: the page is wrong for an ordinary user' }
Msi 'x'
'page.ps1: passed'
exit 0
