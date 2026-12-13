@echo off
title KB.Setup
powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0app\setup.ps1"
echo.
pause
