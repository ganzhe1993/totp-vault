@echo off
rem TOTP Vault launcher entry point: double-click this file.
rem Keep this file pure ASCII: cmd.exe misreads UTF-8 .cmd files (it drifts line by line).
rem The logic and the Chinese messages live in windows-launch.ps1 next to this file.
setlocal
title TOTP Vault
powershell.exe -NoProfile -ExecutionPolicy Bypass -File "%~dp0windows-launch.ps1" %*
set "CODE=%ERRORLEVEL%"
if not "%CODE%"=="0" goto :failed
exit /b 0

:failed
rem Double-click closes this console at once; pause so the error stays readable (not in a terminal).
echo "%CMDCMDLINE%"| findstr /I /C:"/c" >nul 2>&1
if not errorlevel 1 pause
exit /b %CODE%
