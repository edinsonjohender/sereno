@echo off
rem Shows a file beside the terminal it is run in: view FILE [LINE]
if "%~1"=="" (echo usage: view FILE [LINE] & exit /b 1)
if not exist "%~f1" (echo view: no such file: %~1 & exit /b 1)
set "target=%~f1"
if not "%~2"=="" set "target=%~f1:%~2"
<nul set /p "=]7770;read;%target%"
