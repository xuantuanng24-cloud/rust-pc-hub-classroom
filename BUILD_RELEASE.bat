@echo off
title Bien dich Rust PC Hub (LabRemoteServer + LabAgent - Windows 10/11)
set "MINGW_BIN=%LOCALAPPDATA%\llvm-mingw\llvm-mingw-20261202-msvcrt-x86_64\bin"
set "PATH=%USERPROFILE%\.cargo\bin;%LOCALAPPDATA%\rust-dlltool;%PATH%"
set "CARGO_TARGET_X86_64_PC_WINDOWS_GNULLVM_LINKER=%MINGW_BIN%\x86_64-w64-mingw32-clang.exe"
set "CC_x86_64_pc_windows_gnullvm=%MINGW_BIN%\x86_64-w64-mingw32-clang.exe"
cd /d "%~dp0"
cargo build --release --target x86_64-pc-windows-gnullvm
if errorlevel 1 (
    echo [LOI] Bien dich that bai!
    pause
    exit /b 1
)
if not exist "dist" mkdir "dist"
copy /Y "target\x86_64-pc-windows-gnullvm\release\LabRemoteServer.exe" "dist\LabRemoteServer.exe" >nul
copy /Y "target\x86_64-pc-windows-gnullvm\release\LabAgent.exe" "dist\LabAgent.exe" >nul
echo [OK] Da bien dich va cap nhat xong dist\LabRemoteServer.exe & dist\LabAgent.exe!
pause
