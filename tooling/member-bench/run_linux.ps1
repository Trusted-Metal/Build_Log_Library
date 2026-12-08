<#
.SYNOPSIS
  Runs phase1.sh (the main pass at -Layers, the consolidated sensors, the kill test and the live readers; -Stages picks some)
  inside Debian bookworm with the distribution's libhdf5 (1.10.8, what the deployed ClearBox Capture container ships), on a Docker volume rather than a Windows bind mount.

.DESCRIPTION
  The bench is built in the container (its own target volume, so the Windows build is untouched). The archives are written to
  the `mbench-work` volume, which lives on the Docker VM's disk: absolute speeds are not comparable with the host runs; the
  point is whether the findings hold on Linux (ext4, SIGKILL, page cache, many readers). Results go to -Results. Needs Docker.

  .\run_linux.ps1 -Real C:\path\Story7.5.1.1.h5 -Results C:\bench\phase1_linux
#>
param(
    [Parameter(Mandatory)][string]$Real,
    [string]$Results = "$env:TEMP\mbench_linux",
    [int]$Layers = 1000,
    [int]$Kills = 20,
    [string]$Stages = 'main kill readers consolidated',
    [string]$Image = 'rust:1-bookworm'
)

$ErrorActionPreference = 'Stop'
$repo = (Resolve-Path (Join-Path $PSScriptRoot '..\..')).Path
$realDir = Split-Path $Real -Parent
$realName = Split-Path $Real -Leaf
New-Item -ItemType Directory -Force $Results | Out-Null

$dockerfile = "FROM $Image`nRUN apt-get update -qq && apt-get install -y -qq libhdf5-dev pkg-config time && rm -rf /var/lib/apt/lists/*`n"
$dockerfile | docker build -q -t mbench-bookworm -
if ($LASTEXITCODE -ne 0) { throw 'docker build failed' }

$realArg = "'" + ("/real/$realName").Replace("'", "'\''") + "'" # one shell word, whatever the file is called
$script = 'dpkg -s libhdf5-dev | grep ^Version | tee /results/libhdf5_version.txt && ' +
'cd tooling/member-bench && cargo build --release 2>&1 | tail -3 && ' +
"sed 's/\r$//' phase1.sh > /tmp/phase1.sh && " +
"bash /tmp/phase1.sh /cargo-target/release/member-bench $realArg /results /work $Layers $Kills 40 '$Stages'"
docker run --rm `
    -v "${repo}:/src" -v "mbench-target:/cargo-target" -v "lbl-cargo:/usr/local/cargo/registry" -v "mbench-work:/work" `
    -v "${realDir}:/real:ro" -v "${Results}:/results" `
    -e CARGO_TARGET_DIR=/cargo-target -w /src mbench-bookworm bash -c "set -o pipefail; $script"
if ($LASTEXITCODE -ne 0) { throw "the container run failed ($LASTEXITCODE)" }
Write-Output "done: $Results"
