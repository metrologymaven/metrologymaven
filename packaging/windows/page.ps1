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
& $xtask page-run --page $page --folder $folder --settings
if ($LASTEXITCODE -ne 0) { throw 'page.ps1: the settings were not written' }
# In Windows PowerShell 5.1, which every Windows has, and in PowerShell 7.
foreach ($shell in 'powershell', 'pwsh') {
    & $shell -NoProfile -Command '"PowerShell $($PSVersionTable.PSVersion)"'
    & $xtask page-run --page $page --folder $folder --shell $shell
    if ($LASTEXITCODE -ne 0) { throw "page.ps1: the page is wrong in $shell" }
    Remove-Item -Recurse -Force (Join-Path $folder 'projects')
}
Msi 'x'
'page.ps1: passed'
exit 0
