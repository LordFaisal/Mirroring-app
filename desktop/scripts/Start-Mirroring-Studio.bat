@echo off
setlocal
cd /d "%~dp0"

echo ========================================================
echo   Mirroring Studio — Native Resolution ^& 60-144 FPS
echo ========================================================

REM Check if adb is already in PATH or local platform-tools
where adb >nul 2>nul
if %ERRORLEVEL% NEQ 0 (
    if exist "%LOCALAPPDATA%\Android\Sdk\platform-tools\adb.exe" (
        set "PATH=%LOCALAPPDATA%\Android\Sdk\platform-tools;%PATH%"
    ) else if exist "%~dp0platform-tools\adb.exe" (
        set "PATH=%~dp0platform-tools;%PATH%"
    ) else (
        echo [Setup] Downloading official Android ADB Platform-Tools...
        powershell -NoProfile -ExecutionPolicy Bypass -Command ^
          "Invoke-WebRequest -Uri 'https://dl.google.com/android/repository/platform-tools-latest-windows.zip' -OutFile 'pt.zip'; Expand-Archive -Path 'pt.zip' -DestinationPath '.' -Force; Remove-Item 'pt.zip'"
        if exist "%~dp0platform-tools\adb.exe" (
            set "PATH=%~dp0platform-tools;%PATH%"
        )
    )
)

echo Starting local Mirroring Studio engine on http://127.0.0.1:8787 ...
start "" powershell -NoProfile -WindowStyle Hidden -Command "Start-Sleep -Milliseconds 900; Start-Process 'http://127.0.0.1:8787'"
"%~dp0mirroring-desktop.exe"
pause
