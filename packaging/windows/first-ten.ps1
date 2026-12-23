# The first ten minutes of a person who does not know us, on a new Windows computer and without administrator
# rights: install the .msi, find the program in a new terminal, follow docs/cli/first-report.md to the report,
# compare a scan (packaging/scan), update to the next version, go on in the same projects, remove the program by its entry in the list of
# installed programs. The project and the settings have to be there at every point. The other tests look at one
# of these steps each. Run it as an administrator on a throw-away machine: it makes an account and deletes it,
# and it writes the settings of the computer. It refuses unless MM_THROW_AWAY=yes says that nobody needs this
# machine afterwards.
#
#   packaging/windows/first-ten.ps1 -Old <package dir> -New <package dir> -Xtask <fid-xtask program>
#
# Not tried here, since it needs somebody at the screen: the warnings of Windows about a program that is not
# signed. What Windows knows about the file is printed.
param(
    [Parameter(Mandatory)][string]$Old,
    [Parameter(Mandatory)][string]$New,
    [Parameter(Mandatory)][string]$Xtask
)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
if ($env:MM_THROW_AWAY -ne 'yes') { throw 'first-ten.ps1: only on a machine that is thrown away afterwards; then set MM_THROW_AWAY=yes' }
$clock = [Diagnostics.Stopwatch]::StartNew()
function Say([string]$What) { "== $([int]$clock.Elapsed.TotalSeconds) s: $What" | Out-Host }
$settings = Join-Path $env:ProgramFiles 'Fiducial\settings.json'
if (Test-Path $settings) { throw "first-ten.ps1: $settings is there already" }
# A name as people have them, which is the name of their folder too.
$user = 'Zoë Müller 测量'
$place = Join-Path $env:SystemDrive 'mm-first-ten'
if (Test-Path $place) { throw "first-ten.ps1: $place is there already" }
New-Item -ItemType Directory $place, "$place\old", "$place\new" | Out-Null
& icacls $place /grant '*S-1-5-32-545:(OI)(CI)M' | Out-Null
foreach ($v in @{ old = $Old; new = $New }.GetEnumerator()) {
    $msi = @(Get-ChildItem $v.Value -Filter 'metrologymaven-fid-*.msi' | Where-Object { $_.Name -match '^metrologymaven-fid-\d' })
    if ($msi.Count -ne 1) { throw "first-ten.ps1: expected one MSI of fid in $($v.Value)" }
    Copy-Item $msi[0].FullName "$place\$($v.Key)\fid.msi"
}
Copy-Item $Xtask "$place\fid-xtask.exe"
Copy-Item (Join-Path $PSScriptRoot '..\..\docs\cli\first-report.md') $place
Copy-Item -Recurse (Join-Path $PSScriptRoot '..\scan') $place

# Windows Server lets only administrators install an .msi unless this says otherwise; Windows 10 and 11, the
# supported systems, have no such default.
$policy = 'HKLM:\SOFTWARE\Policies\Microsoft\Windows\Installer'
$server = (Get-CimInstance Win32_OperatingSystem).ProductType -ne 1
if ($server) {
    New-Item -Force $policy | Out-Null
    Set-ItemProperty $policy -Name DisableMSI -Value 0 -Type DWord
}
$password = ConvertTo-SecureString "Aa1!$([Guid]::NewGuid())" -AsPlainText -Force
New-LocalUser $user -Password $password | Out-Null
Add-LocalGroupMember -SID 'S-1-5-32-545' -Member $user -ErrorAction SilentlyContinue
# Nothing of this needs a network, so this person has none.
$sid = (Get-LocalUser $user).SID.Value
New-NetFirewallRule -DisplayName 'mm-first-ten' -Direction Outbound -Action Block -LocalUser "D:(A;;CC;;;$sid)" | Out-Null
$credential = [Management.Automation.PSCredential]::new("$env:COMPUTERNAME\$user", $password)

