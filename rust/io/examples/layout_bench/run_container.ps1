<#
.SYNOPSIS
  Runs the layout benchmark against the libhdf5 the deployed ClearBox container ships (Debian bookworm, 1.10.8) instead of the
  1.14.5 the development machine builds with, so the write findings can be checked on the library that will really run.

.DESCRIPTION
  Builds the example inside rust:1-bookworm with the distribution's libhdf5-dev (system HDF5, not the static feature), then, for each
  layout with and without the coordinate encoding, writes a build of -TargetGb from real layers (-Real, mounted read-only) onto a
  Docker volume and runs the read queries. Results go to -Results as JSON lines. Needs Docker.
  The Docker volume is on the Docker VM's disk, not the host NVMe, so absolute speeds are not comparable with the host runs; the point
  is whether the findings (headroom, no layer-end stall, the effect of the encoding) hold on 1.10.8.
#>
param(
    [Parameter(Mandatory)][string]$Real,
    [string]$Results = "$env:TEMP\lb_results_container",
    [double]$TargetGb = 5,
    [string]$Image = 'rust:1-bookworm'
)

$ErrorActionPreference = 'Stop'
$repo = (Resolve-Path (Join-Path $PSScriptRoot '..\..\..\..')).Path
$realDir = Split-Path $Real -Parent
$realName = Split-Path $Real -Leaf
New-Item -ItemType Directory -Force $Results | Out-Null

# the image carries the distribution's libhdf5 so every step (build and run) links the same one
$dockerfile = "FROM $Image`nRUN apt-get update -qq && apt-get install -y -qq libhdf5-dev pkg-config && rm -rf /var/lib/apt/lists/*`n"
$dockerfile | docker build -q -t lbl-bench-bookworm -
if ($LASTEXITCODE -ne 0) { throw 'docker build failed' }
$Image = 'lbl-bench-bookworm'

function Invoke-Docker([string]$Script) {
    docker run --rm `
        -v "${repo}:/src" -v "lbl-target:/cargo-target" -v "lbl-cargo:/usr/local/cargo/registry" -v "lbl-work:/work" `
        -v "${realDir}:/real:ro" -v "${Results}:/results" `
        -e CARGO_TARGET_DIR=/cargo-target -w /src $Image bash -c "set -o pipefail; $Script"
    if ($LASTEXITCODE -ne 0) { throw "docker step failed ($LASTEXITCODE): $Script" }
}

$build = 'dpkg -s libhdf5-dev | grep ^Version | tee /results/libhdf5_version.txt && cargo build --release -p build-log-io --example layout_bench 2>&1 | tail -3'
Invoke-Docker $build

foreach ($layout in 'build_wide', 'per_layer') {
    foreach ($enc in '', '--encode') {
        $tag = "$layout" + $(if ($enc) { '_encoded' } else { '_plain' })
        $run = "rm -f /work/x.lbl; /cargo-target/release/examples/layout_bench write --layout $layout --path /work/x.lbl --target-gb $TargetGb --real /real/$realName $enc > /results/$tag.write.jsonl 2> /results/$tag.write.log && " +
        "/cargo-target/release/examples/layout_bench read --path /work/x.lbl --repeat 3 --scan > /results/$tag.read.jsonl 2> /results/$tag.read.log; rc=`$?; rm -f /work/x.lbl; exit `$rc"
        Invoke-Docker $run
        Write-Output "done: $tag"
    }
}
Write-Output "done: $Results"
