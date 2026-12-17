@echo off
setlocal
"%~dp0bin\windows-x86_64\codex-wf.exe" install %*
if errorlevel 1 exit /b %errorlevel%
"%~dp0bin\windows-x86_64\codex-wf.exe" doctor
exit /b %errorlevel%
