# Follows docs/cli/first-report.md as a person who is no administrator, which nearly everybody is: the
# administrator approves the folder, and another account of this computer does the rest. Once in a folder that
# the administrator made, once in one in the profile of that person. Run it as an administrator on a
# throw-away machine: it makes an account and deletes it, and it replaces the settings of the computer.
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
    $log = Join-Path $env:SystemDrive "mm-page-user\said-$([Guid]::NewGuid()).txt"
    # The variables of whoever starts it can come along, and would lead into the wrong profile.
    $start = @"
`$ErrorActionPreference = 'Stop'
`$home1 = [Environment]::GetFolderPath('UserProfile')
`$env:USERPROFILE = `$home1
`$env:APPDATA = [Environment]::GetFolderPath('ApplicationData')
`$env:LOCALAPPDATA = [Environment]::GetFolderPath('LocalApplicationData')
`$env:TEMP = `$env:TMP = Join-Path `$env:LOCALAPPDATA 'Temp'
`$env:PATH = '$place;' + `$env:PATH
"@
    Set-Content $script "$start`n`$ErrorActionPreference = 'Continue'`n& {`n$Text`n} *>&1 | Out-File -Encoding utf8 '$log'`nexit `$LASTEXITCODE"
    $p = Start-Process powershell.exe -Credential $credential -LoadUserProfile -WorkingDirectory $place -PassThru `
        -WindowStyle Hidden -ArgumentList '-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', $script
    $null = $p.Handle
    if (-not $p.WaitForExit(600000)) { $p.Kill(); throw 'page-user.ps1: no end within ten minutes' }
    $said = if (Test-Path $log) { Get-Content -Raw $log } else { '(nothing)' }
    @{ Code = $p.ExitCode; Text = "$said".Trim() }
}
function Set-Folder([string]$Folder) {
    Remove-Settings
    & $xtask page-run --page $page --folder $Folder --settings
    if ($LASTEXITCODE -ne 0) { throw 'page-user.ps1: the settings were not written' }
}

try {
    $who = Invoke-AsPerson 'whoami; whoami /groups; "profile: $home1"; cmd /c exit 0'
    $who.Text
    if ($who.Code -ne 0 -or $who.Text -notmatch 'mm ordinary') { throw "page-user.ps1: not that person: $($who.Code)" }
    if ($who.Text -match 'S-1-5-32-544') { throw 'page-user.ps1: that person is an administrator' }
    if ($who.Text -notmatch '(?m)^profile: (.+?)\s*$') { throw 'page-user.ps1: that person has no profile' }
    $own = Join-Path $Matches[1] 'metrology'

    New-Item -ItemType Directory $shared, "$shared\projects", "$shared\incoming" | Out-Null
    foreach ($folder in $shared, $own) {
        Set-Folder $folder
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
