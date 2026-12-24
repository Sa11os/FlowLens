@echo off
setlocal
cd /d "%~dp0" || exit /b 1
title FlowLens - Development
where cargo.exe >nul 2>&1
if errorlevel 1 (
    echo Rust and Cargo are required. See README.md.
    pause
    exit /b 1
)
if /i "%~1"=="--smoke" goto smoke
if /i "%~1"=="--probe" goto probe
if /i "%~1"=="--cycle" goto cycle
if /i "%~1"=="--soak" goto soak
if /i "%~1"=="--stop-background" goto stop
echo FlowLens connects to the installed service when available.
echo The development collector keeps running after you close the window.
echo Use Settings to stop it, or run start.bat --stop-background.
cargo run --locked -- --dev
if errorlevel 1 (
    echo FlowLens stopped with an error. See the details above.
    pause
    exit /b 1
)
exit /b 0

:smoke
cargo run --locked -- --smoke
exit /b %errorlevel%

:probe
cargo run --locked -- --probe
exit /b %errorlevel%

:cycle
cargo run --locked -- --cycle
exit /b %errorlevel%

:soak
cargo run --locked -- --soak
exit /b %errorlevel%

:stop
if exist "target\debug\flowlens.exe" (
    "target\debug\flowlens.exe" --stop-background
) else (
    cargo run --locked -- --stop-background
)
exit /b %errorlevel%
