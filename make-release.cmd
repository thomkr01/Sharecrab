@echo off
rem Builds Sharecrab-Setup.exe and its SHA-256 fingerprint file for a GitHub release.
rem The repository installed copies get updates from is Cargo.toml's (thomkr01/Sharecrab);
rem another one can be given:  make-release someone/sharecrab
setlocal
cd /d "%~dp0"
if not "%~1"=="" set SHARECRAB_REPO=%~1
echo Building Sharecrab ...
cargo build --release || exit /b 1
if not exist dist mkdir dist
copy /y target\release\sharecrab.exe dist\Sharecrab-Setup.exe >nul || exit /b 1
powershell -NoProfile -Command "$h = (Get-FileHash 'dist\Sharecrab-Setup.exe' -Algorithm SHA256).Hash; $h | Out-File -Encoding ascii 'dist\Sharecrab-Setup.exe.sha256'; Write-Host ''; Write-Host ('SHA-256: ' + $h)"
echo.
echo Done. Attach these two files to the release on GitHub (and paste the SHA-256 line in its notes):
echo   %~dp0dist\Sharecrab-Setup.exe
echo   %~dp0dist\Sharecrab-Setup.exe.sha256
