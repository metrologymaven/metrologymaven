# Installs, upgrades and removes the .msi files for the whole computer with nobody there to answer, by the
# commands of platform/silent-contract.toml, as docs/deploy/silent-install.md shows them (spec node
# PLAT.DEPLOY.SILENT.WIN). Run it as an administrator on a throw-away machine.
#
#   packaging/windows/silent.ps1 -Contract <json> -Old <package dir> -New <package dir> -Apps <package dir>
#
# <json> is what `cargo xtask plat-deploy silent-contract --msi-json` prints. -Old and -New have two versions of
# `fid` and `fid-verify`, -Apps the stub app `report`.
#
# Every step: no window of the installer, a known exit code, a log that names the version, and the projects
# and settings of the user and the settings and policy of the machine as before. At the end two broken packages
# have to be found out, one that shows a window and one that deletes the policy.
param(
    [Parameter(Mandatory)][string]$Contract,
    [Parameter(Mandatory)][string]$Old,
    [Parameter(Mandatory)][string]$New,
    [Parameter(Mandatory)][string]$Apps
)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

$rules = Get-Content -Raw $Contract | ConvertFrom-Json
$work = Join-Path ([IO.Path]::GetTempPath()) "mm-silent-$PID"
New-Item -ItemType Directory $work | Out-Null

Add-Type -TypeDefinition @'
using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;
using System.Text;
public static class Windows
{
    delegate bool Each(IntPtr window, IntPtr more);
    [DllImport("user32.dll")] static extern bool EnumWindows(Each each, IntPtr more);
    [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr window);
    [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr window, out uint process);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetWindowText(IntPtr window, StringBuilder text, int length);
    // What can be seen: "<window> <process> <title>".
    public static string[] Visible()
    {
        var all = new List<string>();
        EnumWindows((window, more) =>
        {
            uint process;
            GetWindowThreadProcessId(window, out process);
            var text = new StringBuilder(200);
            GetWindowText(window, text, text.Capacity);
            if (IsWindowVisible(window)) all.Add(window + " " + process + " " + text);
            return true;
        }, IntPtr.Zero);
        return all.ToArray();
    }
}
'@

# Whether a process is an installer or was started by one.
function Test-OfInstaller([int]$Id) {
    for ($i = 0; $i -lt 10 -and $Id -gt 4; $i++) {
        $p = Get-CimInstance Win32_Process -Filter "ProcessId = $Id"
        if (-not $p) { return $false }
        if ($p.Name -eq 'msiexec.exe') { return $true }
        $Id = $p.ParentProcessId
    }
    $false
}

