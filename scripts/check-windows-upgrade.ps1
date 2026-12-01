# Exercise the signed-updater installer's NSIS update mode on an ephemeral runner.
# This does not exercise WebView input, a real reboot, or live speech recognition.
param(
    [string] $CandidateDirectory,
    [ValidatePattern('^[0-9a-f]{64}$')]
    [string] $ExpectedSha256
)

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

if (!$IsWindows -or $env:GITHUB_ACTIONS -ne 'true' -or $env:RUNNER_ENVIRONMENT -ne 'github-hosted') {
    throw 'The Windows upgrade check installs Sol Flow and must run on a disposable GitHub-hosted Windows runner.'
}

function Get-Sha256([string] $File) {
    return (Get-FileHash -LiteralPath $File -Algorithm SHA256).Hash.ToLowerInvariant()
}

function Install-Nsis([string] $Installer, [string] $Mode, [string] $Destination) {
    # NSIS requires /D to be the last argument, with no quotes around the path.
    $arguments = if ($Destination) { "$Mode /D=$Destination" } else { $Mode }
    $process = Start-Process -FilePath $Installer -ArgumentList $arguments -PassThru -Wait
    if ($process.ExitCode -ne 0) {
        throw "NSIS failed ($($process.ExitCode)): $Installer"
    }
}

$desktop = Join-Path (Split-Path -Parent $PSScriptRoot) 'desktop/src-tauri'
$output = if ($CandidateDirectory) { $CandidateDirectory } else { Join-Path $desktop 'target/release/bundle/nsis' }
if ($CandidateDirectory -and !$ExpectedSha256) { throw 'An existing installer must be pinned by SHA-256.' }
$candidates = @(Get-ChildItem -LiteralPath $output -File -Filter '*-setup.exe')
if ($candidates.Count -ne 1) { throw 'Expected one NSIS installer.' }
$candidate = $candidates[0]
$candidateSetupHash = Get-Sha256 $candidate.FullName
if ($ExpectedSha256 -and $candidateSetupHash -ne $ExpectedSha256) { throw 'Unexpected installer SHA-256.' }
$version = (Get-Content -LiteralPath (Join-Path $desktop 'tauri.conf.json') -Raw | ConvertFrom-Json).version
if ([version]$version -le [version]'1.1.1') { throw 'The upgrade candidate must be newer than 1.1.1.' }
$profile = Join-Path $env:APPDATA 'ru.ivansolomin.solflow'
if (Test-Path -LiteralPath $profile) { throw 'Expected a clean Sol Flow user data directory.' }

