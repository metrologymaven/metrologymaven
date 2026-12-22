# Upgrades an installed program from one version to the next and refuses the way back (spec node
# ECO.REL.PKG.WIN), first for the current user and then for the machine. Run it as an administrator on a
# throw-away machine. The programs have to say their version with --version; for two versions of one
# commit see packaging/next-version.sh.
#
#   packaging/windows/upgrade.ps1 -Old <package dir> -New <package dir> -Package <id>
param(
    [Parameter(Mandatory)][string]$Old,
    [Parameter(Mandatory)][string]$New,
    [Parameter(Mandatory)][string]$Package
)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

function Assert([bool]$Ok, [string]$What) { if (-not $Ok) { throw "upgrade.ps1: $What" } }
function Find([string]$Dist) {
    $msi = @(Get-ChildItem $Dist -Filter "metrologymaven-$Package-*.msi" | Where-Object { $_.Name -match "^metrologymaven-$Package-(\d.*)-windows-" })
    Assert ($msi.Count -eq 1) "expected one MSI of $Package in $Dist"
    @{ Path = $msi[0].FullName; Version = [regex]::Match($msi[0].Name, "^metrologymaven-$Package-(\d.*)-windows-").Groups[1].Value }
}
# What Windows Installer has installed of the package, for this user and for the machine.
function Installed {
    $installer = New-Object -ComObject WindowsInstaller.Installer
    $ask = { param($Name, $Values) $installer.GetType().InvokeMember($Name, 'GetProperty', $null, $installer, $Values) }
    foreach ($code in (& $ask 'Products' $null)) {
        if ((& $ask 'ProductInfo' @($code, 'ProductName')) -eq "Metrology Maven $Package") {
            [pscustomobject]@{ Code = $code; Version = (& $ask 'ProductInfo' @($code, 'VersionString')) }
        }
    }
}
# What the list of installed programs shows: the entries Windows Installer keeps for each user (S-1-5-18
# is the machine) and those below the Uninstall keys. A hidden one has SystemComponent = 1.
function Listed {
    $version = 'SOFTWARE\Microsoft\Windows\CurrentVersion'
    $places = @("HKLM:\$version\Installer\UserData\*\Products\*\InstallProperties", "HKCU:\$version\Uninstall\*", "HKLM:\$version\Uninstall\*")
    foreach ($place in $places) {
        foreach ($entry in @(Get-ItemProperty $place -ErrorAction SilentlyContinue)) {
            $value = { param($Name) if ($entry.PSObject.Properties[$Name]) { $entry.$Name } }
            if ((& $value 'DisplayName') -eq "Metrology Maven $Package" -and (& $value 'SystemComponent') -ne 1) {
                # Below UserData the entry says whose it is.
                $of = ''
                if ($entry.PSPath -match '\\UserData\\(S-[0-9-]+)\\') {
                    $of = switch ($Matches[1]) { 'S-1-5-18' { 'machine' } $me { 'user' } default { 'another user' } }
                }
                [pscustomobject]@{ Version = (& $value 'DisplayVersion'); Remove = (& $value 'UninstallString'); Place = ($place -replace '\\\*.*'); Of = $of }
            }
        }
    }
}
$me = [Security.Principal.WindowsIdentity]::GetCurrent().User.Value
$from = Find $Old
$to = Find $New
Assert ($from.Version -ne $to.Version) "both packages are version $($from.Version)"