# Runs PowerShell text as that person in a new terminal: with the PATH that Windows gives one now.
function Newcomer([string]$Text) {
    $script = "$place\run.ps1"; $log = "$place\said-$([Guid]::NewGuid())"
    $start = @'
$ErrorActionPreference = 'Stop'
$sid = [Security.Principal.WindowsIdentity]::GetCurrent().User.Value
$env:USERPROFILE = (Get-ItemProperty "HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion\ProfileList\$sid").ProfileImagePath
$env:LOCALAPPDATA = "$env:USERPROFILE\AppData\Local"; $env:APPDATA = "$env:USERPROFILE\AppData\Roaming"
$env:TEMP = $env:TMP = "$env:LOCALAPPDATA\Temp"
New-Item -ItemType Directory -Force $env:TEMP | Out-Null
$env:PATH = [Environment]::GetEnvironmentVariable('PATH', 'Machine') + ';' + [Environment]::GetEnvironmentVariable('PATH', 'User')
# Not that of PowerShell 7, which started this one.
$env:PSModulePath = [Environment]::GetEnvironmentVariable('PSModulePath', 'Machine')
$folder = "$env:USERPROFILE\Meßraum 1"
function Must([string]$What) { if ($LASTEXITCODE -ne 0) { throw "$What`: exit code $LASTEXITCODE" } }
function Msi([string[]]$Words) {
    $p = Start-Process msiexec.exe -ArgumentList ($Words + '/qn', '/norestart') -Wait -PassThru
    if ($p.ExitCode -ne 0) { throw "msiexec $Words`: exit code $($p.ExitCode)" }
}
function Files { Get-ChildItem -Recurse -File $folder | Where-Object { $_.Name -notmatch '^lock$|-shm$|-wal$' } | Get-FileHash | ForEach-Object { "$($_.Hash) $($_.Path)" } | Sort-Object }
function Ask {
    foreach ($p in 'scan', 'block') {
        $env:FID_PROJECT = "root:projects/$p"
        # What is in the project. A newer version may say more about it.
        (fid project list-elements --json) -replace '^.*"elements":(.*),"next":.*$', '$1'; Must 'list-elements'
        fid journal verify-chain --json; Must 'verify-chain'
    }
}
# Each result of a scan command, computed again: the labels are not in the report.
function Readable([string]$Project) {
    $env:FID_PROJECT = "root:projects/$Project"
    $scans = fid project list-elements --check-scan-results true --json; Must 'list-elements'
    if ("$scans" -notmatch '"cannot_be_read":0') { throw "scan results of $Project cannot be read: $scans" }
}
function Again([string]$Project, [string]$Template, [string]$Value) {
    $env:FID_PROJECT = "root:projects/$Project"
    $report = fid report apply-template --template $Template --title Again --json; Must 'apply-template'
    if ("$report" -notmatch '"report_id":"([^"]+)"') { throw "no second report of $Project" }
    fid report export-csv --root root:projects --base "again-$Project" --resolved $Matches[1]; Must 'export-csv'
    if (-not (Select-String -SimpleMatch $Value "$folder\projects\again-$Project*.csv" -Quiet)) { throw "$Value of the old program is not in the new report of $Project" }
    fid journal undo; Must 'undo'
    fid journal redo; Must 'redo'
}
'@
    # With a mark, without which Windows PowerShell 5.1 does not take the text for UTF-8.
    "$start`n$Text`nexit 0" | Set-Content -Encoding utf8BOM $script
    $p = Start-Process powershell.exe -Credential $credential -LoadUserProfile -WorkingDirectory $place -PassThru `
        -RedirectStandardOutput "$log.out" -RedirectStandardError "$log.err" `
        -ArgumentList '-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', $script
    $null = $p.Handle
    if (-not $p.WaitForExit(900000)) { $p.Kill(); throw 'first-ten.ps1: no end within a quarter of an hour' }
    $said = ("$log.out", "$log.err" | ForEach-Object { Get-Content -Raw $_ }) -join "`n"
    $said | Out-Host
    if ($p.ExitCode -ne 0) { throw "first-ten.ps1: it did not go on (exit code $($p.ExitCode))" }
    $said
}

