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
# Test against the latest published Windows installer older than the candidate.
$baseline = if ([version]$version -gt [version]'1.3.0') {
    @{
        version = '1.3.0'
        setup = 'a6185f9ac61a9892f808e39c5547f879bcf126741b56047b19d8772000d5650c'
        exe = 'be62a75e9c0254129a95d4800f5dd10d5f00ce37df8db1f1685b107f42713466'
    }
} elseif ([version]$version -gt [version]'1.2.1') {
    @{
        version = '1.2.1'
        setup = '66e96cd8f23e9834e396dbe80d7f3b45aca3f2de080a0e306c476a7e0fef9ca8'
        exe = '835ca7d1ec765500d3b9be28b3d9c4002423f2de23076dc0d0f6c189ddd112e9'
    }
} elseif ([version]$version -gt [version]'1.2.0') {
    @{
        version = '1.2.0'
        setup = 'd79a4e0ce36fef6d3844a2a4d84110a234cdbd3cafae7ad11e1f7988771be435'
        exe = '2c18758945c84df7a46c9e1cb34d25a77c14c9f999e9158d193e48080afc4ac5'
    }
} else {
    @{
        version = '1.1.1'
        setup = '437df9612aa5437de28314e964a7316941fab12700aa0f40871ecc0ab27bb302'
        exe = '7a85d0e48cc97026b081f0e9b8610ab572d12962899ba3bdf60fc1da4538ad7c'
    }
}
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
foreach ($required in 'sherpa-onnx-c-api.dll', 'onnxruntime.dll', 'solflow_llama.dll', 'transcribe.dll', 'ggml.dll', 'ggml-base.dll', 'ggml-vulkan.dll') {
    if (!$payloadHashes.ContainsKey($required)) { throw "Missing packaged Windows runtime: $required" }
}
if (!$CandidateDirectory) {
    $runtime = Join-Path $desktop 'target/windows-package-runtime'
    foreach ($file in Get-ChildItem -LiteralPath $runtime -File -Filter '*.dll') {
        if ($payloadHashes[$file.Name] -ne (Get-Sha256 $file.FullName)) { throw "Wrong packaged runtime: $($file.Name)" }
    }
}

$installation = Join-Path $work 'Sol Flow'
$baselineName = "SolFlow_$($baseline.version)_x64-setup.exe"
$previous = Join-Path $work $baselineName
$source = "https://github.com/isoloma-ux/solflow/releases/download/v$($baseline.version)/$baselineName"
Invoke-WebRequest -Uri $source -OutFile $previous -TimeoutSec 120
if ((Get-Sha256 $previous) -ne $baseline.setup) {
    throw "Unexpected checksum for the published $($baseline.version) installer."
}

Install-Nsis $previous '/S' $installation
$installedApp = Join-Path $installation 'solflow.exe'
if ((Get-Sha256 $installedApp) -ne $baseline.exe) {
    throw "The installed baseline binary is not the published $($baseline.version)."
}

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
if ($candidateAppHash -eq $baseline.exe) { throw 'The new installer contains the old application executable.' }
foreach ($name in $payloadHashes.Keys) {
    $installedHash = Get-Sha256 (Join-Path $installation $name)
    if ($installedHash -ne $payloadHashes[$name]) {
        throw "Installed $name has SHA-256 $installedHash; expected $($payloadHashes[$name]) from the installer."
    }
}
foreach ($file in $fixtures.Keys) {
    if ((Get-Sha256 (Join-Path $profile $file)) -ne $before[$file]) { throw "Installer changed $file" }
}

if ([version]$version -ge [version]'1.3.0') {
    $speechCheck = Join-Path $PSScriptRoot 'check-desktop-speech.py'
    if ($CandidateDirectory) {
        & python $speechCheck --installed $installation
    } else {
        & python $speechCheck --installed $installation --test-gigaam
    }
    if ($LASTEXITCODE -ne 0) { throw 'Speech inference failed after the upgrade.' }
}

# Launch in a system-only environment. Waiting for a live process alone can
# also succeed for an application stuck in the Windows loader's error dialog.
$originalPath = $env:PATH
try {
    $env:PATH = "$env:SystemRoot\System32;$env:SystemRoot"
    $app = Start-Process -FilePath $installedApp -WorkingDirectory $installation -PassThru
} finally {
    $env:PATH = $originalPath
}
try {
    $deadline = [DateTime]::UtcNow.AddSeconds(45)
    do {
        if ($app.WaitForExit(500)) { throw "Installed Sol Flow exited during launch ($($app.ExitCode))." }
        $webview = @(Get-CimInstance Win32_Process -Filter "Name='msedgewebview2.exe' AND ParentProcessId=$($app.Id)")
    } until ($webview.Count -gt 0 -or [DateTime]::UtcNow -ge $deadline)
    if (!$webview.Count) { throw 'Installed Sol Flow did not start its WebView2 browser.' }
    if ($app.WaitForExit(10000)) { throw "Installed Sol Flow exited after opening WebView2 ($($app.ExitCode))." }
} finally {
    if (!$app.HasExited) { Stop-Process -Id $app.Id -ErrorAction SilentlyContinue }
}

[ordered]@{
    baseline = $baseline.version
    candidate = $version
    baseline_setup_sha256 = $baseline.setup
    candidate_setup_sha256 = $candidateSetupHash
    installed_exe_sha256 = $candidateAppHash
    preserved_fixture_files = $fixtures.Count
    installed_payload_sha256 = $payloadHashes
    installed_webview_started = $true
    launch_survived_seconds = 10
} | ConvertTo-Json -Depth 3 | Set-Content -LiteralPath (Join-Path $output 'windows-upgrade.json') -Encoding utf8
Write-Host ('Sol Flow {0} -> {1}. Synthetic data preserved and installed program launched.' -f $baseline.version, $version)
