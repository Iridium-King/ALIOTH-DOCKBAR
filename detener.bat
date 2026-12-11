@echo off
setlocal
if exist "%~dp0AliothDockbar.exe" (
    "%~dp0AliothDockbar.exe" --stop
    goto resultado
)
set "PY_EXE="
for %%D in (
    "%~dp0runtime"
    "%~dp0python"
    "%LOCALAPPDATA%\Programs\Python\Python315"
    "%LOCALAPPDATA%\Programs\Python\Python314"
    "%LOCALAPPDATA%\Programs\Python\Python313"
    "%LOCALAPPDATA%\Programs\Python\Python312"
    "%LOCALAPPDATA%\Programs\Python\Python311"
    "C:\Program Files\Python315"
    "C:\Program Files\Python314"
    "C:\Program Files\Python313"
    "C:\Program Files\Python312"
) do (
    if not defined PY_EXE (
        if exist "%%~D\python.exe" if exist "%%~D\Lib\encodings\__init__.py" set "PY_EXE=%%~D\python.exe"
    )
)
if not defined PY_EXE if exist "%LOCALAPPDATA%\Programs\Python\Launcher\py.exe" set "PY_EXE=%LOCALAPPDATA%\Programs\Python\Launcher\py.exe"
if not defined PY_EXE set "PY_EXE=py"
"%PY_EXE%" "%~dp0main.py" --stop
:resultado
if errorlevel 1 (
    echo No se pudo solicitar el cierre de esta copia.
    exit /b 1
)
echo Cierre solicitado a esta copia.
