@echo off
setlocal EnableExtensions

set "SCRIPT_DIR=%~dp0"
set "REPO_ROOT=%SCRIPT_DIR%.."
pushd "%REPO_ROOT%" >nul 2>&1
if errorlevel 1 (
    echo Could not enter repository directory: %REPO_ROOT%
    exit /b 1
)
set "REPO_ROOT=%CD%"

if not defined WDROP_MSVC_CACHE set "WDROP_MSVC_CACHE=17.14"
if not defined WDROP_MSVC_TOOLSET set "WDROP_MSVC_TOOLSET=14.44.35207"
if not defined WDROP_WINDOWS_SDK_VERSION set "WDROP_WINDOWS_SDK_VERSION=10.0.26100.0"

set "MSVC_ROOT=%LOCALAPPDATA%\PetitPlanetTool\Cache\msvc\%WDROP_MSVC_CACHE%\VC\Tools\MSVC\%WDROP_MSVC_TOOLSET%"
set "SDK_ROOT=C:\Progra~2\Windows Kits\10"
set "MSVC_BIN=%MSVC_ROOT%\bin\Hostx64\x64"
set "SDK_BIN=%SDK_ROOT%\bin\%WDROP_WINDOWS_SDK_VERSION%\x64"
set "EXTRA_LIB=%REPO_ROOT%\target\wdrop-check-sdk\c\um\x64"

if not exist "%MSVC_BIN%\cl.exe" (
    echo MSVC compiler not found: %MSVC_BIN%\cl.exe
    set "EXIT_CODE=1"
    goto :finish
)
if not exist "%SDK_BIN%\rc.exe" (
    echo Windows SDK tool not found: %SDK_BIN%\rc.exe
    set "EXIT_CODE=1"
    goto :finish
)
if not exist "%EXTRA_LIB%" (
    echo Supplemental SDK library directory not found: %EXTRA_LIB%
    set "EXIT_CODE=1"
    goto :finish
)

set "PATH=%MSVC_BIN%;%SDK_BIN%;%PATH%"
set "LIB=%MSVC_ROOT%\lib\x64;%SDK_ROOT%\Lib\%WDROP_WINDOWS_SDK_VERSION%\um\x64;%SDK_ROOT%\Lib\%WDROP_WINDOWS_SDK_VERSION%\ucrt\x64;%EXTRA_LIB%"
set "INCLUDE=%MSVC_ROOT%\include;%SDK_ROOT%\Include\%WDROP_WINDOWS_SDK_VERSION%\ucrt;%SDK_ROOT%\Include\%WDROP_WINDOWS_SDK_VERSION%\shared;%SDK_ROOT%\Include\%WDROP_WINDOWS_SDK_VERSION%\um;%SDK_ROOT%\Include\%WDROP_WINDOWS_SDK_VERSION%\winrt"

echo Building the Windows desktop application...
cargo build --locked -p wdrop %*
if errorlevel 1 (
    echo Build failed.
    set "EXIT_CODE=1"
) else (
    echo Build completed: %REPO_ROOT%\target\debug\wdrop.exe
    set "EXIT_CODE=0"
)

:finish
popd >nul 2>&1
endlocal & exit /b %EXIT_CODE%
