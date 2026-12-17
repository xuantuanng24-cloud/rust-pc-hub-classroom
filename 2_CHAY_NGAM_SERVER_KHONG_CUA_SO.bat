@echo off
title Rust PC Hub - Chay Ngam Server (Khong Cua So)
taskkill /F /IM LabRemoteServer.exe >nul 2>&1
taskkill /F /IM cloudflared.exe >nul 2>&1
cd /d "%~dp0dist"
start "" "LabRemoteServer.exe" --headless --tunnel
echo [OK] May chu Rust PC Hub dang chay ngam va mo ket noi 4G/5G cho S25 Ultra.
timeout /t 3 >nul
