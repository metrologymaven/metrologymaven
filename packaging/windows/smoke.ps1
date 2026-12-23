# Smoke test of built Windows packages (spec node ECO.REL.PKG.WIN AC-2, AC-3, AC-4). Run it as an
# administrator on a throw-away machine: it creates a local user and firewall rules.
#
#   packaging/windows/smoke.ps1 -Dist <package dir> -Package <id> -Program <name> -Check <option> `
#       [-Next <package dir>]
#
# 1. A new standard user installs the MSI silently with no options, runs the program and removes
#    it, while the firewall blocks and logs every outbound connection of the installer.
# 2. The administrator installs the same MSI for the machine, runs the program and removes it.
#
# With -Next, the folder of a later version, both also upgrade to it before the removal. The program has
# to say its version with --version then.
param(
    [Parameter(Mandatory)][string]$Dist,
    [Parameter(Mandatory)][string]$Package,
    [Parameter(Mandatory)][string]$Program,
    [Parameter(Mandatory)][string]$Check,
    [string]$Next = ''
)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

function Assert([bool]$Ok, [string]$What) { if (-not $Ok) { throw "smoke.ps1: $What" } }

# Only files, registry values and PATH of the package may differ after the uninstall.
$inner = @'
param($Msi, $Package, $Program, $Check, $Result, $Scope, $Next)
$ErrorActionPreference = 'Stop'
$log = New-Object System.Collections.Generic.List[string]
function Fail($m) { throw $m }
try {
    # A process started with other credentials inherits the folders of the user who started it.
    $sid = [Security.Principal.WindowsIdentity]::GetCurrent().User.Value
    $env:USERPROFILE = (Get-ItemProperty "HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion\ProfileList\$sid").ProfileImagePath
    $env:LOCALAPPDATA = Join-Path $env:USERPROFILE 'AppData\Local'
    $env:APPDATA = Join-Path $env:USERPROFILE 'AppData\Roaming'
    $env:TEMP = $env:TMP = Join-Path $env:LOCALAPPDATA 'Temp'
    New-Item -ItemType Directory -Force $env:TEMP | Out-Null
    $log.Add("$([Environment]::UserName): $env:USERPROFILE")
    $admin = ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole('Administrators')
    if ($Scope -eq 'user') {
        if ($admin) { Fail 'the test user is an administrator' }
        $base = Join-Path $env:LOCALAPPDATA 'Programs\Fiducial'; $hive = 'HKCU:'; $target = 'User'; $options = @()
    } else {
        $base = Join-Path $env:ProgramFiles 'Fiducial'; $hive = 'HKLM:'; $target = 'Machine'
        $options = @('ALLUSERS=1', 'MSIINSTALLPERUSER=""')
    }
    # A profile made a moment ago has no Documents folder yet.
    $project = Join-Path $env:USERPROFILE 'Documents\fixture-project'
    New-Item -ItemType Directory -Force $project | Out-Null
    Set-Content (Join-Path $project 'format') 'a project'
    $settings = Join-Path $env:APPDATA 'Fiducial'
    New-Item -ItemType Directory -Force $settings | Out-Null
    Set-Content (Join-Path $settings 'settings.json') '{}'
    $before = [Environment]::GetEnvironmentVariable('PATH', $target)

    function Msi($verb) {
        $file = "$Result.$verb.log"
        $a = @("/$verb", "`"$Msi`"", '/qn', '/norestart', '/l*v', "`"$file`"") + $options
        $p = Start-Process msiexec.exe -ArgumentList $a -Wait -PassThru
        if ($p.ExitCode -ne 0) { Fail "msiexec /$verb exit code $($p.ExitCode)`n$((Get-Content $file | Select-String -Pattern 'error|return value 3|status:|Info 1|policy' | Select-Object -Last 30) -join "`n")" }
    }
    Msi 'i'
    $exe = Join-Path $base "$Package\bin\$Program.exe"
    if (-not (Test-Path $exe)) { Fail "$exe was not installed`n$((Get-ChildItem -Recurse $env:LOCALAPPDATA\Programs -ErrorAction SilentlyContinue).FullName)" }
    $out = & $exe $Check
    if ($LASTEXITCODE -ne 0) { Fail "$Program $Check exit code $LASTEXITCODE" }
    $log.Add("$Program $Check -> $out")
    # A fid that has the doctor must find its own install as the package shipped it. (The exit code
    # also judges the computer, so the report is what counts.)
    # A program without one says so on standard error, which this PowerShell would take for a failure.
    $ErrorActionPreference = 'Continue'
    & $exe doctor --help 2>$null | Out-Null
    $doctor = $LASTEXITCODE -eq 0
    $ErrorActionPreference = 'Stop'
    if ($doctor) {
        $report = (& $exe doctor --check-install --json) -join ''
        if ($report -notlike '*"counts":{"extra":0,"missing":0,"modified":0}*') { Fail "doctor: $report" }
        $log.Add('doctor --check-install: intact')
    }
    $keys = @("$hive\Software\Metrology Maven\Apps\$Package", "$hive\Software\Metrology Maven\Packages\$Package") | Where-Object { Test-Path $_ }
    if (@($keys).Count -ne 1) { Fail 'no registration entry' }
    $entry = Get-ItemProperty @($keys)[0]
    if ($entry.exe -ne $exe -or $entry.scope -ne $Scope) { Fail "registration: $($entry.exe) $($entry.scope)" }
    $path = [Environment]::GetEnvironmentVariable('PATH', $target)
    if (@($keys)[0] -like '*Packages*' -and ($path -split ';' | ForEach-Object { $_.TrimEnd('\') }) -notcontains (Split-Path $exe)) { Fail "PATH: $path" }
    if ($Next) {
        $old = $Msi
        $Msi = $Next
        Msi 'i'
        $version = [regex]::Match((Split-Path -Leaf $Next), "^metrologymaven-$Package-(\d.*)-windows-").Groups[1].Value
        $out = (& $exe --version) -join ' '
        if ($out -notmatch "^$([regex]::Escape("$Package $version"))(\D|$)") { Fail "after the upgrade to $version the program says: $out" }
        if ((Get-ItemProperty @($keys)[0]).version -ne $version) { Fail "after the upgrade the registry says $((Get-ItemProperty @($keys)[0]).version)" }
        $entries = @([Environment]::GetEnvironmentVariable('PATH', $target) -split ';' | Where-Object { $_.TrimEnd('\') -eq (Split-Path $exe) })
        if ($entries.Count -ne 1) { Fail "PATH has the program folder $($entries.Count) times after the upgrade" }
        $a = @('/i', "`"$old`"", '/qn', '/norestart') + $options
        $code = (Start-Process msiexec.exe -ArgumentList $a -Wait -PassThru).ExitCode
        if ($code -ne 1603) { Fail "the way back ended with $code, not 1603" }
        $log.Add("upgraded to $version as $(if ($admin) { 'an administrator' } else { 'a standard user' }); the way back is refused")
    }
    Msi 'x'
    if (Test-Path $base) { Fail "left behind: $((Get-ChildItem -Recurse -Force $base).FullName)" }
    if (Test-Path @($keys)[0]) { Fail 'the registration entry was left behind' }
    $after = [Environment]::GetEnvironmentVariable('PATH', $target)
    if ("$after".Trim(';') -ne "$before".Trim(';')) { Fail "PATH changed from $before to $after" }
    if ((Get-Content (Join-Path $project 'format')) -ne 'a project') { Fail 'the project changed' }
    if ((Get-Content (Join-Path $settings 'settings.json')) -ne '{}') { Fail 'the settings changed' }
    $log.Add('passed')
} catch { $log.Add("FAILED: $_") }
Set-Content $Result $log
'@

function Find($Folder) {
    $msi = @(Get-ChildItem $Folder -Filter "metrologymaven-$Package-*.msi" | Where-Object { $_.Name -match "^metrologymaven-$Package-\d" })
    Assert ($msi.Count -eq 1) "expected one MSI of $Package in $Folder"
    $msi[0]
}
$msi = Find $Dist
$work = Join-Path $env:SystemDrive "\mm-smoke-$([guid]::NewGuid().ToString('N').Substring(0, 8))"
New-Item -ItemType Directory $work | Out-Null
& icacls $work /grant '*S-1-5-32-545:(OI)(CI)M' | Out-Null
$local = Join-Path $work $msi.Name
Copy-Item $msi.FullName $local
$later = ''
if ($Next) {
    $later = Join-Path $work (Find $Next).Name
    Assert ($later -ne $local) 'both packages are the same version'
    Copy-Item (Find $Next).FullName $later
}
Set-Content (Join-Path $work 'inner.ps1') $inner

$user = 'mmsmoke'
$password = [guid]::NewGuid().ToString() + 'aA1!'
$secure = ConvertTo-SecureString $password -AsPlainText -Force
Get-LocalUser $user -ErrorAction SilentlyContinue | Remove-LocalUser
New-LocalUser $user -Password $secure | Out-Null
Add-LocalGroupMember -SID 'S-1-5-32-545' -Member $user -ErrorAction SilentlyContinue

# Windows Server lets only administrators install an MSI unless this policy says otherwise (error
# 1625). Windows 10 and 11, the supported systems, have no such default: test what they do.
$policy = 'HKLM:\SOFTWARE\Policies\Microsoft\Windows\Installer'
$server = (Get-CimInstance Win32_OperatingSystem).ProductType -ne 1
if ($server) {
    New-Item -Force $policy | Out-Null
    Set-ItemProperty $policy -Name DisableMSI -Value 0 -Type DWord
}

$fwlog = Join-Path $work 'firewall.log'
Set-NetFirewallProfile -All -Enabled True -LogBlocked True -LogFileName $fwlog
$control = Join-Path $work 'control.exe'
Copy-Item "$env:SystemRoot\System32\curl.exe" $control
$blocked = @("$env:SystemRoot\System32\msiexec.exe", $control)
foreach ($p in $blocked) { New-NetFirewallRule -DisplayName 'mm-smoke' -Direction Outbound -Program $p -Action Block | Out-Null }
try {
    foreach ($scope in 'user', 'machine') {
        $result = Join-Path $work "$scope.txt"
        $a = @('-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', "$work\inner.ps1", '-Msi', $local, '-Package', $Package, '-Program', $Program, '-Check', $Check, '-Result', $result, '-Scope', $scope)
        if ($later) { $a += @('-Next', $later) }
        $options = @{ FilePath = 'powershell.exe'; ArgumentList = $a; WorkingDirectory = $work; PassThru = $true }
        if ($scope -eq 'user') {
            $options.Credential = New-Object System.Management.Automation.PSCredential($user, $secure)
            $options.LoadUserProfile = $true
        }
        $run = Start-Process @options
        if (-not $run.WaitForExit(300000)) { $run.Kill(); throw "smoke.ps1: the $scope install did not end within 5 minutes" }
        Assert (Test-Path $result) "the $scope run wrote no result"
        Get-Content $result | ForEach-Object { "$($scope): $_" }
        Assert ((Get-Content $result -Tail 1) -eq 'passed') "the $scope install failed"
    }
    # The control makes one attempt that the log has to show; without it an empty log proves nothing.
    & $control --silent --max-time 5 'http://192.0.2.1:9/' | Out-Null
    $drops = @()
    for ($i = 0; $i -lt 30 -and -not ($drops -match ' 192\.0\.2\.1 '); $i++) {
        Start-Sleep 2
        $drops = @(Get-Content $fwlog -ErrorAction SilentlyContinue | Where-Object { $_ -match ' DROP ' -and $_ -match ' SEND' })
    }
    Assert (@($drops -match ' 192\.0\.2\.1 ').Count -gt 0) 'the firewall log does not show the control attempt'
    $others = @($drops -notmatch ' 192\.0\.2\.1 ')
    Assert ($others.Count -eq 0) "outbound attempts of the installer were blocked:`n$($others -join "`n")"
    'no outbound attempt of the installer; the control attempt was blocked and logged'
} finally {
    if ($server) { Remove-ItemProperty $policy -Name DisableMSI }
    Get-NetFirewallRule -DisplayName 'mm-smoke' | Remove-NetFirewallRule
    Remove-LocalUser $user
}
"smoke.ps1: $Package passed"
# Every failure above throws. The exit code of the control, which has to fail, is not the result.
exit 0
