# Phase 1 of the V18 members plan (docs/layouts/v18-members.md, section 12): the measurements that settle the open items.
#
#   .\phase1.ps1 -Src C:\path\Story7.5.1.1.h5 -Out C:\bench\phase1 -Stage main     # pages, checksums, sensors, range reads
#   .\phase1.ps1 -Src ... -Out ... -Stage fsync                                    # what an fsync per layer costs
#   .\phase1.ps1 -Src ... -Out ... -Stage kill -Kills 30                           # random kills, recover, check the source
#   .\phase1.ps1 -Src ... -Out ... -Stage readers                                  # 0, 1, 4 and 16 live readers
#
# Every stage appends to <Out>\results.jsonl (one JSON object per line, each with a `tag`) and deletes its archives when done.
param(
    [Parameter(Mandatory)] [string] $Src,
    [Parameter(Mandatory)] [string] $Out,
    [Parameter(Mandatory)] [ValidateSet('main', 'fsync', 'kill', 'readers', 'interleaved', 'consolidated')] [string] $Stage,
    [int] $Layers = 3000,
    [double] $RecoatS = 30,
    [int] $Kills = 30,
    [int[]] $Readers = @(0, 1, 4, 16),
    [int] $LiveLayers = 40
)
$ErrorActionPreference = 'Stop'
$exe = Join-Path $PSScriptRoot 'target\release\member-bench.exe'
New-Item -ItemType Directory -Force $Out | Out-Null
$results = Join-Path $Out 'results.jsonl'

function Add-Result($j, [string] $tag) {
    $j | Add-Member -NotePropertyName tag -NotePropertyValue $tag -Force
    ($j | ConvertTo-Json -Compress -Depth 8) | Add-Content -Encoding utf8 $results
}

function ConvertTo-ArgumentList([string[]] $argv) {
    # Start-Process joins -ArgumentList into one command line without quoting its elements, so a path with a space would split
    $argv | ForEach-Object {
        $s = $_ -replace '(\\*)"', '$1$1\"' # backslashes before a quote are doubled and the quote escaped
        $s = $s -replace '(\\+)$', '$1$1'   # and so are those before the closing quote
        '"' + $s + '"'
    }
}

