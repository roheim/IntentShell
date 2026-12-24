@echo off
rem Double-click to install ish for the current user. Options go to install.ps1.
powershell.exe -NoProfile -ExecutionPolicy Bypass -File "%~dp0install.ps1" %*
set "status=%ERRORLEVEL%"
echo.
pause
exit /b %status%
