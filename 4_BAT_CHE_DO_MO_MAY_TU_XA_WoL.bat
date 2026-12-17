@echo off
chcp 65001 >nul
title Kich Hoat Tinh Nang Bat May Tinh Tu Xa (Wake-on-LAN)
cd /d "%~dp0"

echo ====================================================================
echo   CAU HINH CARD MANG WINDOWS CHO PHEP BAT NGUON TU XA (WAKE-ON-LAN)
echo ====================================================================
echo Luu y: De bat may khi da tat han nguon:
echo  1. May tinh can cam day mang LAN (Ethernet) va bat Wake-on-LAN trong BIOS.
echo  2. Chay file nay bang quyen Administrator (Chuot phai -> Run as administrator).
echo.

powershell -NoProfile -Command "Get-NetAdapter | Where-Object { $_.Status -eq 'Up' } | Select-Object Name, InterfaceDescription, MacAddress | Format-Table -AutoSize"

powershell -NoProfile -Command ^
  "$isAdmin = ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator); ^
   if (-not $isAdmin) { Write-Host '[!] Ban chua chay bang quyen Administrator. Hay click chuot phai vao file nay -> chon Run as administrator!' -ForegroundColor Yellow; exit 0 }; ^
   Get-NetAdapter | Where-Object { $_.PhysicalMediaType -match '802.3' } | ForEach-Object { ^
     Enable-NetAdapterPowerManagement -Name $_.Name -WakeOnMagicPacket -ErrorAction SilentlyContinue; ^
     Set-NetAdapterAdvancedProperty -Name $_.Name -RegistryKeyword '*WakeOnMagicPacket' -RegistryValue 1 -ErrorAction SilentlyContinue; ^
     Write-Host ('[OK] Da bat Wake-on-LAN cho card mang: ' + $_.Name + ' (MAC: ' + $_.MacAddress + ')') -ForegroundColor Green ^
   }; ^
   powercfg /hibernate on; ^
   reg add 'HKLM\SYSTEM\CurrentControlSet\Control\Session Manager\Power' /v HiberbootEnabled /t REG_DWORD /d 0 /f | Out-Null; ^
   Write-Host '[OK] Da tat Fast Startup cua Windows de card mang luon nhan tin hieu bat may sau khi Shutdown!' -ForegroundColor Green"

echo.
pause
