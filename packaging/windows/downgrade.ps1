# An older beta of a package does not replace a newer one or its release (spec node ECO.REL.PKG.WIN).
# Windows Installer itself sees one version in 1.4.0-beta.1, 1.4.0-beta.2 and 1.4.0. Run it as an
# administrator on a throw-away machine.
#
#   packaging/windows/downgrade.ps1 -Old <folder with beta.1> -New <folder with beta.2 and 1.4.0>
param(
    [Parameter(Mandatory)][string]$Old,
    [Parameter(Mandatory)][string]$New
)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

$key = 'HKLM:\Software\Metrology Maven\Packages\fid'
$log = Join-Path ([IO.Path]::GetTempPath()) "mm-downgrade-$PID.log"

function Msi([string]$Verb, [string]$Dist, [string]$Version) {
    $msi = (Resolve-Path (Join-Path $Dist "metrologymaven-fid-$Version-windows-x86_64.msi")).Path
    $a = @($Verb, "`"$msi`"", 'ALLUSERS=1', 'MSIINSTALLPERUSER=""', '/qn', '/norestart', '/l*v', "`"$log`"")
    (Start-Process msiexec.exe -ArgumentList $a -Wait -PassThru).ExitCode
}

# The full exit code, what is installed afterwards, and for a refusal the message of the package in
# the log: 1603 alone stands for any fatal error.
function Install([string]$Dist, [string]$Version, [bool]$Refused, [string]$Installed) {
    $code = Msi '/i' $Dist $Version
    $found = (Get-ItemProperty $key).version
    $said = @(Get-Content $log | Where-Object { $_ -like "*newer than this $Version is installed*" })
    "$Version`: exit code $code, installed now: $found"
    if ($said.Count -gt 0) { "  $($said[0].Trim())" }
    $want = if ($Refused) { 1603 } else { 0 }
    if ($code -ne $want) { throw "downgrade.ps1: exit code $code, not $want" }
    if ($found -ne $Installed) { throw "downgrade.ps1: $found is installed, not $Installed" }
    if (($said.Count -gt 0) -ne $Refused) { throw 'downgrade.ps1: the log does not show the expected refusal' }
}

Install $New '1.4.0-beta.2' $false '1.4.0-beta.2'
Install $Old '1.4.0-beta.1' $true '1.4.0-beta.2'
Install $New '1.4.0' $false '1.4.0'
Install $New '1.4.0-beta.2' $true '1.4.0'
$code = Msi '/x' $New '1.4.0'
if ($code -ne 0 -or (Test-Path $key)) { throw "downgrade.ps1: the removal ended with $code" }
Remove-Item $log
'downgrade.ps1: passed'
