@echo off
title Rust PC Hub - Quan Ly Phong May Win 10 & Dieu Khien Android S25 Ultra
taskkill /F /IM LabRemoteServer.exe >nul 2>&1
taskkill /F /IM cloudflared.exe >nul 2>&1
cd /d "%~dp0dist"
start "" "LabRemoteServer.exe" --tunnel