$work = Join-Path $env:RUNNER_TEMP ('solflow-upgrade-' + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $work | Out-Null
$payload = Join-Path $work 'expected-payload'
# Tauri tags the EXE with its bundle type during packaging and then restores
# the build-tree EXE. The installer payload is the reference for an update.
$seven = Join-Path $env:ProgramFiles '7-Zip/7z.exe'
if (!(Test-Path -LiteralPath $seven)) { $seven = (Get-Command 7z.exe).Source }
& $seven x -y "-o$payload" $candidate.FullName | Out-Null
if ($LASTEXITCODE -ne 0) { throw 'Could not extract the installer for payload verification.' }

$payloadFiles = @(Get-ChildItem -LiteralPath $payload -File | Where-Object { $_.Extension -eq '.dll' })
$payloadFiles += Get-Item -LiteralPath (Join-Path $payload 'solflow.exe'), (Join-Path $payload 'solflow-mcp.exe')
$payloadHashes = @{}
foreach ($file in $payloadFiles) { $payloadHashes[$file.Name] = Get-Sha256 $file.FullName }
foreach ($required in 'sherpa-onnx-c-api.dll', 'onnxruntime.dll', 'solflow_llama.dll') {
    if (!$payloadHashes.ContainsKey($required)) { throw "Missing packaged Windows runtime: $required" }
}
if (!$CandidateDirectory) {
    $native = Join-Path $env:SOLFLOW_GIGAAM_V4_SHERPA 'lib'
    foreach ($file in Get-ChildItem -LiteralPath $native -File -Filter '*.dll') {
        if ($payloadHashes[$file.Name] -ne (Get-Sha256 $file.FullName)) { throw "Wrong packaged runtime: $($file.Name)" }
    }
}

$installation = Join-Path $work 'Sol Flow'
$previous = Join-Path $work 'SolFlow_1.1.1_x64-setup.exe'
$source = 'https://github.com/isoloma-ux/solflow/releases/download/v1.1.1/SolFlow_1.1.1_x64-setup.exe'
Invoke-WebRequest -Uri $source -OutFile $previous -TimeoutSec 120
$baselineSetupHash = '437df9612aa5437de28314e964a7316941fab12700aa0f40871ecc0ab27bb302'
if ((Get-Sha256 $previous) -ne $baselineSetupHash) { throw 'Unexpected checksum for the published 1.1.1 installer.' }

Install-Nsis $previous '/S' $installation
$installedApp = Join-Path $installation 'solflow.exe'
$baselineAppHash = '7a85d0e48cc97026b081f0e9b8610ab572d12962899ba3bdf60fc1da4538ad7c'
if ((Get-Sha256 $installedApp) -ne $baselineAppHash) { throw 'The installed baseline binary is not the published 1.1.1.' }

$fixtures = [ordered]@{
    'settings.json' = '{"theme":"dark","start_hidden":true,"hotkey":"ctrl+shift+f11"}'
    'projects.json' = '[{"id":"upgrade-smoke","name":"Synthetic upgrade project"}]'
    'meetings/1760000000000/meta.json' = '{"title":"Synthetic upgrade fixture","at":1760000000000,"seconds":1,"state":"done","project":"upgrade-smoke","updated":1760000000000}'
    'meetings/1760000000000/transcript.json' = '[{"s":0,"e":1,"text":"Synthetic upgrade transcript"}]'
}
$before = @{}
foreach ($file in $fixtures.Keys) {
    $path = Join-Path $profile $file
    New-Item -ItemType Directory -Force -Path (Split-Path -Parent $path) | Out-Null
    Set-Content -LiteralPath $path -Value $fixtures[$file] -Encoding utf8 -NoNewline
    $before[$file] = Get-Sha256 $path
}

# Use the updater's passive mode and let NSIS find the registered installation.
# Launch separately below so broken relaunches do not obscure the payload check.
Install-Nsis $candidate.FullName '/P /UPDATE /ARGS'
$candidateAppHash = $payloadHashes['solflow.exe']
if ($candidateAppHash -eq $baselineAppHash) { throw 'The new installer contains the old application executable.' }
foreach ($name in $payloadHashes.Keys) {
    $installedHash = Get-Sha256 (Join-Path $installation $name)
    if ($installedHash -ne $payloadHashes[$name]) {
        throw "Installed $name has SHA-256 $installedHash; expected $($payloadHashes[$name]) from the installer."
    }
}
foreach ($file in $fixtures.Keys) {
    if ((Get-Sha256 (Join-Path $profile $file)) -ne $before[$file]) { throw "Installer changed $file" }
}

# Launch the installed binary in its own directory to catch missing dependencies.
# It reads only the synthetic profile above and runs with no downloaded model.
$app = Start-Process -FilePath $installedApp -WorkingDirectory $installation -PassThru
try {
    if ($app.WaitForExit(10000)) { throw "Installed Sol Flow exited during launch ($($app.ExitCode))." }
} finally {
    if (!$app.HasExited) { Stop-Process -Id $app.Id -ErrorAction SilentlyContinue }
}

[ordered]@{
    baseline = '1.1.1'
    candidate = $version
    baseline_setup_sha256 = $baselineSetupHash
    candidate_setup_sha256 = $candidateSetupHash
    installed_exe_sha256 = $candidateAppHash
    preserved_fixture_files = $fixtures.Count
    installed_payload_sha256 = $payloadHashes
    launch_survived_seconds = 10
} | ConvertTo-Json -Depth 3 | Set-Content -LiteralPath (Join-Path $output 'windows-upgrade.json') -Encoding utf8
Write-Host ('Sol Flow 1.1.1 -> {0}. Synthetic data preserved and installed program launched.' -f $version)
