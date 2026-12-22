@echo off
chcp 65001 >nul
title Bien dich Android APK (RustPCHub.apk) & Tu dong tang phien ban
setlocal enabledelayedexpansion

for /d %%D in ("C:\Program Files\Microsoft\jdk-17*") do set "JAVA_HOME=%%D"
set "ANDROID_HOME=%LOCALAPPDATA%\Android\Sdk"
set "ANDROID_SDK_ROOT=%ANDROID_HOME%"
set "GRADLE_HOME=%LOCALAPPDATA%\Gradle\gradle-8.10.2"
set "PATH=%JAVA_HOME%\bin;%GRADLE_HOME%\bin;%PATH%"

cd /d "%~dp0"

REM Auto-increment versionCode in dist\apk_version.json
set "VER_FILE=%~dp0dist\apk_version.json"
set "VCODE=1"
if exist "%VER_FILE%" (
    for /f %%V in ('powershell -NoProfile -Command "(Get-Content '%VER_FILE%' | ConvertFrom-Json).versionCode + 1"') do set "VCODE=%%V"
)
set "VNAME=1.0.%VCODE%"

echo ====================================================================
echo   BIEN DICH RUST PC HUB ANDROID APK (v%VNAME% - Build %VCODE%)
echo ====================================================================

cd /d "%~dp0android_app"
call gradle assembleRelease -PAPP_VERSION_CODE=%VCODE% -PAPP_VERSION_NAME=%VNAME%
if errorlevel 1 (
    echo [LOI] Bien dich APK that bai!
    pause
    exit /b 1
)

if not exist "%~dp0dist" mkdir "%~dp0dist"
copy /Y "app\build\outputs\apk\release\app-release.apk" "%~dp0dist\RustPCHub.apk" >nul

powershell -NoProfile -Command "@{ versionCode = %VCODE%; versionName = '%VNAME%'; notes = 'Cap nhat tu dong tu may chu Windows 10 (v%VNAME%)' } | ConvertTo-Json | Set-Content -Path '%VER_FILE%' -Encoding UTF8"

echo.
echo [OK] Da tao xong dist\RustPCHub.apk (v%VNAME%)!
echo Dien thoai Samsung S25 Ultra se tu dong nhan ban cap nhat nay khi mo App!
pause
