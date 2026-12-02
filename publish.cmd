@echo off
rem Puts a new Sharecrab on GitHub in one go: builds Sharecrab-Setup.exe and its SHA-256, uploads
rem the code (git push), and makes the release with both files attached.
rem
rem   publish                              asks for the tag, test version or not, and a line of notes
rem   publish v0.1-beta5                   a test version (pre-release), asks for notes
rem   publish v0.2.0 release "New editor"  a full release with notes
rem
rem The release is made with GitHub CLI (gh); without it, it offers to install it, or opens
rem GitHub's new-release page with the tag filled in and the folder with the two files.
rem Set PUBLISH_DRY_RUN=1 to only show what it would do.
setlocal EnableExtensions
cd /d "%~dp0"

set "RUN="
if defined PUBLISH_DRY_RUN set "RUN=echo [would run]"

where git >nul 2>nul || (echo Git isn't installed: get it from https://git-scm.com and run this again. & exit /b 1)
if not exist ".git" (echo This folder isn't connected to GitHub yet ^(see RELEASING in the docs folder^). & exit /b 1)

rem The repository, from where the code is pushed (https://github.com/owner/name.git).
set "REPO="
for /f "delims=" %%u in ('git remote get-url origin 2^>nul') do set "REPO=%%u"
if not defined REPO (echo No GitHub address set for this folder ^(git remote add origin ...^). & exit /b 1)
set "REPO=%REPO:https://github.com/=%"
set "REPO=%REPO:.git=%"

set "TAG=%~1"
if "%TAG%"=="" set /p "TAG=Tag for this version (for example v0.1-beta5): "
if "%TAG%"=="" (echo No tag given; nothing was done. & exit /b 1)

set "KIND=%~2"
if "%KIND%"=="" set /p "KIND=Test version (pre-release)? [Y/n]: "
set "PRE=--prerelease"
set "PREQ=1"
if /i "%KIND%"=="n" (set "PRE=" & set "PREQ=0")
if /i "%KIND%"=="no" (set "PRE=" & set "PREQ=0")
if /i "%KIND%"=="release" (set "PRE=" & set "PREQ=0")

set "NOTES=%~3"
if "%NOTES%"=="" set /p "NOTES=What's new, in one line (Enter to skip): "

echo.
echo [1/4] Building Sharecrab-Setup.exe ...
if defined PUBLISH_DRY_RUN (
  echo [would run] make-release
) else (
  call make-release.cmd || exit /b 1
)
if not exist "dist\Sharecrab-Setup.exe.sha256" (echo The build left no fingerprint file. & exit /b 1)
set /p HASH=<"dist\Sharecrab-Setup.exe.sha256"

echo.
echo [2/4] Signing in to GitHub ...
rem GitHub CLI makes the release, and its sign-in is also used for uploading the code, so both
rem work with one browser sign-in (the first time only).
set "GH="
where gh >nul 2>nul && set "GH=gh"
if not defined GH if exist "%ProgramFiles%\GitHub CLI\gh.exe" set "GH=%ProgramFiles%\GitHub CLI\gh.exe"
if not defined GH (
  echo GitHub CLI isn't installed; it uploads and makes the release from here.
  choice /m "Install it now (winget, from GitHub)"
  if errorlevel 2 (echo Without it the code is uploaded with Git's own sign-in and the release page opens to finish by hand.) else (%RUN% winget install --id GitHub.cli -e --source winget --accept-source-agreements --accept-package-agreements)
)
if not defined GH if exist "%ProgramFiles%\GitHub CLI\gh.exe" set "GH=%ProgramFiles%\GitHub CLI\gh.exe"
if defined GH (
  "%GH%" auth status >nul 2>nul
  if errorlevel 1 (
    echo Sign in to GitHub once: a code is shown here, and a browser opens to enter it.
    %RUN% "%GH%" auth login --web --git-protocol https --hostname github.com
  )
  "%GH%" auth status >nul 2>nul && %RUN% "%GH%" auth setup-git --hostname github.com >nul 2>nul
  "%GH%" auth status >nul 2>nul || echo Not signed in to GitHub CLI; the release page will open to finish by hand.
) else (
  echo Signed in with Git's own sign-in ^(a window may ask^).
)

echo.
echo [3/4] Uploading the code to github.com/%REPO% ...
%RUN% git add -A || exit /b 1
git diff --cached --quiet
if errorlevel 1 (
  if "%NOTES%"=="" (%RUN% git commit -m "Sharecrab %TAG%" || exit /b 1) else (%RUN% git commit -m "Sharecrab %TAG%: %NOTES%" || exit /b 1)
) else (
  echo No code changes to upload.
)
rem Changes made on GitHub itself (an edited README...) come in first, or the push is refused.
%RUN% git pull --rebase --quiet || (echo Changes on GitHub clash with these; nothing was released. Run "git status" to see where. & exit /b 1)
%RUN% git push
if errorlevel 1 (
  echo.
  echo The upload didn't go through ^(Git's message above says why; usually the sign-in^).
  echo Nothing was released. Run publish again with the same tag: it carries on from here.
  exit /b 1
)

echo.
echo [4/4] Making release %TAG% ...
rem The changelog: your own commits since the previous release (each linked; "(#12)" in a
rem squash-merged pull request's title links to it on GitHub), then the fingerprint.
git fetch --tags --quiet >nul 2>nul
set "PREV="
rem The previous release: the highest tag already in this code (GitHub's tags can share a commit).
for /f "delims=" %%t in ('git tag --merged HEAD --sort^=-v:refname 2^>nul') do if not defined PREV if /i not "%%t"=="%TAG%" set "PREV=%%t"
if defined PREV (set "RANGE=%PREV%..HEAD") else (set "RANGE=HEAD")
set "ME_NAME="
set "ME_MAIL="
for /f "delims=" %%n in ('git config user.name') do set "ME_NAME=%%n"
for /f "delims=" %%m in ('git config user.email') do set "ME_MAIL=%%m"
set "WHO="
if defined ME_NAME set WHO=--author="%ME_NAME%"
if defined ME_MAIL set WHO=%WHO% --author="%ME_MAIL%"
setlocal EnableDelayedExpansion
if "!NOTES!"=="" (
  type nul > "dist\notes.txt"
) else (
  > "dist\notes.txt" echo !NOTES!
  >> "dist\notes.txt" echo.
)
endlocal
rem What's new, written while building (kept beside the app in docs, not uploaded).
set "NEXT=%~dp0..\docs\NEXT-CHANGES.md"
if exist "%NEXT%" (
  >> "dist\notes.txt" echo ## What's new
  >> "dist\notes.txt" echo.
  type "%NEXT%" >> "dist\notes.txt"
  >> "dist\notes.txt" echo.
)
if defined PREV >> "dist\notes.txt" echo ## Changes since %PREV%
if not defined PREV >> "dist\notes.txt" echo ## Changes
>> "dist\notes.txt" echo.
git log %RANGE% --no-merges %WHO% --pretty=format:"- %%s ([%%h](https://github.com/%REPO%/commit/%%H))" >> "dist\notes.txt"
>> "dist\notes.txt" echo.
if defined PREV (
  >> "dist\notes.txt" echo.
  >> "dist\notes.txt" echo Everything that changed: https://github.com/%REPO%/compare/%PREV%...%TAG%
)
>> "dist\notes.txt" echo.
>> "dist\notes.txt" echo SHA256: %HASH%
echo Release notes ^(dist\notes.txt^):
type "dist\notes.txt"
echo.

if not defined GH goto manual
"%GH%" auth status >nul 2>nul || goto manual
%RUN% "%GH%" release create "%TAG%" "dist\Sharecrab-Setup.exe" "dist\Sharecrab-Setup.exe.sha256" --repo "%REPO%" --title "Sharecrab %TAG%" --notes-file "dist\notes.txt" %PRE% || goto manual
rem What's new goes with this release; the next one starts empty.
if exist "%NEXT%" if not defined PUBLISH_DRY_RUN (
  if not exist "%~dp0..\docs\releases" mkdir "%~dp0..\docs\releases"
  move /y "%NEXT%" "%~dp0..\docs\releases\%TAG%.md" >nul
)
echo.
echo Done: https://github.com/%REPO%/releases/tag/%TAG%
echo SHA-256: %HASH%
exit /b 0

:manual
echo.
echo Opening GitHub's new-release page with the tag filled in, and the folder with the two files:
echo drag Sharecrab-Setup.exe and Sharecrab-Setup.exe.sha256 onto the page, then Publish release.
echo The release notes open in Notepad: paste them into the description.
%RUN% start "" notepad "%~dp0dist\notes.txt"
%RUN% start "" "https://github.com/%REPO%/releases/new?tag=%TAG%&title=Sharecrab%%20%TAG%&prerelease=%PREQ%"
%RUN% explorer "%~dp0dist"
exit /b 0
