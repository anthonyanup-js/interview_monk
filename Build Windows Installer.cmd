@echo off
setlocal
cd /d "%~dp0"
echo Building Interview Monk for Windows x64...
where cargo >nul 2>nul
if errorlevel 1 (
  echo Rust is required on the build PC only. To run the app, open Interview-Monk-Windows-x64.exe.
  goto failed
)
where npm >nul 2>nul
if errorlevel 1 (
  echo Install Node.js and npm on the build PC first.
  goto failed
)
if not exist "node_modules\.bin\tauri.cmd" (
  call npm ci
  if errorlevel 1 goto failed
)
call npm run package:oneclick
if errorlevel 1 goto failed
if not exist "artifacts\Interview-Monk-Windows-x64.exe" goto failed
echo.
echo Ready to share: "%~dp0artifacts\Interview-Monk-Windows-x64.exe"
if /i not "%~1"=="--no-pause" pause
exit /b 0
:failed
echo One-click build failed. See the messages above.
if /i not "%~1"=="--no-pause" pause
exit /b 1
