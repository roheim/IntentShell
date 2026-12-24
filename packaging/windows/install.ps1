<#
.SYNOPSIS
  Install ish for the current user, with a Start menu shortcut.

.DESCRIPTION
  Run it from the unpacked Windows zip (or double-click install.cmd). It needs no
  administrator rights. It copies ish.exe to %LOCALAPPDATA%\Programs\ish, adds an "ish"
  shortcut with the ish icon to the Start menu, and adds the folder to your PATH.
  Run a newer version's installer to upgrade.

.EXAMPLE
  powershell -ExecutionPolicy Bypass -File .\install.ps1

.EXAMPLE
  powershell -ExecutionPolicy Bypass -File "$env:LOCALAPPDATA\Programs\ish\install.ps1" -Uninstall
  Removes ish.exe, the shortcut and the PATH entry. Keeps ~\.intentshell (history, snapshots).
#>
param(
  [string]$InstallDir = (Join-Path $env:LOCALAPPDATA "Programs\ish"),
  [switch]$NoPath,      # leave PATH alone
  [switch]$Uninstall
)
$ErrorActionPreference = "Stop"

$files = "ish.exe", "LICENSE", "README.md", "install.ps1"
$InstallDir = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($InstallDir).TrimEnd("\")
$exe = Join-Path $InstallDir "ish.exe"
$shortcut = Join-Path ([Environment]::GetFolderPath("Programs")) "ish.lnk"

# Adds InstallDir to the user's PATH, or removes it. Goes through the registry because
# [Environment]::GetEnvironmentVariable would expand the %VARIABLES% in the other entries.
function Update-UserPath([bool]$Add) {
  $key = [Microsoft.Win32.Registry]::CurrentUser.CreateSubKey("Environment")
  try {
    $old = [string]$key.GetValue("Path", "", "DoNotExpandEnvironmentNames")
    $entries = @($old -split ";" | Where-Object { $_ -and $_.TrimEnd("\") -ne $InstallDir })
    if ($Add) { $entries += $InstallDir }
    $new = $entries -join ";"
    if ($new -eq $old) { return }
    $key.SetValue("Path", $new, "ExpandString")
  } finally { $key.Close() }
  # Changing any variable this way tells running programs to read the environment again.
  [Environment]::SetEnvironmentVariable("ISH_INSTALL_REFRESH", "1", "User")
  [Environment]::SetEnvironmentVariable("ISH_INSTALL_REFRESH", $null, "User")
}

# Windows cannot replace or delete a running program.
function Assert-NotRunning {
  $running = @(Get-Process -Name ish -ErrorAction SilentlyContinue | Where-Object { $_.Path -eq $exe })
  if ($running) { throw "ish is running. Close its windows and try again." }
}

try {
  Assert-NotRunning
  if ($Uninstall) {
    if (Test-Path -LiteralPath $shortcut) { Remove-Item -LiteralPath $shortcut }
    Update-UserPath $false
    foreach ($f in $files) {
      $path = Join-Path $InstallDir $f
      if (Test-Path -LiteralPath $path) { Remove-Item -LiteralPath $path }
    }
    if ((Test-Path -LiteralPath $InstallDir) -and -not (Get-ChildItem -LiteralPath $InstallDir -Force)) {
      Remove-Item -LiteralPath $InstallDir
    }
    Write-Host "Removed ish. Your history and snapshots in ~\.intentshell are still there."
    exit 0
  }

  foreach ($f in $files) {
    if (-not (Test-Path -LiteralPath (Join-Path $PSScriptRoot $f))) {
      throw "$f is not next to install.ps1. Unpack the whole zip first, then run the installer from there."
    }
  }
  New-Item -ItemType Directory -Force -Path $InstallDir | Out-Null
  if ($PSScriptRoot.TrimEnd("\") -ne $InstallDir) {
    foreach ($f in $files) { Copy-Item -LiteralPath (Join-Path $PSScriptRoot $f) -Destination $InstallDir -Force }
  }

  $link = (New-Object -ComObject WScript.Shell).CreateShortcut($shortcut)
  $link.TargetPath = $exe
  $link.WorkingDirectory = $env:USERPROFILE
  $link.IconLocation = "$exe,0"
  $link.Description = "IntentShell (ish)"
  $link.Save()

  if (-not $NoPath) { Update-UserPath $true }
  Write-Host "Installed ish in $InstallDir"
  Write-Host "Open it from the Start menu (ish), or type ish in a new terminal window."
} catch {
  Write-Host "install.ps1: $($_.Exception.Message)" -ForegroundColor Red
  exit 1
}