try {
    $null = Newcomer @'
whoami
$client = [Net.Sockets.TcpClient]::new()
$open = try { $client.ConnectAsync('github.com', 443).Wait(5000) -and $client.Connected } catch { $false }
if ($open) { throw 'this person has a network' }
if (Get-Command fid -ErrorAction SilentlyContinue) { throw 'fid is there before the installation' }
New-Item -ItemType Directory -Force "$env:USERPROFILE\Downloads" | Out-Null
$msi = "$env:USERPROFILE\Downloads\fid.msi"
Copy-Item C:\mm-first-ten\old\fid.msi $msi
# As a browser marks a file from the internet.
Set-Content -Path $msi -Stream Zone.Identifier -Value "[ZoneTransfer]", "ZoneId=3"
"what Windows knows: signature $((Get-AuthenticodeSignature $msi).Status), zone $((Get-Content $msi -Stream Zone.Identifier)[1])"
Msi '/i', "`"$msi`""
'@
    Say 'installed'
    $before = Newcomer "(Get-Command fid).Source; fid --version; Must 'fid'; fid --version | Set-Content C:\mm-first-ten\version"
    if ($before -notmatch [regex]::Escape('\Programs\Fiducial\fid\bin\fid.exe')) { throw 'first-ten.ps1: a new terminal finds another fid' }
    Say 'a new terminal knows it'
    $null = Newcomer 'New-Item -ItemType Directory "$folder\projects", "$folder\incoming" | Out-Null; $folder | Set-Content -Encoding utf8 C:\mm-first-ten\folder'
    $folder = Get-Content -Encoding utf8 "$place\folder"
    # An administrator allows two folders of that person, and with that no others: `fid` alone would take one in the
    # documents (page.ps1), and the settings of the computer have to outlive the program.
    $roots = foreach ($root in @('projects', 'export'), @('incoming', 'import')) {
        @{ id = $root[0]; kind = $root[1]; path = (Join-Path $folder $root[0]).Replace('\', '/') }
    }
    $text = @{ format = 'fid-settings/1'; values = @{ 'bus.fs_roots' = @($roots) } } | ConvertTo-Json -Depth 5
    New-Item -ItemType Directory -Force (Split-Path $settings) | Out-Null
    [IO.File]::WriteAllText($settings, $text)
    Say 'an administrator allowed the folders'
    $null = Newcomer @'
C:\mm-first-ten\fid-xtask.exe page-run --page C:\mm-first-ten\first-report.md --folder $folder; Must 'the page'
if ((Get-Item "$folder\projects\block.pdf").Length -lt 1000) { throw 'no report' }
'@
    Say 'first report'
    $null = Newcomer @'
Copy-Item C:\mm-first-ten\scan\*.3mf "$folder\incoming"
C:\mm-first-ten\fid-xtask.exe page-run --page C:\mm-first-ten\scan\page.md --folder $folder; Must 'the page of the scan'
'@
    Say 'a scan with labels and a report'
    $null = Newcomer @'
Ask | Set-Content -Encoding utf8 C:\mm-first-ten\before
Msi '/i', 'C:\mm-first-ten\new\fid.msi'
Ask | Set-Content -Encoding utf8 C:\mm-first-ten\after
if (Compare-Object (Get-Content -Encoding utf8 C:\mm-first-ten\before) (Get-Content -Encoding utf8 C:\mm-first-ten\after)) { throw 'the project is another one after the update' }
# What was done with the old program: read it, report it again, undo the last step and redo it.
Again scan tmpl:deviation-summary '0.2500'
Readable scan
# Projects that were kept from older versions, made in the same way.
$kept = @(Get-ChildItem C:\mm-first-ten\scan\older -Filter *.tar.gz)
if ($kept.Count -lt 1) { throw 'no older project' }
foreach ($k in $kept) {
    # From within the folder: the tar of Windows does not take every letter of its name as an argument.
    Push-Location "$folder\projects"
    & "$env:SystemRoot\System32\tar.exe" -xzf $k.FullName; Must 'tar'
    Pop-Location
    $name = $k.Name -replace '\.tar\.gz$', ''
    Readable $name
    Again $name tmpl:deviation-summary '0.2500'
    "reads the older project $name"
}
Again block tmpl:char-table '60.14'
fid project create-part --label 'After the update'; Must 'create-part'
fid journal verify-chain; Must 'verify-chain'
$new = fid --version
if ($new -eq (Get-Content C:\mm-first-ten\version)) { throw "still $new after the update" }
"now $new"
'@
    Say 'updated, and the projects go on'
    $null = Newcomer @'
Files | Set-Content -Encoding utf8 C:\mm-first-ten\files
if (@(Get-Content C:\mm-first-ten\files).Count -lt 4) { throw 'where is the project?' }
$places = 'HKCU:\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\*', "HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Installer\UserData\$sid\Products\*\InstallProperties"
$entry = @(Get-ItemProperty $places -ErrorAction SilentlyContinue | Where-Object { $_.PSObject.Properties['DisplayName'] -and $_.DisplayName -eq 'Metrology Maven fid' })
if ($entry.Count -lt 1) { throw 'the list of installed programs does not have it' }
if ($entry[0].UninstallString -notmatch '(\{[0-9A-Fa-f-]+\})') { throw "no way to remove it: $($entry[0].UninstallString)" }
Msi '/x', $Matches[1]
if (Compare-Object (Get-Content -Encoding utf8 C:\mm-first-ten\files) (Files)) { throw 'the removal touched the project' }
'@
    $null = Newcomer "if (Get-Command fid -ErrorAction SilentlyContinue) { throw 'fid is still there' }"
    if (-not (Test-Path $settings)) { throw 'first-ten.ps1: the settings are gone' }
    Say 'removed; the project and the settings are there'
} finally {
    if ($server) { Remove-ItemProperty $policy -Name DisableMSI }
    Get-NetFirewallRule -DisplayName 'mm-first-ten' | Remove-NetFirewallRule
    Remove-LocalUser $user
    if (Test-Path $settings) { Remove-Item $settings }
    $parent = Split-Path $settings
    if ((Test-Path $parent) -and -not (Get-ChildItem -Force $parent)) { Remove-Item $parent }
}
Remove-Item -Recurse -Force $place
'first-ten.ps1: passed'
exit 0
