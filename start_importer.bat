@echo off
setlocal
cd /d "%~dp0"
where pyw >nul 2>nul
if %ERRORLEVEL%==0 (
    start "" pyw -3.13 "%~dp0launcher\body_launcher.py" %*
) else (
    start "" py -3.13 "%~dp0launcher\body_launcher.py" %*
)
