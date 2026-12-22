[CmdletBinding()]
param(
    [switch]$UseWorkspaceRust,
    [switch]$Offline
)
$ErrorActionPreference = 'Stop'
$manifest = Join-Path $PSScriptRoot 'Cargo.toml'
$flags = @('--locked','--release','--manifest-path',$manifest)
if ($Offline) { $flags += '--offline' }
if ($UseWorkspaceRust) {
    $work = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '..\..\work'))
    $env:CARGO_HOME = Join-Path $work 'cargo'
    $env:RUSTUP_HOME = Join-Path $work 'rustup'
    $env:CARGO_TARGET_DIR = Join-Path $work 'target'
    $env:PATH = "$env:CARGO_HOME\bin;$env:PATH"
    if (-not (Test-Path -LiteralPath "$env:CARGO_HOME\bin\cargo.exe")) {
        throw 'Workspace Rust missing. Run without -UseWorkspaceRust to use Cargo on PATH.'
    }
}
if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) {
    throw 'Cargo missing. In the original workspace run .\build.ps1 -UseWorkspaceRust.'
}
cargo test @flags
if ($LASTEXITCODE -ne 0) { throw 'Tests failed.' }
cargo build @flags
if ($LASTEXITCODE -ne 0) { throw 'Release build failed.' }
$target = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path $PSScriptRoot 'target' }
Copy-Item -LiteralPath (Join-Path $target 'release\oxide.exe') -Destination (Join-Path $PSScriptRoot 'oxide.exe')
Get-Item -LiteralPath (Join-Path $PSScriptRoot 'oxide.exe')

