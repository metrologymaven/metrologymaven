# How long `fid mcp --headless` takes to the answers to initialize and to the first tools/list.
#   start.ps1 <rounds> <name>=<fid>...
$rounds, $programs = $args
$asks = '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"look","version":"1"}}}',
    '{"jsonrpc":"2.0","method":"notifications/initialized"}', '{"jsonrpc":"2.0","id":2,"method":"tools/list"}'
"cores: $([Environment]::ProcessorCount)"
$all = foreach ($round in 1..[int]$rounds) {
    foreach ($with in 'no project', 'min.fid') {
        foreach ($p in $programs) {
            $name, $path = $p -split '=', 2
            $i = [Diagnostics.ProcessStartInfo]::new($path)
            foreach ($a in @('mcp', '--headless') + $(if ($with -eq 'min.fid') { '--project', 'root:work/min.fid' })) { $i.ArgumentList.Add($a) }
            $i.RedirectStandardInput = $i.RedirectStandardOutput = $i.RedirectStandardError = $true
            $clock = [Diagnostics.Stopwatch]::StartNew()
            $run = [Diagnostics.Process]::Start($i)
            foreach ($ask in $asks) { $run.StandardInput.WriteLine($ask) }
            $run.StandardInput.Flush()
            $first = $run.StandardOutput.ReadLine(); $init = $clock.ElapsedMilliseconds
            $second = $run.StandardOutput.ReadLine(); $list = $clock.ElapsedMilliseconds
            $run.StandardInput.Close()
            if (-not $run.WaitForExit(30000)) { $run.Kill() }
            if ("$first" -notmatch '"id":1' -or "$second" -notmatch '"tools"') { "NO ANSWER $name $with`: $first $second $($run.StandardError.ReadToEnd())" | Out-Host }
            [pscustomobject]@{ Round = $round; Name = $name; With = $with; Init = $init; List = $list }
        }
    }
}
foreach ($g in $all | Group-Object Name, With) {
    $middle = { param($what) $s = @($g.Group | Where-Object Round -gt 1 | ForEach-Object $what | Sort-Object); $s[[int](($s.Count - 1) / 2)] }
    $one = $g.Group | Where-Object Round -eq 1
    "$($g.Name): first start $($one.Init) / $($one.List) ms; after that, middle of $($g.Count - 1): initialize $(& $middle Init) ms, tools/list $(& $middle List) ms"
}
