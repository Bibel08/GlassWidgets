@echo off
cd /d "%~dp0"
set "PATH=%USERPROFILE%\.cargo\bin;%LOCALAPPDATA%\Microsoft\WinGet\Packages\BrechtSanders.WinLibs.POSIX.UCRT_Microsoft.Winget.Source_8wekyb3d8bbwe\mingw64\bin;%PATH%"

echo [1/3] Arret de GlassWidgets...
taskkill /F /IM GlassWidgets.exe >nul 2>&1
timeout /t 1 /nobreak >nul

echo [2/3] Compilation release...
cargo build --release
if errorlevel 1 (
    echo ERREUR DE COMPILATION !
    pause
    exit /b 1
)

echo [3/3] Mise a jour et relance...
copy /Y "target\release\GlassWidgets.exe" "GlassWidgets.exe" >nul
if errorlevel 1 (
    echo ERREUR : impossible d'ecraser GlassWidgets.exe ^(encore ouvert ?^)
    pause
    exit /b 1
)
start "" "GlassWidgets.exe"
echo OK !