# Runs a command of the contract and returns its exit code.
function Invoke-Step([string]$Verb, [string]$Msi, [string]$Version, [string[]]$Options = @()) {
    $script:step++
    $log = Join-Path $work "$script:step-$Verb.log"
    $words = @($rules.$Verb | ForEach-Object { $_.Replace('{file}', "`"$Msi`"").Replace('{log}', "`"$log`"") }) + $Options
    $before = [Windows]::Visible()
    $run = Start-Process $words[0] -ArgumentList $words[1..($words.Count - 1)] -PassThru
    # Without this the exit code is not kept.
    $null = $run.Handle
    $shown = @()
    $looked = @{}
    $end = (Get-Date).AddMinutes(10)
    while (-not $run.WaitForExit(50)) {
        if ((Get-Date) -gt $end) { $run.Kill(); throw "Blocked: $words" }
        foreach ($w in [Windows]::Visible()) {
            if ($w -in $before -or $looked[$w]) { continue }
            $looked[$w] = $true
            if (Test-OfInstaller ([int]$w.Split(' ')[1])) { $shown += $w }
        }
    }
    if ($shown) { throw "UiShown: $($shown -join '; ')" }
    if (-not (Test-Path $log) -or (Get-Item $log).Length -eq 0) { throw "LogMissing: $words" }
    if (-not (Select-String -Path $log -SimpleMatch $Version -Quiet)) { throw "LogMissing: $log does not name version $Version" }
    if ($run.ExitCode -notin $rules.worked) {
        Get-Content $log | Select-String 'error|return value 3' | Select-Object -Last 20 | Out-Host
        throw "ExitCode: $($run.ExitCode) of $words"
    }
    "  $Verb $(Split-Path -Leaf $Msi) $($Options): exit code $($run.ExitCode)" | Out-Host
}

function Find-Msi([string]$Dist, [string]$Package) {
    $msi = @(Get-ChildItem $Dist -Filter "metrologymaven-$Package-*.msi" | Where-Object { $_.Name -match "^metrologymaven-$Package-\d" })
    if ($msi.Count -ne 1) { throw "expected one MSI of $Package in $Dist" }
    # Windows Installer knows the number without what follows a dash.
    $full = [regex]::Match($msi[0].Name, "^metrologymaven-$Package-(\d.*)-windows-").Groups[1].Value
    @{ Package = $Package; Path = $msi[0].FullName; Version = $full; Number = $full.Split('-')[0] }
}

$base = Join-Path $env:ProgramFiles 'Fiducial'
$policy = Join-Path $env:ProgramData 'Fiducial\policy.toml'
$data = @(
    (Join-Path $env:USERPROFILE 'Documents\unattended-test\project.json'),
    (Join-Path $env:APPDATA 'Fiducial\settings.json'),
    (Join-Path $base 'settings.json'),
    (Join-Path $env:ProgramData 'Fiducial\settings.json'),
    $policy
)
$made = @()
foreach ($f in $data) {
    if (-not (Test-Path $f)) {
        New-Item -ItemType Directory -Force (Split-Path $f) | Out-Null
        [IO.File]::WriteAllText($f, "{}`n")
        $made += $f
    }
}
function Get-Data { @($data | Where-Object { Test-Path $_ } | ForEach-Object { "$_ $((Get-FileHash $_).Hash)" }) }
$before = Get-Data
function Assert-Data([string]$After) {
    if (-not (Test-Path $policy)) { throw "PolicyFileRemoved: after $After" }
    $changed = @(Compare-Object $before (Get-Data))
    if ($changed) { throw "DataChanged: after $After`: $($changed.InputObject -join '; ')" }
}
# The entries of the Start menu, of this user and of everybody.
function Get-Shortcut {
    @([Environment]::GetFolderPath('CommonPrograms'), [Environment]::GetFolderPath('Programs') |
        ForEach-Object { Get-ChildItem -Recurse $_ -Filter 'Metrology Maven*.lnk' -ErrorAction SilentlyContinue } | ForEach-Object FullName)
}
# The folders of our programs in the PATH of the machine.
function Get-PathEntry { @([Environment]::GetEnvironmentVariable('PATH', 'Machine') -split ';' | Where-Object { $_ -match '\\fid(-verify)?\\bin\\?$' } | ForEach-Object { $_.TrimEnd('\') }) }
# The program runs, says its version, and the registry and PATH name it where it is.
function Assert-Runs($P, [string]$Below = $base) {
    $exe = Join-Path $Below "$($P.Package)\bin\$($P.Package).exe"
    $entry = Get-ItemProperty "HKLM:\Software\Metrology Maven\Packages\$($P.Package)" -ErrorAction SilentlyContinue
    if (-not $entry -or $entry.exe -ne $exe -or $entry.version -ne $P.Version -or $entry.scope -ne 'machine') { throw "RegistryWrong: $($P.Package): $entry" }
    if (@(Get-PathEntry | Where-Object { $_ -eq (Split-Path $exe) }).Count -ne 1) { throw "PathWrong: $(Get-PathEntry)" }
    $said = (& $exe --version) -join ' '
    if ($LASTEXITCODE -ne 0 -or $said -notmatch "^$([regex]::Escape("$($P.Package) $($P.Version)"))(\D|$)") { throw "WrongVersion: $said, not $($P.Version)" }
    if ($P.Package -eq 'fid') {
        $report = (& $exe doctor --check-install --json) -join ''
        if ($report -notlike '*"counts":{"extra":0,"missing":0,"modified":0}*') { throw "NotIntact: $report" }
    }
}
function Assert-Gone([string]$Folder) {
    if (Test-Path $Folder) { throw "Leftovers: $((Get-ChildItem -Recurse -Force $Folder).FullName -join '; ')" }
}
$step = 0

try {
    'two programs, upgraded, and one of them removed'
    $programs = 'fid', 'fid-verify'
    foreach ($dist in $Old, $New) {
        foreach ($p in $programs | ForEach-Object { Find-Msi $dist $_ }) {
            Invoke-Step install $p.Path $p.Number
            Assert-Runs $p
            Assert-Data "install of $($p.Package) $($p.Version)"
        }
    }
    if (Get-Shortcut) { throw "ShortcutCreated: $(Get-Shortcut)" }
    $fid, $verify = $programs | ForEach-Object { Find-Msi $New $_ }
    Invoke-Step uninstall $verify.Path $verify.Number
    Assert-Gone (Join-Path $base 'fid-verify')
    Assert-Runs $fid
    Assert-Data 'removal of fid-verify'
    Invoke-Step uninstall $fid.Path $fid.Number
    Assert-Gone (Join-Path $base 'fid')
    Assert-Data 'removal of fid'
    foreach ($p in $programs) { if (Test-Path "HKLM:\Software\Metrology Maven\Packages\$p") { throw "Leftovers: the registry entry of $p" } }

    if (Get-PathEntry) { throw "Leftovers: in PATH $(Get-PathEntry)" }

    'the same folder for two programs, and one of them removed'
    $shared = Join-Path $env:SystemDrive '\MM shared'
    foreach ($dist in $Old, $New) {
        $both = $programs | ForEach-Object { Find-Msi $dist $_ }
        foreach ($p in $both) { Invoke-Step install $p.Path $p.Number @("INSTALLDIR=`"$shared`"") }
        foreach ($p in $both) { Assert-Runs $p $shared }
        # Nothing of the version before.
        if (@(Get-PathEntry).Count -ne 2) { throw "PathWrong: $(Get-PathEntry)" }
    }
    foreach ($p in $programs) { Assert-Gone (Join-Path $base $p) }
    # The removals do not need to be told where it is.
    Invoke-Step uninstall $verify.Path $verify.Number
    Assert-Gone (Join-Path $shared 'fid-verify')
    Assert-Runs $fid $shared
    Assert-Data 'removal of fid-verify from the shared folder'
    Invoke-Step uninstall $fid.Path $fid.Number
    Assert-Gone $shared
    if (Get-PathEntry) { throw "Leftovers: in PATH $(Get-PathEntry)" }
    Assert-Data 'removal of both from the shared folder'

    'an app, as it comes and with the two options'
    $app = Find-Msi $Apps 'report'
    Invoke-Step install $app.Path $app.Number
    if (@(Get-Shortcut).Count -ne 1) { throw "ShortcutMissing: $(Get-Shortcut)" }
    $target = (New-Object -ComObject WScript.Shell).CreateShortcut(@(Get-Shortcut)[0]).TargetPath
    $key = 'HKLM:\Software\Metrology Maven\Apps\report'
    if ((Get-ItemProperty $key).exe -ne $target) { throw "RegistryWrong: $(Get-ItemProperty $key)" }
    if ($target -ne (Join-Path $base 'report\bin\report.exe') -or -not (Test-Path $target)) { throw "ShortcutWrong: $target" }
    Invoke-Step uninstall $app.Path $app.Number
    if (Get-Shortcut) { throw "Leftovers: $(Get-Shortcut)" }
    Assert-Gone (Join-Path $base 'report')
    $folder = Join-Path $env:SystemDrive '\MM tools'
    if (Compare-Object @($rules.properties) @('INSTALLDIR', 'FID_SHORTCUTS')) { throw "the contract has other options: $($rules.properties)" }
    Invoke-Step install $app.Path $app.Number @("INSTALLDIR=`"$folder`"", 'FID_SHORTCUTS=0')
    & (Join-Path $folder 'report\bin\report.exe') --self-check
    if ($LASTEXITCODE -ne 0) { throw "WrongFolder: the program does not run in $folder" }
    if ((Get-ItemProperty $key).exe -ne (Join-Path $folder 'report\bin\report.exe')) { throw "RegistryWrong: $(Get-ItemProperty $key)" }
    if (Test-Path (Join-Path $base 'report')) { throw "WrongFolder: something is in $base" }
    if (Get-Shortcut) { throw "ShortcutCreated: $(Get-Shortcut)" }
    Invoke-Step uninstall $app.Path $app.Number
    Assert-Gone $folder
    if (Test-Path $key) { throw 'Leftovers: the registry entry of report' }
    Assert-Data 'the app'

    'broken packages are found out'
    $source = Join-Path $PSScriptRoot '..\..\fixtures\plat\deploy\silent\msi'
    Copy-Item "$source\*" $work
    $wix = Join-Path $env:WIX 'bin'
    Push-Location $work
    try {
        & "$env:SystemRoot\Microsoft.NET\Framework64\v4.0.30319\csc.exe" /nologo /target:winexe /out:window.exe window.cs | Out-Host
        foreach ($n in 'shows-window', 'deletes-policy') {
            & "$wix\candle.exe" -nologo -arch x64 "$n.wxs" | Out-Host
            & "$wix\light.exe" -nologo -spdb -sval "$n.wixobj" -o "$n.msi" | Out-Host
            if (-not (Test-Path "$n.msi")) { throw "$n.msi was not built" }
        }
    } finally { Pop-Location }
    function Assert-Found([string]$Finding, [scriptblock]$Do) {
        $said = ''
        try { & $Do } catch { $said = "$_" }
        if ($said -notlike "$Finding`:*") { throw "expected $Finding, got: $said" }
        "  found: $said" | Out-Host
    }
    Assert-Found UiShown { Invoke-Step install "$work\shows-window.msi" '1.0.0' }
    Invoke-Step uninstall "$work\shows-window.msi" '1.0.0'
    Invoke-Step install "$work\deletes-policy.msi" '1.0.0'
    Assert-Found PolicyFileRemoved {
        Invoke-Step uninstall "$work\deletes-policy.msi" '1.0.0'
        Assert-Data 'removal of the package that deletes it'
    }
} finally {
    $made | Where-Object { Test-Path $_ } | Remove-Item
}
"silent.ps1: passed on $((Get-CimInstance Win32_OperatingSystem).Caption)"
exit 0
