# TEMPORARY. A person's first way with nothing but `fid` from the PATH: a project, a table, a scan, the comparison,
# the report, and the project opened again. Every step is printed; a step that fails is counted, and the way goes
# on where it can. The settings of the computer are there already.
param([Parameter(Mandatory)][string]$In, [Parameter(Mandatory)][string]$Out, [string]$Name = 'block')
$OutputEncoding = [Console]::OutputEncoding = [Text.Encoding]::UTF8
$script:bad = @()
$env:FID_PROJECT = ''
function Step {
    $said = & fid @args --json 2>&1 | ForEach-Object { "$_" } | Out-String
    $code = $LASTEXITCODE
    "`$ fid $($args -join ' ')" | Out-Host
    "  code $code, $($said.Trim().Substring(0, [Math]::Min(700, $said.Trim().Length)))" | Out-Host
    if ($code -ne 0) { $script:bad += "fid $($args -join ' '): code $code"; return $null }
    $line = $said -split "`n" | Where-Object { $_.StartsWith('{') } | Select-Object -Last 1
    try { ($line | ConvertFrom-Json).result } catch { $script:bad += "fid $($args -join ' '): no JSON"; $null }
}
function Check([bool]$Ok, [string]$What) { "  $(if ($Ok) { 'ok' } else { 'WRONG' }): $What" | Out-Host; if (-not $Ok) { $script:bad += $What } }

$handle = "root:work/$Name"
$null = Step project create-project --target $handle --label 'Prüfling Ø 5'
$env:FID_PROJECT = $handle

$lf = if ($env:OS -eq 'Windows_NT') { 'crlf' } else { 'lf' }
$nl = if ($lf -eq 'crlf') { "`r`n" } else { "`n" }
$utf8 = New-Object Text.UTF8Encoding $false
[IO.File]::WriteAllText("$In/results.csv", (@('id,name,nominal,lower,upper,actual,unit', '1,Höhe,20,19.95,20.05,20.01,mm', '2,Width,60,59.9,60.1,60.14,mm', '') -join $nl), $utf8)
$columns = 'id:characteristic_id:true', 'name:characteristic_name:false', 'nominal:nominal:false', 'lower:lower_limit:false', 'upper:upper_limit:false', 'actual:actual:true', 'unit:unit:true' |
    ForEach-Object { $h, $f, $r = $_.Split(':'); "{`"field`":`"$f`",`"header`":`"$h`",`"required`":$r}" }
[IO.File]::WriteAllText("$In/columns.json", "{`"schema`":`"colmap@1`",`"id`":`"example.block`",`"version`":`"1.0.0`",`"layout`":`"long`",`"dialect`":{`"delimiter`":`"comma`",`"decimal_mark`":`".`",`"header`":true,`"quote`":`"rfc4180`",`"encoding`":`"utf-8`",`"line_ending`":`"$lf`"},`"columns`":[$($columns -join ',')]}", $utf8)
$part = (Step project create-part --label Block).part
$revision = (Step project create-revision --part $part --label A).revision
$plan = (Step project create-plan --revision $revision).plan
$run = (Step project create-run --plan $plan --revision $revision).run
$null = Step project add-stage --run $run --label 'Piece 1'
$table = Step import results-csv --source root:in/results.csv --map root:in/columns.json --create-missing true --source-software Spreadsheet
Check ("$($table.entity_counts.'results.transcribed_result')" -eq '2') 'both rows of the table are in'

function Ids { @((Step project list-elements).elements | ForEach-Object { $_.id }) }
$before = Ids
$null = Step import mesh-3mf --source root:in/nominal.3mf
$one = Ids; $nominal = $one | Where-Object { $_ -notin $before } | Select-Object -First 1
$null = Step import mesh-3mf --source root:in/scan.3mf
$scan = Ids | Where-Object { $_ -notin $one } | Select-Object -First 1
Check ($nominal -and $scan) 'both meshes are in the project'
$near = Step align run-prealign --measured $scan --reference $nominal
$right = $near.candidates | Where-Object { $_.score -gt 0.9 -and $_.transform.r[0][0] -gt 0.99 -and $_.transform.r[1][1] -gt 0.99 -and $_.transform.r[2][2] -gt 0.99 } | Select-Object -First 1
Check ($null -ne $right) 'one candidate is turned little'
$near = Step align run-prealign --measured $scan --reference $nominal --candidate-index "$($right.rank)"
$fit = Step align run-bestfit --measured $scan --reference $nominal --parent $near.alignment --metric point_to_plane
$null = Step align set-active --alignment $fit.alignment
$compared = Step compare surface-cad --actual $scan --nominal $nominal --max-distance 2mm --max-angle 45deg --method normal
"  largest $($compared.report.max) m, smallest $($compared.report.min) m" | Out-Host
Check ([Math]::Abs($compared.report.max - 0.0003) -lt 2e-5) 'the bump of 0.3 mm is found'
$field = $compared.outputs[0].element
$worst = Step compare extreme-search --field $field --count 1 --separation 5mm
$labels = Step compare point-add-labels-extremes --extremes $worst.outputs[0].element
Check ([Math]::Abs($labels.report.placed[0].value - 0.0003) -lt 2e-5) 'the worst place has its label'

$report = (Step report apply-template --template tmpl:deviation-summary --title 'Prüfling').report_id
# A name with a space or an umlaut is refused on every system; that is known.
$file = $Name -replace '[^a-z]', ''
$null = Step report export-pdf --root root:work --name "$file.pdf" --resolved $report
$null = Step report export-csv --root root:work --base $file --resolved $report
Check ((Test-Path "$Out/$file.pdf") -and (Get-Item "$Out/$file.pdf").Length -gt 10000) 'the PDF is there'
# As when a viewer has the last one open.
$held = [IO.File]::Open("$Out/$file.pdf", 'Open', 'Read', 'Read')
"== the same file again while a program reads it (it may be refused)" | Out-Host
& fid report export-pdf --root root:work --name "$file.pdf" --resolved $report 2>&1 | ForEach-Object { "  $_" } | Out-Host; "  code $LASTEXITCODE" | Out-Host
$held.Close()

$last = Ids
$null = Step journal verify-chain
$null = Step project close-project
$null = Step project save-project-as --target "$handle-copy"
$opened = Step project open-project --source $handle
Check (($last -join ' ') -eq ((Ids) -join ' ')) 'the project has the same elements after it was closed'
$env:FID_PROJECT = "$handle-copy"
Check (($last -join ' ') -eq ((Ids) -join ' ')) 'its copy has them too'
$listed = Step project list-projects
Check (@($listed.projects | Where-Object { $_.label -eq 'Prüfling Ø 5' }).Count -ge 1) 'the name with its umlaut is in the list'
"== $($script:bad.Count) wrong" ; $script:bad
exit [Math]::Min(1, $script:bad.Count)
