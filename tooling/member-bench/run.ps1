# Runs the member benchmark: every format writes the same real layers, is read with every query (members with and without the
# consolidated index), and is verified value for value against the V18 file. Records peak memory of each process. Deletes each
# output when it is done with it, so the disk holds at most the V18 reference and one other file.
#
#   .\run.ps1 -Src C:\path\Story7.5.1.1.h5 -Out C:\temp\mbench\run600 -Layers 600
#   .\run.ps1 -Src ... -Out ... -Layers 3000 -Repeats 3
param(
    [Parameter(Mandatory)] [string] $Src,
    [Parameter(Mandatory)] [string] $Out,
    [int] $Layers = 600,
    [int] $Repeats = 1,
    [string[]] $Formats = @('h5', 'h5enc', 'pq', 'pqcodec', 'native', 'pq-gzip3')
)
$ErrorActionPreference = 'Stop'
$exe = Join-Path $PSScriptRoot 'target\release\member-bench.exe'
New-Item -ItemType Directory -Force $Out | Out-Null
$results = Join-Path $Out 'results.jsonl'

function ConvertTo-ArgumentList([string[]] $argv) {
    # Start-Process joins -ArgumentList into one command line without quoting its elements, so a path with a space would split
    $argv | ForEach-Object {
        $s = $_ -replace '(\\*)"', '$1$1\"' # backslashes before a quote are doubled and the quote escaped
        $s = $s -replace '(\\+)$', '$1$1'   # and so are those before the closing quote
        '"' + $s + '"'
    }
}

function Invoke-Measured([string[]] $argv, [string] $tag) {
    $stdout = Join-Path $Out "$tag.out"; $stderr = Join-Path $Out "$tag.err"
    $p = Start-Process $exe -ArgumentList (ConvertTo-ArgumentList $argv) -RedirectStandardOutput $stdout -RedirectStandardError $stderr -PassThru -WindowStyle Hidden
    $null = $p.Handle # without this, ExitCode reads as empty once the process has exited
    $peak = 0
    while (-not $p.HasExited) {
        try { $p.Refresh(); $peak = [Math]::Max($peak, $p.PeakWorkingSet64) } catch {}
        Start-Sleep -Milliseconds 200
    }
    $p.WaitForExit()
    if ($p.ExitCode -ne 0) { throw "$tag failed: $(Get-Content $stderr -Tail 5 | Out-String)" }
    foreach ($line in Get-Content $stdout) {
        $j = $line | ConvertFrom-Json
        $j | Add-Member -NotePropertyName tag -NotePropertyValue $tag -Force
        ($j | ConvertTo-Json -Compress -Depth 8) | Add-Content -Encoding utf8 $results
    }
    "{""what"":""memory"",""tag"":""$tag"",""peak_working_set_mb"":$([Math]::Round($peak / 1MB, 1))}" | Add-Content -Encoding utf8 $results
}

$ref = Join-Path $Out 'ref_h5.lbl'
# every other format is verified against the h5 reference, so it is written first whatever -Formats lists or in what order
$Formats = @('h5') + @($Formats | Where-Object { $_ -ne 'h5' })
foreach ($name in $Formats) {
    $format, $comp = $name -split '-', 2
    $path = if ($name -eq 'h5') { $ref } else { Join-Path $Out "$name.lbl" }
    for ($r = 1; $r -le $Repeats; $r++) {
        Remove-Item $path -ErrorAction SilentlyContinue
        $argv = @('write', '--format', $format, '--path', $path, '--real', $Src, '--max-layers', $Layers)
        if ($comp) { $argv += @('--pq-comp', $comp) }
        Write-Host "write $name ($r of $Repeats)"
        Invoke-Measured $argv "write_${name}_$r"
    }
    Write-Host "read $name"
    Invoke-Measured @('read', '--path', $path) "read_$name"
    if ($format -notlike 'h5*') { Invoke-Measured @('read', '--path', $path, '--index') "read_${name}_index" }
    if ($name -ne 'h5') {
        Write-Host "verify $name"
        Invoke-Measured @('verify', '--a', $ref, '--b', $path) "verify_$name"
        Remove-Item $path
    }
}
Remove-Item $ref -ErrorAction SilentlyContinue
Write-Host "results: $results"
