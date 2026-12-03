@echo off
rem Brings back the Windows taskbar if Tessera left it hidden.
rem 1. Runs "tessera.exe --restore-explorer", which also restores the
rem    original auto-hide setting saved in %APPDATA%\Tessera\state.toml.
rem 2. If that fails, offers to restart Windows Explorer, which always shows
rem    the taskbar again (but closes open File Explorer windows).
setlocal

set "EXE="
for %%P in ("%~dp0tessera.exe" "%~dp0target\release\tessera.exe" "%~dp0target\debug\tessera.exe") do (
    if not defined EXE if exist "%%~P" set "EXE=%%~P"
)

if not defined EXE (
    echo tessera.exe was not found next to this script.
    goto :offer_restart
)

echo Restoring the Windows taskbar with "%EXE%"...
"%EXE%" --restore-explorer
if errorlevel 1 (
    echo Tessera could not restore the taskbar.
    goto :offer_restart
)
echo Windows taskbar restored.
goto :end

:offer_restart
echo.
choice /M "Restart Windows Explorer now? This closes open File Explorer windows"
if errorlevel 2 goto :manual
taskkill /f /im explorer.exe >nul 2>&1
start "" explorer.exe
echo Explorer restarted. The taskbar should be back.
echo If it now hides by itself, turn off "Automatically hide the taskbar" in
echo Settings ^> Personalization ^> Taskbar ^> Taskbar behaviors.
goto :end

:manual
echo.
echo To restore it yourself: press Ctrl+Shift+Esc, choose "Run new task",
echo type explorer.exe and press Enter.

:end
echo.
pause
