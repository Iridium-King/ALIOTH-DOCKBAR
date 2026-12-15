@echo off
cd /d "%~dp0"
set "EXE=%~dp0rust\target\release\alioth-dock.exe"
if not exist "%EXE%" (
    echo No se encontro "%EXE%". Compila primero con cargo build --release.
    pause
    exit /b 1
)
start "" "%EXE%" --config "%~dp0config.json" --y-offset 320
exit
