@echo off
setlocal
cd /d "%~dp0"
title Network Tunnel - EXE Builder

echo.
echo  ==========================================
echo       NETWORK TUNNEL - WINDOWS BUILDER
echo  ==========================================
echo.

where node >nul 2>nul
if errorlevel 1 (
    echo [ERROR] Node.js is not installed or not on PATH.
    echo Install Node.js 24 or later from https://nodejs.org/
    pause
    exit /b 1
)

node -e "process.exit(Number(process.versions.node.split('.')[0]) >= 24 ? 0 : 1)"
if errorlevel 1 (
    echo [ERROR] GreenTunnel 3 requires Node.js 24 or later to build this app.
    echo Please update Node.js from https://nodejs.org/ and run this builder again.
    pause
    exit /b 1
)

echo [1/3] Installing project dependencies...
call npm ci
if errorlevel 1 (
    echo [ERROR] Dependency installation failed.
    pause
    exit /b 1
)

echo.
echo [2/3] Building Windows executables...
call npm run dist
if errorlevel 1 (
    echo [ERROR] Build failed. Read the error above.
    pause
    exit /b 1
)

echo.
echo Build complete. Open the release folder:
echo   %~dp0release\
echo.
echo IMPORTANT: If you previously installed Network Tunnel,
echo uninstall the old version before installing the new Setup EXE.
pause
