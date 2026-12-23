# Follows docs/cli/first-report.md as a person who is no administrator, which nearly everybody is. Once in the
# folder that `fid` has from the start, without any setup, and once where the administrator has set other
# folders for the computer, which then are the only ones. Run it as an administrator on a throw-away machine:
# it makes an account and deletes it, and it replaces the settings of the computer.
#
#   packaging/windows/page-user.ps1 -Programs <folder with fid.exe and fid-xtask.exe>
param([Parameter(Mandatory)][string]$Programs)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
$parent = Join-Path $env:ProgramFiles 'Fiducial'
$settings = Join-Path $parent 'settings.json'
function Remove-Settings {
    if (Test-Path $settings) { Remove-Item $settings }
    if ((Test-Path $parent) -and -not (Get-ChildItem -Force $parent)) { Remove-Item $parent }
}
# Names with a space, since people have them.
$user = 'mm ordinary'
$place = Join-Path $env:SystemDrive 'mm-page-user'
$shared = Join-Path $env:SystemDrive 'Measuring room'
foreach ($path in $place, $shared) { if (Test-Path $path) { throw "page-user.ps1: $path is there already" } }
New-Item -ItemType Directory $place | Out-Null
# For what that person says; the folders for measuring get no rights here.
& icacls $place /grant '*S-1-5-32-545:(OI)(CI)M' | Out-Null
Copy-Item (Join-Path $Programs 'fid.exe'), (Join-Path $Programs 'fid-xtask.exe') $place
Copy-Item (Join-Path $PSScriptRoot '..\..\docs\cli\first-report.md') $place
$xtask = Join-Path $place 'fid-xtask.exe'
$page = Join-Path $place 'first-report.md'

$secret = "Aa1!$([Guid]::NewGuid())"
$password = ConvertTo-SecureString $secret -AsPlainText -Force
New-LocalUser $user -Password $password | Out-Null
# By its number, since the group has another name in other languages.
Add-LocalGroupMember -SID 'S-1-5-32-545' -Member $user -ErrorAction SilentlyContinue
$credential = [Management.Automation.PSCredential]::new("$env:COMPUTERNAME\$user", $password)

# Runs PowerShell text as that person, and gives what it said.
function Invoke-AsPerson([string]$Text) {
    $script = Join-Path $place 'run.ps1'
    $log = Join-Path $place "said-$([Guid]::NewGuid()).txt"
    # A process of another account inherits the folders of whoever started it.
    $start = @"
`$ErrorActionPreference = 'Stop'
`$sid = [Security.Principal.WindowsIdentity]::GetCurrent().User.Value
`$env:USERPROFILE = (Get-ItemProperty "HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion\ProfileList\`$sid").ProfileImagePath
`$env:LOCALAPPDATA = Join-Path `$env:USERPROFILE 'AppData\Local'
`$env:APPDATA = Join-Path `$env:USERPROFILE 'AppData\Roaming'
`$env:TEMP = `$env:TMP = Join-Path `$env:LOCALAPPDATA 'Temp'
New-Item -ItemType Directory -Force `$env:TEMP | Out-Null
`$env:PATH = '$place;' + `$env:PATH
`$ErrorActionPreference = 'Continue'
"@
    Set-Content $script "$start`n& {`n$Text`n} *>&1 | Out-File -Encoding utf8 '$log'`nexit `$LASTEXITCODE"
    $p = Start-Process powershell.exe -Credential $credential -LoadUserProfile -WorkingDirectory $place -PassThru `
        -RedirectStandardOutput "$log.out" -RedirectStandardError "$log.err" `
        -ArgumentList '-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', $script
    $null = $p.Handle
    if (-not $p.WaitForExit(600000)) { $p.Kill(); throw 'page-user.ps1: no end within ten minutes' }
    $said = $log, "$log.out", "$log.err" | Where-Object { Test-Path $_ } | ForEach-Object { Get-Content -Raw $_ }
    @{ Code = $p.ExitCode; Text = "$said".Trim() }
}
# The settings of an administrator who allows `projects` and `incoming` in this folder and nothing else.
function Set-Folder([string]$Folder) {
    $roots = foreach ($root in @('projects', 'export'), @('incoming', 'import')) {
        @{ id = $root[0]; kind = $root[1]; path = (Join-Path $Folder $root[0]).Replace('\', '/') }
    }
    $text = @{ format = 'fid-settings/1'; values = @{ 'bus.fs_roots' = @($roots) } } | ConvertTo-Json -Depth 5
    New-Item -ItemType Directory -Force $parent | Out-Null
    [IO.File]::WriteAllText($settings, $text)
}

try {
    $who = Invoke-AsPerson 'whoami; whoami /groups; "profile: $env:USERPROFILE"; "documents: $([Environment]::GetFolderPath(''MyDocuments''))"; cmd /c exit 0'
    $who.Text
    if ($who.Code -ne 0 -or $who.Text -notmatch 'mm ordinary') { throw "page-user.ps1: not that person: $($who.Code)" }
    if ($who.Text -match 'S-1-5-32-544') { throw 'page-user.ps1: that person is an administrator' }
    if ($who.Text -notmatch '(?m)^documents: (.+?)\s*$') { throw 'page-user.ps1: that person has no documents' }
    $own = Join-Path $Matches[1] 'Metrology Maven'

    New-Item -ItemType Directory $shared, "$shared\projects", "$shared\incoming" | Out-Null
    & icacls $shared
    foreach ($folder in $own, $shared) {
        Remove-Settings
        if ($folder -eq $shared) { Set-Folder $folder }
        "== $folder"
        $run = Invoke-AsPerson "fid-xtask page-run --page '$page' --folder '$folder'"
        $run.Text
        if ($run.Code -ne 0) { throw "page-user.ps1: the page is wrong for an ordinary user in $folder" }
        $pdf = Get-Item (Join-Path $folder 'projects\block.pdf')
        "block.pdf: $($pdf.Length) bytes, belongs to $((Get-Acl $pdf.FullName).Owner)"
    }
} finally {
    Remove-LocalUser $user
    Remove-Settings
}
Remove-Item -Recurse -Force $place, $shared
'page-user.ps1: passed'
exit 0
