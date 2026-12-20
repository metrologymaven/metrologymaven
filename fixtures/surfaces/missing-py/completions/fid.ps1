# generated, do not edit
# manifest sha256:ab5b02bfd9ccc91fc95a6d58e93ebf920d4b1f2f19ac26a20d26b64b67b3381c
# generator fid-surface-gen 1
# Completion of `fid` for PowerShell. Load it with: . ./fid.ps1

Register-ArgumentCompleter -Native -CommandName fid -ScriptBlock {
    param($wordToComplete, $commandAst, $cursorPosition)
    $before = @($commandAst.CommandElements | Where-Object { $_.Extent.EndOffset -lt $cursorPosition } | ForEach-Object { $_.Extent.Text })
    $n = $before.Count
    $candidates = @()
    if ($n -eq 1) {
        $candidates = @('align', 'ctrl', 'egress', 'mcp', 'motion', 'plugin', 'probe', 'program', 'project', 'rpt', 'sim', 'trust')
    } elseif ($n -eq 2) {
        switch -CaseSensitive ($before[1]) {
            'align' { $candidates = @('adopt-alignment', 'run-bestfit', 'set-datum') }
            'egress' { $candidates = @('send') }
            'motion' { $candidates = @('move-axis') }
            'plugin' { $candidates = @('install-pack') }
            'probe' { $candidates = @('read-temperature') }
            'program' { $candidates = @('save-draft') }
            'project' { $candidates = @('list-features') }
            'rpt' { $candidates = @('release-report') }
            'sim' { $candidates = @('run-program') }
            'trust' { $candidates = @('sign-record') }
        }
    } elseif ($n -ge 3) {
        $cmd = $before[1] + ' ' + $before[2]
        $units = $null
        $values = $null
        switch -CaseSensitive ($cmd + ' ' + $before[$n - 1]) {
            'align adopt-alignment --major' { $values = @('1') }
            'align adopt-alignment --params' { return }
            'align adopt-alignment --project' { return }
            'align run-bestfit --major' { $values = @('1', '2') }
            'align run-bestfit --tolerance' { $units = @('cm', 'ft', 'in', 'm', 'mm', 'nm', 'thou', 'um') }
            'align run-bestfit --params' { return }
            'align run-bestfit --project' { return }
            'align set-datum --angle' { $units = @('arcmin', 'arcsec', 'deg', 'gon', 'rad') }
            'align set-datum --major' { $values = @('1') }
            'align set-datum --offset' { $units = @('cm', 'ft', 'in', 'm', 'mm', 'nm', 'thou', 'um') }
            'align set-datum --params' { return }
            'align set-datum --project' { return }
            'align set-datum --source' { return }
            'align set-datum --frame' { return }
            'align set-datum --mode' { return }
            'align set-datum --note' { return }
            'egress send --major' { $values = @('1') }
            'egress send --tolerance' { $units = @('cm', 'ft', 'in', 'm', 'mm', 'nm', 'thou', 'um') }
            'egress send --params' { return }
            'egress send --project' { return }
            'motion move-axis --major' { $values = @('1') }
            'motion move-axis --tolerance' { $units = @('cm', 'ft', 'in', 'm', 'mm', 'nm', 'thou', 'um') }
            'motion move-axis --params' { return }
            'motion move-axis --project' { return }
            'plugin install-pack --major' { $values = @('1') }
            'plugin install-pack --tolerance' { $units = @('cm', 'ft', 'in', 'm', 'mm', 'nm', 'thou', 'um') }
            'plugin install-pack --params' { return }
            'plugin install-pack --project' { return }
            'probe read-temperature --major' { $values = @('1') }
            'probe read-temperature --tolerance' { $units = @('cm', 'ft', 'in', 'm', 'mm', 'nm', 'thou', 'um') }
            'probe read-temperature --params' { return }
            'probe read-temperature --project' { return }
            'program save-draft --major' { $values = @('1') }
            'program save-draft --tolerance' { $units = @('cm', 'ft', 'in', 'm', 'mm', 'nm', 'thou', 'um') }
            'program save-draft --params' { return }
            'program save-draft --project' { return }
            'project list-features --major' { $values = @('1') }
            'project list-features --tolerance' { $units = @('cm', 'ft', 'in', 'm', 'mm', 'nm', 'thou', 'um') }
            'project list-features --params' { return }
            'project list-features --project' { return }
            'rpt release-report --major' { $values = @('1') }
            'rpt release-report --tolerance' { $units = @('cm', 'ft', 'in', 'm', 'mm', 'nm', 'thou', 'um') }
            'rpt release-report --params' { return }
            'rpt release-report --project' { return }
            'sim run-program --major' { $values = @('1') }
            'sim run-program --tolerance' { $units = @('cm', 'ft', 'in', 'm', 'mm', 'nm', 'thou', 'um') }
            'sim run-program --params' { return }
            'sim run-program --project' { return }
            'trust sign-record --major' { $values = @('1') }
            'trust sign-record --tolerance' { $units = @('cm', 'ft', 'in', 'm', 'mm', 'nm', 'thou', 'um') }
            'trust sign-record --params' { return }
            'trust sign-record --project' { return }
        }
        if ($units) {
            if ($wordToComplete -cmatch '^([+-]?[0-9]+(\.[0-9]+)?([eE][+-]?[0-9]+)?)') {
                $num = $Matches[1]
                $candidates = @($units | ForEach-Object { $num + $_ })
            }
        } elseif ($values) {
            $candidates = $values
        } else {
            switch -CaseSensitive ($cmd) {
                'align adopt-alignment' { $candidates = @('--app', '--confirm-human', '--dry-run', '--help', '--json', '--major', '--params', '--project', '--version') }
                'align run-bestfit' { $candidates = @('--app', '--confirm-human', '--dry-run', '--help', '--json', '--major', '--params', '--project', '--tolerance', '--version') }
                'align set-datum' { $candidates = @('--angle', '--app', '--confirm-human', '--dry-run', '--frame', '--help', '--json', '--major', '--mode', '--note', '--offset', '--params', '--project', '--source', '--version') }
                'egress send' { $candidates = @('--app', '--confirm-human', '--dry-run', '--help', '--json', '--major', '--params', '--project', '--tolerance', '--version') }
                'motion move-axis' { $candidates = @('--app', '--confirm-human', '--dry-run', '--help', '--json', '--major', '--params', '--project', '--tolerance', '--version') }
                'plugin install-pack' { $candidates = @('--app', '--confirm-human', '--dry-run', '--help', '--json', '--major', '--params', '--project', '--tolerance', '--version') }
                'probe read-temperature' { $candidates = @('--app', '--confirm-human', '--dry-run', '--help', '--json', '--major', '--params', '--project', '--tolerance', '--version') }
                'program save-draft' { $candidates = @('--app', '--confirm-human', '--dry-run', '--help', '--json', '--major', '--params', '--project', '--tolerance', '--version') }
                'project list-features' { $candidates = @('--app', '--confirm-human', '--dry-run', '--help', '--json', '--major', '--params', '--project', '--tolerance', '--version') }
                'rpt release-report' { $candidates = @('--app', '--confirm-human', '--dry-run', '--help', '--json', '--major', '--params', '--project', '--tolerance', '--version') }
                'sim run-program' { $candidates = @('--app', '--confirm-human', '--dry-run', '--help', '--json', '--major', '--params', '--project', '--tolerance', '--version') }
                'trust sign-record' { $candidates = @('--app', '--confirm-human', '--dry-run', '--help', '--json', '--major', '--params', '--project', '--tolerance', '--version') }
            }
        }
    }
    $candidates | Where-Object { $_.StartsWith($wordToComplete, [System.StringComparison]::Ordinal) } | ForEach-Object {
        [System.Management.Automation.CompletionResult]::new($_, $_, 'ParameterValue', $_)
    }
}