function Start-Bench([string[]] $argv, [string] $tag) {
    $p = Start-Process $exe -ArgumentList (ConvertTo-ArgumentList $argv) -RedirectStandardOutput (Join-Path $Out "$tag.out") `
        -RedirectStandardError (Join-Path $Out "$tag.err") -PassThru -WindowStyle Hidden
    $null = $p.Handle # without this, ExitCode reads as empty once the process has exited
    $p
}

function Complete-Bench($p, [string] $tag, [switch] $AllowFailure) {
    $p.WaitForExit()
    if ($p.ExitCode -ne 0 -and -not $AllowFailure) {
        throw "$tag failed: $(Get-Content (Join-Path $Out "$tag.err") -Tail 5 | Out-String)"
    }
    foreach ($line in Get-Content (Join-Path $Out "$tag.out")) { Add-Result ($line | ConvertFrom-Json) $tag }
    $p.ExitCode
}

function Invoke-Measured([string[]] $argv, [string] $tag) {
    Write-Host "$(Get-Date -Format HH:mm:ss) $tag"
    $p = Start-Bench $argv $tag
    $peak = 0; $perf = @()
    while (-not $p.HasExited) {
        try { $p.Refresh(); $peak = [Math]::Max($peak, $p.PeakWorkingSet64) } catch {}
        # the processor's performance against its nominal speed (above 100 with boost): a throttled machine shows here
        try { $perf += (Get-Counter '\Processor Information(_Total)\% Processor Performance' -SampleInterval 1 -MaxSamples 1).CounterSamples[0].CookedValue } catch {}
    }
    $null = Complete-Bench $p $tag
    $avg = if ($perf.Count) { [Math]::Round(($perf | Measure-Object -Average).Average, 0) } else { $null }
    Add-Result ([pscustomobject]@{ what = 'memory'; peak_working_set_mb = [Math]::Round($peak / 1MB, 1); cpu_performance_pct = $avg }) $tag
}

$source = @('--real', $Src, '--recoat-s', $RecoatS)

switch ($Stage) {
    'main' {
        # A: V18 as it is. B: members as the spec has them (text values, chunk statistics only).
        # C: members with page statistics and float64 sensor values (the two alternatives, each attributable on its own: page
        #    statistics change only the laser members, the value type only the sensor chunks).
        $a = Join-Path $Out 'a_h5enc.lbl'; $b = Join-Path $Out 'b_pq.lbl'; $c = Join-Path $Out 'c_pq_pagestats_f64.lbl'
        Remove-Item $a, $b, $c -ErrorAction SilentlyContinue
        Invoke-Measured (@('write', '--format', 'h5enc', '--path', $a, '--max-layers', $Layers) + $source) 'write_a_h5enc'
        Invoke-Measured (@('write', '--format', 'pq', '--path', $b, '--max-layers', $Layers) + $source) 'write_b_pq'
        Invoke-Measured (@('write', '--format', 'pq', '--path', $c, '--max-layers', $Layers, '--page-stats', '--sensor-value', 'f64') + $source) 'write_c_pq_pagestats_f64'
        Invoke-Measured @('read', '--path', $a) 'read_a_h5enc'
        Invoke-Measured @('read', '--path', $b, '--index') 'read_b_index'
        Invoke-Measured @('read', '--path', $b, '--index', '--verify-crc') 'read_b_index_crc'
        Invoke-Measured @('read', '--path', $b) 'read_b_noindex'
        Invoke-Measured @('read', '--path', $c, '--index') 'read_c_index'
        Invoke-Measured @('verify', '--a', $a, '--b', $b, '--index', '--verify-crc') 'verify_a_b'
        Invoke-Measured (@('check-source', '--path', $b, '--index', '--verify-crc') + $source) 'check_source_b'
        Invoke-Measured (@('check-source', '--path', $c, '--index') + $source) 'check_source_c'
        foreach ($line in python (Join-Path $PSScriptRoot 'inspect_archives.py') $a $b $c) { Add-Result ($line | ConvertFrom-Json) 'inspect' }
        Remove-Item $a, $b, $c
    }
    'fsync' {
        foreach ($sync in @($false, $true, $false, $true)) {
            $f = Join-Path $Out 'fsync.lbl'; Remove-Item $f -ErrorAction SilentlyContinue
            $argv = @('write', '--format', 'pq', '--path', $f, '--max-layers', 600) + $source
            if ($sync) { $argv += '--fsync' }
            Invoke-Measured $argv "write_fsync_$sync"
            Remove-Item $f
        }
    }
    'kill' {
        # The writer is killed at a random moment (a process kill: what the OS was handed survives; a power cut, which only
        # an fsync protects against, cannot be simulated here). The archive is then recovered and checked against the source:
        # every layer it keeps must be whole and equal, and it must keep every layer whose record the writer had flushed.
        $rng = [Random]::new(18)
        for ($i = 1; $i -le $Kills; $i++) {
            $f = Join-Path $Out 'kill.lbl'; $prog = Join-Path $Out 'kill.progress'
            Remove-Item $f, $prog -ErrorAction SilentlyContinue
            $sync = ($i % 3 -eq 0)
            $argv = @('write', '--format', 'pq', '--path', $f, '--max-layers', 100000, '--progress', $prog) + $source
            if ($sync) { $argv += '--fsync' }
            $p = Start-Bench $argv "kill_write_$i"
            while (-not (Test-Path $f) -and -not $p.HasExited) { Start-Sleep -Milliseconds 10 }
            $ms = $rng.Next(0, 15000)
            Start-Sleep -Milliseconds $ms
            Stop-Process -Id $p.Id -Force
            $p.WaitForExit()
            $flushed = if (Test-Path $prog) { [int](Get-Content $prog -Raw) } else { 0 }
            $bytes = (Get-Item $f).Length
            $p = Start-Bench @('recover', '--path', $f) "kill_recover_$i"
            $rc = Complete-Bench $p "kill_recover_$i" -AllowFailure
            $kept = -1; $equal = $false
            if ($rc -eq 0) {
                $kept = (Get-Content (Join-Path $Out "kill_recover_$i.out") | ConvertFrom-Json).layers
                $p = Start-Bench (@('check-source', '--path', $f, '--index', '--verify-crc') + $source) "kill_check_$i"
                $equal = (Complete-Bench $p "kill_check_$i" -AllowFailure) -eq 0
            }
            # a file killed before its header was written holds nothing to recover, and is fine if no layer was flushed
            $r = [pscustomobject]@{ what = 'kill'; i = $i; fsync = $sync; killed_after_ms = $ms; bytes_at_kill = $bytes
                layers_flushed = $flushed; layers_kept = $kept; recovered = ($rc -eq 0); equal_to_source = $equal
                ok = (($rc -eq 0 -and $equal -and $kept -ge $flushed) -or ($rc -ne 0 -and $flushed -eq 0)) }
            Add-Result $r "kill_$i"
            Write-Host ("kill {0}: after {1} ms, flushed {2}, kept {3}, equal {4}" -f $i, $ms, $flushed, $kept, $equal)
            Remove-Item $f
        }
    }
    'readers' {
        # A realtime write (no recoat: the lasers' own pace) with N live readers, each reading every layer as it completes
        # and checking its CRCs.
        foreach ($n in $Readers) {
            $f = Join-Path $Out "live_$n.lbl"; Remove-Item $f -ErrorAction SilentlyContinue
            $rs = @(for ($k = 1; $k -le $n; $k++) { Start-Bench @('live', '--path', $f, '--verify-crc') "live_${n}_reader_$k" })
            Invoke-Measured @('write', '--format', 'pq', '--path', $f, '--real', $Src, '--max-layers', $LiveLayers, '--realtime') "live_${n}_writer"
            for ($k = 1; $k -le $n; $k++) { $null = Complete-Bench $rs[$k - 1] "live_${n}_reader_$k" }
            Remove-Item $f
        }
    }
    'consolidated' {
        # The spec's members with the consolidated sensor member written at the end: its cost, the sensor queries through it,
        # and its records against the chunks' (the same file opened with the index, and without it).
        $f = Join-Path $Out 'd_pq_consolidated.lbl'; Remove-Item $f -ErrorAction SilentlyContinue
        Invoke-Measured (@('write', '--format', 'pq', '--path', $f, '--max-layers', $Layers, '--consolidate-sensors') + $source) 'write_d_pq_consolidated'
        Invoke-Measured @('read', '--path', $f, '--index') 'read_d_index'
        Invoke-Measured @('read', '--path', $f, '--index', '--verify-crc') 'read_d_index_crc'
        Invoke-Measured @('verify', '--a', $f, '--b', $f, '--index-a') 'verify_d_consolidated_against_chunks'
        foreach ($line in python (Join-Path $PSScriptRoot 'inspect_archives.py') $f) { Add-Result ($line | ConvertFrom-Json) 'inspect' }
        Remove-Item $f
    }
    'interleaved' {
        # The timing comparison under the same conditions: the three variants alternate, three times over, each written and
        # read, so a machine that throttles part of the way through slows all of them alike (compare within a round).
        for ($r = 1; $r -le 3; $r++) {
            foreach ($v in @(@('h5enc'), @('pq', '--consolidate-sensors'), @('pq', '--consolidate-sensors', '--page-stats', '--sensor-value', 'f64'))) {
                $name = ($v -join '_') -replace '--consolidate-sensors', 'cons' -replace '--', '' -replace '-', ''
                $f = Join-Path $Out "il_$name.lbl"; Remove-Item $f -ErrorAction SilentlyContinue
                Invoke-Measured (@('write', '--format') + $v + @('--path', $f, '--max-layers', $Layers) + $source) "il_write_${name}_$r"
                if ($v[0] -eq 'h5enc') {
                    Invoke-Measured @('read', '--path', $f) "il_read_${name}_$r"
                } else {
                    # page by page (Parquet's reader), whole column chunks, whole column chunks checked against their CRCs
                    Invoke-Measured @('read', '--path', $f, '--index') "il_read_${name}_$r"
                    Invoke-Measured @('read', '--path', $f, '--index', '--prefetch') "il_read_${name}_prefetch_$r"
                    Invoke-Measured @('read', '--path', $f, '--index', '--verify-crc') "il_read_${name}_crc_$r"
                }
                Remove-Item $f
            }
        }
    }
}
Write-Host "results: $results"
