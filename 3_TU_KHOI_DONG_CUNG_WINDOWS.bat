@echo off
chcp 65001 >nul
title Cai Dat Tu Khoi Dong Cung Windows - Rust PC Hub
cd /d "%~dp0"

set "STARTUP_LNK=%APPDATA%\Microsoft\Windows\Start Menu\Programs\Startup\Rust_PC_Hub_Server.lnk"
set "TARGET_EXE=%~dp0dist\LabRemoteServer.exe"

echo ====================================================================
echo   TU DONG KHOI DONG MAY CHU RUST PC HUB CUNG WINDOWS 10/11
echo ====================================================================
echo   1. BAT tu khoi dong ngam cung Windows (Khuyen dung)
echo   2. TAT tu khoi dong cung Windows
echo ====================================================================
set /p choice="Nhap lua chon cua ban (1 hoac 2): "

if "%choice%"=="2" (
    if exist "%STARTUP_LNK%" del /f /q "%STARTUP_LNK%"
    echo.
    echo [OK] Da TAT tu khoi dong cung Windows.
    pause
    exit /b 0
)

powershell -NoProfile -Command "$ws = New-Object -ComObject WScript.Shell; $s = $ws.CreateShortcut('%STARTUP_LNK%'); $s.TargetPath = '%TARGET_EXE%'; $s.Arguments = '--headless --tunnel'; $s.WorkingDirectory = '%~dp0dist'; $s.WindowStyle = 7; $s.Save()"
echo.
echo [OK] Da BAT tu khoi dong ngam cung Windows!
pause
