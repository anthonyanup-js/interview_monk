@echo off
cd /d "%~dp0"
where npm >nul 2>nul
if errorlevel 1 (
  echo Node.js and npm are required to build the installer.
  pause
  exit /b 1
)
if not exist node_modules\.bin\tauri.cmd (
  call npm ci
  if errorlevel 1 goto failed
)
call npm run package:windows
if errorlevel 1 goto failed
echo.
echo Installer build finished. See src-tauri\target\release\bundle\nsis
pause
exit /b 0
:failed
echo.
echo Installer build failed. See the messages above.
pause
exit /b 1
