<#
.SYNOPSIS
  Build IntentShell for Windows and package it as a zip.

.DESCRIPTION
  Requires Rust (https://rustup.rs) with the MSVC toolchain (Visual Studio
  Build Tools) or the GNU toolchain. Writes
  dist\windows\ish-<version>-windows-<arch>.zip containing ish.exe, the
  installer (install.cmd, install.ps1), the licence and the README.

.EXAMPLE
  powershell -ExecutionPolicy Bypass -File .\build-windows.ps1
#>
param(
  [string]$Target = ""   # e.g. x86_64-pc-windows-msvc or aarch64-pc-windows-msvc; default: the host
)
$ErrorActionPreference = "Stop"
Set-Location $PSScriptRoot

$cargoArgs = @("build", "--release", "--locked")
if ($Target) { $cargoArgs += @("--target", $Target) }
cargo @cargoArgs
if ($LASTEXITCODE -ne 0) { throw "cargo build failed" }

$version = (Select-String -Path Cargo.toml -Pattern '^version\s*=\s*"([^"]+)"').Matches[0].Groups[1].Value
$arch = if ($Target) { ($Target -split "-")[0] } else { $env:PROCESSOR_ARCHITECTURE.ToLower() -replace "amd64", "x86_64" -replace "arm64", "aarch64" }
$exeDir = if ($Target) { "target\$Target\release" } else { "target\release" }

$name = "ish-$version-windows-$arch"
$stage = Join-Path "dist\windows" $name
if (Test-Path $stage) { Remove-Item -Recurse -Force $stage }
New-Item -ItemType Directory -Force -Path $stage | Out-Null
Copy-Item "$exeDir\ish.exe" $stage
Copy-Item LICENSE, README.md, packaging\windows\install.cmd, packaging\windows\install.ps1 $stage

$zip = "dist\windows\$name.zip"
if (Test-Path $zip) { Remove-Item -Force $zip }
Compress-Archive -Path $stage -DestinationPath $zip
Write-Host "wrote $zip"