foreach ($scope in 'user', 'machine') {
    if ($scope -eq 'user') {
        $hive = 'HKCU:'; $target = 'User'; $options = @(); $base = Join-Path $env:LOCALAPPDATA 'Programs\Fiducial'
    } else {
        $hive = 'HKLM:'; $target = 'Machine'; $options = @('ALLUSERS=1', 'MSIINSTALLPERUSER=""'); $base = Join-Path $env:ProgramFiles 'Fiducial'
    }
    $exe = Join-Path $base "$Package\bin\$Package.exe"
    $key = "$hive\Software\Metrology Maven\Packages\$Package"
    $path = [Environment]::GetEnvironmentVariable('PATH', $target)
    function Msi([string]$Verb, [string]$Msi) {
        $log = Join-Path ([IO.Path]::GetTempPath()) "mm-upgrade-$PID.log"
        $a = @($Verb, "`"$Msi`"", '/qn', '/norestart', '/l*v', "`"$log`"") + $options
        (Start-Process msiexec.exe -ArgumentList $a -Wait -PassThru).ExitCode
    }
    # The program, the registry and the list of installed programs all say this version, and only this one.
    function Check([string]$Version) {
        $said = (& $exe --version) -join ' '
        Assert ($said -match "^$([regex]::Escape("$Package $Version"))(\D|$)") "expected $Version, the program says: $said"
        Assert ((Get-ItemProperty $key).version -eq $Version) "the registry says $((Get-ItemProperty $key).version), not $Version"
        $known = @(Installed)
        Assert ($known.Count -eq 1 -and $known[0].Version -eq $Version) "Windows Installer has: $($known | Out-String)"
        $listed = @(Listed)
        Assert ($listed.Count -ge 1 -and @($listed | Where-Object Version -ne $Version).Count -eq 0) "installed programs: $($listed | Out-String)"
        Assert (@($listed | Where-Object Of -eq $scope).Count -eq 1 -and @($listed | Where-Object { $_.Of -and $_.Of -ne $scope }).Count -eq 0) "not installed for the $scope`: $($listed | Out-String)"
        $listed | ForEach-Object { "  $scope`: listed as $($_.Version) in $($_.Place) $(if ($_.Of) { "for the $($_.Of)" })" } | Out-Host
        $entries = @([Environment]::GetEnvironmentVariable('PATH', $target) -split ';' | Where-Object { $_.TrimEnd('\') -eq (Split-Path $exe) })
        Assert ($entries.Count -eq 1) "PATH has the program folder $($entries.Count) times"
        if ($Package -eq 'fid') {
            $report = (& $exe doctor --check-install --json) -join ''
            Assert ($report -like '*"counts":{"extra":0,"missing":0,"modified":0}*') "doctor: $report"
        }
    }
    $code = Msi '/i' $from.Path; Assert ($code -eq 0) "install of $($from.Version): $code"
    Check $from.Version
    # The settings of the machine, which an administrator writes by hand (D-101), are beside the packages
    # and no part of them: the folder has the rights of Program Files, and the file outlives everything.
    $settings = Join-Path $base 'settings.json'
    $text = '{"format":"fid-settings/1","values":{}}'
    function CheckSettings([string]$When) {
        if ($scope -eq 'machine') { Assert ((Test-Path $settings) -and (Get-Content -Raw $settings) -ceq $text) "$When`: the machine settings changed or are gone" }
    }
    if ($scope -eq 'machine') {
        Assert (-not (Test-Path $settings)) 'the package brought a settings file'
        $rights = Get-Acl $base
        Assert (-not $rights.AreAccessRulesProtected -and @($rights.Access | Where-Object { -not $_.IsInherited }).Count -eq 0) "$base has rights of its own: $($rights.Sddl)"
        Assert ($rights.Owner -in (Get-Acl $env:ProgramFiles).Owner, 'NT AUTHORITY\SYSTEM', 'BUILTIN\Administrators') "$base belongs to $($rights.Owner)"
        "  machine: $base belongs to $($rights.Owner), all rights inherited"
        [IO.File]::WriteAllText($settings, $text)
    }
    $code = Msi '/i' $to.Path; Assert ($code -eq 0) "upgrade to $($to.Version): $code"
    Check $to.Version
    CheckSettings 'after the upgrade'
    $code = Msi '/i' $from.Path; Assert ($code -eq 1603) "the way back to $($from.Version): $code, not 1603"
    Check $to.Version
    # As from the list of installed programs, which knows no .msi file: with the command in its entry.
    $remove = @(Listed)[0].Remove
    $product = @(Installed)[0].Code
    Assert ($remove -match '(?i)^msiexec(\.exe)? +/[ix] *(\{[0-9A-F-]+\})$' -and $Matches[2] -eq $product) "the command to remove it: $remove"
    $code = (Start-Process msiexec.exe -ArgumentList "/x $product /qn /norestart" -Wait -PassThru).ExitCode
    Assert ($code -eq 0) "removal with $remove`: $code"
    CheckSettings 'after the removal'
    if ($scope -eq 'machine') {
        Assert (@(Get-ChildItem -Recurse -Force $base).Count -eq 1) "left beside the settings: $((Get-ChildItem -Recurse -Force $base).FullName)"
        $code = Msi '/i' $to.Path; Assert ($code -eq 0) "install beside the settings: $code"
        CheckSettings 'after another install'
        $code = Msi '/x' $to.Path; Assert ($code -eq 0) "removal beside the settings: $code"
        CheckSettings 'after another removal'
        Remove-Item $settings
        Remove-Item $base
    }
    Assert (-not (Test-Path $base) -and -not (Test-Path $key)) 'something is left after the removal'
    Assert (@(Installed).Count -eq 0 -and @(Listed).Count -eq 0) 'Windows still lists it'
    Assert ([Environment]::GetEnvironmentVariable('PATH', $target).Trim(';') -eq "$path".Trim(';')) 'PATH is not as before'
    "upgrade.ps1: $Package $($from.Version) to $($to.Version), $scope`: passed"
}
exit 0
