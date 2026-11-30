# Exercise the signed-updater installer's NSIS update mode on an ephemeral runner.
# This does not exercise WebView input, a real reboot, or live speech recognition.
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
    $process = Start-Process -FilePath $Installer -ArgumentList "$Mode /D=$Destination" -PassThru -Wait
    if ($process.ExitCode -ne 0) {
        throw "NSIS failed ($($process.ExitCode)): $Installer"
    }
}

$desktop = Join-Path (Split-Path -Parent $PSScriptRoot) 'desktop/src-tauri'
$output = Join-Path $desktop 'target/release/bundle/nsis'
$candidates = @(Get-ChildItem -LiteralPath $output -File -Filter '*-setup.exe')
if ($candidates.Count -ne 1) { throw 'Expected one freshly built NSIS installer.' }
$candidate = $candidates[0]
$builtApp = Join-Path $desktop 'target/release/solflow.exe'
$builtMcp = Join-Path $desktop 'binaries/solflow-mcp-x86_64-pc-windows-msvc.exe'
$version = (Get-Content -LiteralPath (Join-Path $desktop 'tauri.conf.json') -Raw | ConvertFrom-Json).version
if ([version]$version -le [version]'1.1.1') { throw 'The upgrade candidate must be newer than 1.1.1.' }
$profile = Join-Path $env:APPDATA 'ru.ivansolomin.solflow'
if (Test-Path -LiteralPath $profile) { throw 'Expected a clean Sol Flow user data directory.' }

$work = Join-Path $env:RUNNER_TEMP ('solflow-upgrade-' + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $work | Out-Null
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

Install-Nsis $candidate.FullName '/S /UPDATE' $installation
$candidateAppHash = Get-Sha256 $builtApp
if ($candidateAppHash -eq $baselineAppHash -or (Get-Sha256 $installedApp) -ne $candidateAppHash) {
    throw "NSIS did not install the new Sol Flow $version executable."
}
if ((Get-Sha256 (Join-Path $installation 'solflow-mcp.exe')) -ne (Get-Sha256 $builtMcp)) {
    throw 'The installed MCP sidecar does not match the freshly built one.'
}
foreach ($file in $fixtures.Keys) {
    if ((Get-Sha256 (Join-Path $profile $file)) -ne $before[$file]) { throw "Installer changed $file" }
}

$native = Join-Path $env:SOLFLOW_GIGAAM_V4_SHERPA 'lib'
$nativeFiles = @(Get-ChildItem -LiteralPath $native -File -Filter '*.dll')
foreach ($required in 'sherpa-onnx-c-api.dll', 'onnxruntime.dll') {
    if ($required -notin $nativeFiles.Name) { throw "Missing staged Windows runtime: $required" }
}
$dllHashes = [ordered]@{}
foreach ($file in $nativeFiles) {
    $sha = Get-Sha256 (Join-Path $installation $file.Name)
    if ($sha -ne (Get-Sha256 $file.FullName)) { throw "Wrong packaged runtime: $($file.Name)" }
    $dllHashes[$file.Name] = $sha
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
    candidate_setup_sha256 = Get-Sha256 $candidate.FullName
    installed_exe_sha256 = $candidateAppHash
    preserved_fixture_files = $fixtures.Count
    sherpa_dll_sha256 = $dllHashes
    launch_survived_seconds = 10
} | ConvertTo-Json -Depth 3 | Set-Content -LiteralPath (Join-Path $output 'windows-upgrade.json') -Encoding utf8
Write-Host ('Sol Flow 1.1.1 -> {0}. Synthetic data preserved and installed program launched.' -f $version)
