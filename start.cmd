@echo off
setlocal
cd /d "%~dp0" || exit /b 1
title OpenAI Local Gateway - 127.0.0.1:18341
powershell.exe -NoProfile -File "%~dp0service.ps1" start
if errorlevel 1 (
  pause
  exit /b 1
)
