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
# The versions of the package that Windows Installer knows, for this user and for the machine.
function Installed {
    $installer = New-Object -ComObject WindowsInstaller.Installer
    $ask = { param($Name, $Values) $installer.GetType().InvokeMember($Name, 'GetProperty', $null, $installer, $Values) }
    foreach ($code in (& $ask 'Products' $null)) {
        if ((& $ask 'ProductInfo' @($code, 'ProductName')) -eq "Metrology Maven $Package") { & $ask 'ProductInfo' @($code, 'VersionString') }
    }
}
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
        $listed = @(Installed)
        Assert ($listed.Count -eq 1 -and $listed[0] -eq $Version) "Windows Installer lists: $($listed -join ', ')"
        $entries = @([Environment]::GetEnvironmentVariable('PATH', $target) -split ';' | Where-Object { $_.TrimEnd('\') -eq (Split-Path $exe) })
        Assert ($entries.Count -eq 1) "PATH has the program folder $($entries.Count) times"
        if ($Package -eq 'fid') {
            $report = (& $exe doctor --check-install --json) -join ''
            Assert ($report -like '*"counts":{"extra":0,"missing":0,"modified":0}*') "doctor: $report"
        }
    }
    $code = Msi '/i' $from.Path; Assert ($code -eq 0) "install of $($from.Version): $code"
    Check $from.Version
    $code = Msi '/i' $to.Path; Assert ($code -eq 0) "upgrade to $($to.Version): $code"
    Check $to.Version
    $code = Msi '/i' $from.Path; Assert ($code -eq 1603) "the way back to $($from.Version): $code, not 1603"
    Check $to.Version
    $code = Msi '/x' $to.Path; Assert ($code -eq 0) "removal: $code"
    Assert (-not (Test-Path $base) -and -not (Test-Path $key)) 'something is left after the removal'
    Assert (@(Installed).Count -eq 0) 'Windows Installer still lists it'
    Assert ([Environment]::GetEnvironmentVariable('PATH', $target).Trim(';') -eq "$path".Trim(';')) 'PATH is not as before'
    "upgrade.ps1: $Package $($from.Version) to $($to.Version), $scope`: passed"
}
exit 0
