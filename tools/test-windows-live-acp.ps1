[CmdletBinding()]
param(
    [switch]$ConfirmIsolatedRunner,
    [string]$AdapterPath,
    [string]$AdapterSha256,
    [string]$AdapterArgsJson = '[]',
    [switch]$RunLiveAcp,
    [switch]$ConfirmTestAccountAndBudget
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
if (-not $ConfirmIsolatedRunner) {
    throw 'An isolated Windows runner is required; acknowledge with -ConfirmIsolatedRunner.'
}
if ($RunLiveAcp -and -not $ConfirmTestAccountAndBudget) {
    throw 'Live ACP sends prompts; separately confirm an authorized test account and budget.'
}
if ($RunLiveAcp -and -not $AdapterSha256) {
    throw 'Live ACP requires the independently recorded adapter SHA-256.'
}
if ([Environment]::OSVersion.Platform -ne [PlatformID]::Win32NT) {
    throw 'This command only runs on an isolated Windows runner.'
}
if ($AdapterPath -notmatch '^[A-Za-z]:[\\/]' -or $AdapterPath -match '^([\\/]{2})') {
    throw 'Provide the absolute path of the ACP executable on a local Windows drive.'
}
try {
    $adapter = Get-Item -LiteralPath $AdapterPath
} catch {
    throw 'The explicitly selected ACP executable is not readable.'
}
if ($adapter -isnot [IO.FileInfo] -or $adapter.Extension -ne '.exe') {
    throw 'The ACP executable must be a local .exe file, not an alias, URL or script.'
}
$drive = [IO.DriveInfo]::new([IO.Path]::GetPathRoot($adapter.FullName))
if ($drive.DriveType -ne [IO.DriveType]::Fixed) {
    throw 'The ACP executable must be on a fixed local drive.'
}
$entry = $adapter
while ($null -ne $entry) {
    if (($entry.Attributes -band [IO.FileAttributes]::ReparsePoint) -ne 0) {
        throw 'The ACP executable and its parent directories must not be links.'
    }
    $entry = if ($entry -is [IO.FileInfo]) { $entry.Directory } else { $entry.Parent }
}
$sha256 = (Get-FileHash -LiteralPath $adapter.FullName -Algorithm SHA256).Hash.ToLowerInvariant()
if ($AdapterSha256 -and (($AdapterSha256 -notmatch '^[a-fA-F0-9]{64}$') -or ($AdapterSha256 -ne $sha256))) {
    throw 'The ACP executable does not match the supplied SHA-256.'
}
$missing = @('git.exe', 'cargo.exe', 'rustup.exe' | Where-Object {
    -not (Get-Command -Name $_ -CommandType Application -ErrorAction SilentlyContinue)
})
$metadataVersion = [string]$adapter.VersionInfo.FileVersion
$metadataVersion = $metadataVersion -replace '[\x00-\x1f\x7f]', ' '
if ($metadataVersion.Length -gt 100) { $metadataVersion = $metadataVersion.Substring(0, 100) }
if (-not $RunLiveAcp) {
    # Prepare is metadata only: no command (including adapter --version), probe,
    # profile, test repository, dependency download, or provider request.
    [ordered]@{
        mode = 'prepare-only'
        osVersion = [Environment]::OSVersion.Version.ToString()
        adapterSha256 = $sha256
        adapterFileVersion = $metadataVersion
        missingTools = $missing
        liveValidation = 'NOT RUN'
    } | ConvertTo-Json -Compress
    return
}
if ($missing.Count -gt 0) { throw 'Required installed tools are missing; run prepare-only.' }
try {
    # The Rust fixture revalidates the exact array of strings.
    if ($AdapterArgsJson.Trim() -notmatch '^\[.*\]$') { throw 'invalid arguments' }
    $null = ConvertFrom-Json -InputObject $AdapterArgsJson
} catch {
    throw 'ACP arguments must be a JSON array of strings, without credentials.'
}

$root = Split-Path -Parent $PSScriptRoot
$scratch = Join-Path ([IO.Path]::GetTempPath()) ('va-' + [Guid]::NewGuid().ToString('N').Substring(0, 8))
$names = @(
    'VELA_HOME', 'VELA_NATIVE_HELPER', 'CARGO_TARGET_DIR', 'VELA_WINDOWS_ACP_SCRATCH',
    'VELA_WINDOWS_ACP_ADAPTER', 'VELA_WINDOWS_ACP_ADAPTER_ARGS', 'VELA_WINDOWS_ACP_ADAPTER_SHA256',
    'VELA_WINDOWS_ACP_ISOLATED', 'VELA_WINDOWS_ACP_LIVE_AUTHORIZED',
    'GIT_CONFIG_GLOBAL', 'GIT_CONFIG_NOSYSTEM', 'GIT_TEMPLATE_DIR', 'GIT_ALLOW_PROTOCOL'
) + @(Get-ChildItem Env:GIT_* | ForEach-Object { $_.Name })
$previous = @{}
$names = @($names | Select-Object -Unique)
foreach ($name in $names) { $previous[$name] = [Environment]::GetEnvironmentVariable($name, 'Process') }
New-Item -ItemType Directory -Path $scratch | Out-Null
Push-Location $root
try {
    foreach ($name in ($names | Where-Object { $_ -like 'GIT_*' })) {
        [Environment]::SetEnvironmentVariable($name, $null, 'Process')
    }
    $env:GIT_CONFIG_NOSYSTEM = '1'
    $env:GIT_CONFIG_GLOBAL = Join-Path $scratch 'gitconfig'
    $env:GIT_TEMPLATE_DIR = Join-Path $scratch 'git-template'
    $env:GIT_ALLOW_PROTOCOL = 'file'
    New-Item -ItemType File -Path $env:GIT_CONFIG_GLOBAL | Out-Null
    New-Item -ItemType Directory -Path $env:GIT_TEMPLATE_DIR | Out-Null
    $env:VELA_HOME = Join-Path $scratch 'h'
    $env:CARGO_TARGET_DIR = Join-Path $scratch 'target'
    $env:VELA_WINDOWS_ACP_SCRATCH = $scratch
    $env:VELA_WINDOWS_ACP_ADAPTER = $adapter.FullName
    $env:VELA_WINDOWS_ACP_ADAPTER_ARGS = $AdapterArgsJson
    $env:VELA_WINDOWS_ACP_ADAPTER_SHA256 = $sha256
    $env:VELA_WINDOWS_ACP_ISOLATED = '1'
    $env:VELA_WINDOWS_ACP_LIVE_AUTHORIZED = '1'
    # Respect a pinned RUSTUP_TOOLCHAIN (CI) instead of forcing the
    # floating nightly channel; locally keep the old nightly default.
    if (-not $env:RUSTUP_TOOLCHAIN) { $env:RUSTUP_TOOLCHAIN = 'nightly' }
    & cargo.exe build --offline --locked --release -p vela-native
    if ($LASTEXITCODE -ne 0) { throw 'The offline build of the Windows helper failed.' }
    $env:VELA_NATIVE_HELPER = Join-Path $env:CARGO_TARGET_DIR 'release\vela-native.exe'
    if (-not (Test-Path -LiteralPath $env:VELA_NATIVE_HELPER -PathType Leaf)) {
        throw 'The newly built Windows helper was not found.'
    }
    $output = & cargo.exe test --offline --locked --release -p vela-core --test windows_live_acp_acceptance live_acp_preserves_approval_and_local_worktree_boundaries -- --ignored --exact --nocapture --test-threads=1
    $code = $LASTEXITCODE
    $output | Write-Output
    if ($code -ne 0 -or -not ($output -match 'test result: ok\. 1 passed; 0 failed')) {
        throw 'Live ACP did not pass the isolated test.'
    }
    # libtest may prefix the first record with "test <name> ...".
    if (@($output | Where-Object { $_ -match 'PASS ACP: ' }).Count -ne 4) {
        throw 'Live ACP did not emit all four acceptance records.'
    }
} finally {
    Pop-Location
    foreach ($name in $names) { [Environment]::SetEnvironmentVariable($name, $previous[$name], 'Process') }
    Remove-Item -LiteralPath $scratch -Force -Recurse
}
