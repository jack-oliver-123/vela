[CmdletBinding()]
param(
    [switch]$ConfirmIsolatedRunner,
    [string]$TargetDir
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
# Run with cargo dependencies already cached. Only the compile cache can be reused;
# the Vela profile and Git repositories are temporary and never use real tasks.
if ($env:OS -ne 'Windows_NT') {
    throw 'This acceptance test requires an isolated Windows runner.'
}

if (-not $ConfirmIsolatedRunner) {
    throw 'Run only on an isolated Windows VM or runner; pass -ConfirmIsolatedRunner to acknowledge.'
}

$root = Split-Path -Parent $PSScriptRoot
$scratch = Join-Path ([IO.Path]::GetTempPath()) ('vela-orchestration-' + [guid]::NewGuid().ToString('N'))
$names = @(
    'VELA_HOME', 'VELA_NATIVE_HELPER', 'VELA_ORCHESTRATION_ACCEPTANCE', 'CARGO_TARGET_DIR',
    'GIT_CONFIG_GLOBAL', 'GIT_CONFIG_NOSYSTEM', 'GIT_CONFIG_COUNT',
    'GIT_CONFIG_PARAMETERS', 'GIT_DIR', 'GIT_WORK_TREE', 'GIT_INDEX_FILE',
    'GIT_COMMON_DIR', 'GIT_OBJECT_DIRECTORY', 'GIT_ALTERNATE_OBJECT_DIRECTORIES',
    'GIT_TEMPLATE_DIR'
)
$previous = @{}
foreach ($name in $names) { $previous[$name] = [Environment]::GetEnvironmentVariable($name, 'Process') }

New-Item -ItemType Directory -Path $scratch | Out-Null
Push-Location $root
try {
    foreach ($name in ($names | Where-Object { $_ -like 'GIT_*' })) {
        # Git treats GIT_DIR='' as an invalid path. Remove the entry entirely.
        if (Test-Path -LiteralPath "Env:$name") {
            Remove-Item -LiteralPath "Env:$name"
        }
    }
    $env:GIT_CONFIG_NOSYSTEM = '1'
    $env:GIT_CONFIG_GLOBAL = Join-Path $scratch 'gitconfig'
    $env:GIT_TEMPLATE_DIR = Join-Path $scratch 'git-template'
    New-Item -ItemType File -Path $env:GIT_CONFIG_GLOBAL | Out-Null
    New-Item -ItemType Directory -Path $env:GIT_TEMPLATE_DIR | Out-Null
    # CI pins RUSTUP_TOOLCHAIN to an exact nightly; a bare +nightly here
    # would override that pin with whatever nightly is current. Locally,
    # fall back to the nightly channel as before.
    if (-not $env:RUSTUP_TOOLCHAIN) { $env:RUSTUP_TOOLCHAIN = 'nightly' }
    $env:VELA_ORCHESTRATION_ACCEPTANCE = '1'
    $env:VELA_HOME = Join-Path $scratch 'profile'
    $env:CARGO_TARGET_DIR = if ($TargetDir) { [IO.Path]::GetFullPath($TargetDir) } else { Join-Path $scratch 'target' }

    & cargo build --offline --locked --release -p vela-native
    if ($LASTEXITCODE -ne 0) { throw "vela-native helper build failed: $LASTEXITCODE" }
    $env:VELA_NATIVE_HELPER = Join-Path $env:CARGO_TARGET_DIR 'release\vela-native.exe'
    if (-not (Test-Path -LiteralPath $env:VELA_NATIVE_HELPER -PathType Leaf)) {
        throw 'The isolated executable vela-native.exe is missing.'
    }

    $output = & cargo test --offline --locked --release -p vela-core --test windows_orchestration_acceptance five_live_windows_worktrees_release_processes_ports_and_slots -- --ignored --exact --nocapture --test-threads=1
    $testExit = $LASTEXITCODE
    $output | Write-Output
    if ($testExit -ne 0) { throw "Windows orchestration test failed: $testExit" }
    $passed = @($output | Where-Object { $_ -match 'PASS: ' })
    if ($passed.Count -ne 3 -or -not ($output -match 'test result: ok\. 1 passed; 0 failed')) {
        throw 'Windows orchestration did not produce all three live acceptance records.'
    }
} finally {
    Pop-Location
    foreach ($name in $names) {
        if ($null -ne $previous[$name]) {
            [Environment]::SetEnvironmentVariable($name, $previous[$name], 'Process')
        } elseif (Test-Path -LiteralPath "Env:$name") {
            Remove-Item -LiteralPath "Env:$name"
        }
    }
    Remove-Item -LiteralPath $scratch -Force -Recurse
}
