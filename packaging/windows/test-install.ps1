<#
.SYNOPSIS
  Test the Windows zip: install it, open ish through the shortcut, uninstall it. For CI.

.DESCRIPTION
  Uses the real Start menu, PATH and install folder of the current user, so it refuses to
  run where ish is already installed.

.EXAMPLE
  powershell -ExecutionPolicy Bypass -File packaging\windows\test-install.ps1 (Get-Item dist\windows\*.zip)
#>
param([Parameter(Mandatory)][string]$Zip)
$ErrorActionPreference = "Stop"

function Assert($Condition, [string]$What) {
  if (-not $Condition) { throw "FAILED: $What" }
  Write-Host "ok: $What"
}
function Get-RawUserPath {
  $key = [Microsoft.Win32.Registry]::CurrentUser.OpenSubKey("Environment")
  try { [string]$key.GetValue("Path", "", "DoNotExpandEnvironmentNames") } finally { $key.Close() }
}

$dir = Join-Path $env:LOCALAPPDATA "Programs\ish"
$exe = Join-Path $dir "ish.exe"
$lnk = Join-Path ([Environment]::GetFolderPath("Programs")) "ish.lnk"
if ((Test-Path $dir) -or (Test-Path $lnk)) { throw "ish is already installed here; not touching it" }

$tmp = Join-Path ([IO.Path]::GetTempPath()) "ish test $PID"   # with spaces on purpose
Expand-Archive -Path $Zip -DestinationPath $tmp
$package = (Get-ChildItem $tmp -Directory)[0].FullName
$pathBefore = Get-RawUserPath

# Twice: the second run is an upgrade.
foreach ($run in "install", "install again") {
  "" | & "$package\install.cmd" | Out-Host
  Assert ($LASTEXITCODE -eq 0) $run
}
Assert (Test-Path $exe) "ish.exe is installed"
Assert (@((Get-RawUserPath) -split ";" | Where-Object { $_ -eq $dir }).Count -eq 1) "PATH has the folder once"

$link = (New-Object -ComObject WScript.Shell).CreateShortcut($lnk)
Assert ($link.TargetPath -eq $exe) "the shortcut points at ish.exe"
Assert ($link.WorkingDirectory -eq $env:USERPROFILE) "the shortcut starts in the home folder"
Assert ($link.IconLocation -eq "$exe,0") "the shortcut uses the icon in ish.exe"

Add-Type -Namespace Win32 -Name Shell -MemberDefinition @'
[DllImport("shell32.dll", CharSet = CharSet.Unicode)]
public static extern uint ExtractIconExW(string file, int index, IntPtr[] large, IntPtr[] small, uint count);
'@
Assert ([Win32.Shell]::ExtractIconExW($exe, -1, $null, $null, 0) -eq 1) "ish.exe has one icon"
$large = New-Object IntPtr[] 1
[void][Win32.Shell]::ExtractIconExW($exe, 0, $large, $null, 1)
Assert ($large[0] -ne [IntPtr]::Zero) "Windows can load the icon"
Add-Type -AssemblyName System.Drawing
$bitmap = [Drawing.Icon]::FromHandle($large[0]).ToBitmap()
# The left arm of the prompt sign is blue (#4C9BFF), the area above it nearly black.
$sign = $bitmap.GetPixel([int]($bitmap.Width * 0.40), [int]($bitmap.Height * 0.50))
$back = $bitmap.GetPixel([int]($bitmap.Width * 0.50), [int]($bitmap.Height * 0.15))
Assert ($sign.B -gt 200 -and $sign.R -lt 130 -and $back.B -lt 60) "the icon is the ish logo ($sign, $back)"

Start-Process $lnk
$ish = $null
for ($i = 0; $i -lt 20 -and -not $ish; $i++) {
  Start-Sleep -Milliseconds 500
  $ish = Get-Process -Name ish -ErrorAction SilentlyContinue | Where-Object { $_.Path -eq $exe }
}
Assert $ish "opening the shortcut starts ish"
Start-Sleep -Seconds 2
Assert (-not $ish.HasExited) "ish stays open, waiting for a command"

& powershell.exe -NoProfile -ExecutionPolicy Bypass -File "$dir\install.ps1" -Uninstall | Out-Host
Assert ($LASTEXITCODE -eq 1 -and (Test-Path $exe)) "uninstalling while ish is open is refused"
Stop-Process -InputObject $ish
$ish.WaitForExit()

& powershell.exe -NoProfile -ExecutionPolicy Bypass -File "$dir\install.ps1" -Uninstall | Out-Host
Assert ($LASTEXITCODE -eq 0) "uninstall"
Assert (-not (Test-Path $dir)) "the install folder is gone"
Assert (-not (Test-Path $lnk)) "the shortcut is gone"
Assert ((Get-RawUserPath).TrimEnd(";") -eq $pathBefore.TrimEnd(";")) "PATH is as it was"
Remove-Item -Recurse -Force $tmp
Write-Host "Windows installer: all checks passed"
