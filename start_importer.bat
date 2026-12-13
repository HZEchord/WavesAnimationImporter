@echo off
setlocal
cd /d "%~dp0"
if exist "%~dp0dist\WavesAnimationImporter\WavesAnimationImporter.exe" (
    start "" "%~dp0dist\WavesAnimationImporter\WavesAnimationImporter.exe" %*
    exit /b 0
)
if exist "%~dp0target\release\WavesAnimationImporter.exe" (
    start "" "%~dp0target\release\WavesAnimationImporter.exe" %*
    exit /b 0
)
echo WavesAnimationImporter.exe not found. Run tools\package_release.ps1 or cargo build --release first.
pause
exit /b 1
