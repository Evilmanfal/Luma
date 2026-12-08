# Makes a Luma release: bumps the version, builds, tests, signs and packs it
# into dist\, and with -Publish also commits, pushes to main and creates the
# GitHub pre-release. See RELEASING.md.
#
#   .\release.ps1 -Version 0.2.19 -Key C:\Users\you\.luma\release-signing.key -Notes notes.md
#   .\release.ps1 -Version 0.2.19 -Key ... -Notes notes.md -Publish
#
# -Notes is a Markdown file with just the "what's new" bullets; the install
# and known-limits text around them is added here, the same for every release.
param(
    [Parameter(Mandatory)][string]$Version,
    [Parameter(Mandatory)][string]$Key,
    [Parameter(Mandatory)][string]$Notes,
    [switch]$Publish
)
# Each step's result is checked below. (No ErrorActionPreference 'Stop':
# cargo writes its progress to stderr, which that turns into a failure.)
Set-Location $PSScriptRoot

function Fail($msg) { Write-Host "release: $msg" -ForegroundColor Red; exit 1 }
function Step($msg) { Write-Host "== $msg" -ForegroundColor Cyan }

if ($Version -notmatch '^\d+\.\d+\.\d+$') { Fail "version must look like 0.2.19" }
if (-not (Test-Path $Key)) { Fail "no key file at $Key" }
if (-not (Test-Path $Notes)) { Fail "no notes file at $Notes" }
$tag = "v$Version"
if ($Publish) {
    if (git status --porcelain --untracked-files=no) { Fail "commit or stash your changes first (git status)" }
    git fetch origin main --quiet
    if ((git rev-list --count HEAD..origin/main) -ne '0') { Fail "main has commits you don't have: git pull first" }
    if (gh release view $tag 2>$null) { Fail "$tag is already released" }
}

Step "Version $Version"
foreach ($toml in 'Cargo.toml', 'hook\Cargo.toml') {
    $text = [IO.File]::ReadAllText("$PSScriptRoot\$toml")
    $text = ([regex]'(?m)^version = "[^"]+"').Replace($text, "version = `"$Version`"", 1)
    [IO.File]::WriteAllText("$PSScriptRoot\$toml", $text)
}

Step "Build"
& .\build.ps1 build -Release | Select-String '^error|Finished' | ForEach-Object { Write-Host $_ }
if ($LASTEXITCODE -ne 0) { Fail "build failed" }
Step "Tests"
$tests = & .\build.ps1 test
$tests | Select-String 'test result|FAILED|panicked' | ForEach-Object { Write-Host $_ }
if ($LASTEXITCODE -ne 0) { Fail "tests failed" }

Step "Pack dist\"
New-Item -ItemType Directory -Force dist | Out-Null
Copy-Item target\release\luma.exe dist\luma.exe -Force -ErrorAction Stop
Copy-Item target\release\luma.exe dist\Luma-Setup.exe -Force -ErrorAction Stop
# Old updaters (0.2.1) want the overlay DLL in a release too.
$dll = Get-ChildItem target\release\build\*\out\luma_hook.dll | Sort-Object LastWriteTime -Descending | Select-Object -First 1
Copy-Item $dll.FullName dist\luma_hook.dll -Force -ErrorAction Stop

Step "Sign"
Remove-Item dist\*.sig -ErrorAction SilentlyContinue
$keyPath = (Resolve-Path $Key).Path
Start-Process target\release\luma.exe -ArgumentList '--sign-release', "`"$keyPath`"", "`"$PSScriptRoot\dist\luma.exe`"", "`"$PSScriptRoot\dist\luma_hook.dll`"" -Wait
$signed = Get-Content ([IO.Path]::ChangeExtension($keyPath, 'sign.txt')) -Raw
if ($signed -notmatch '^Ok') { Fail "signing failed: $signed" }
if (-not (Test-Path dist\luma.exe.sig) -or -not (Test-Path dist\luma_hook.dll.sig)) { Fail "signatures are missing" }

$files = 'luma.exe', 'Luma-Setup.exe', 'luma_hook.dll', 'luma.exe.sig', 'luma_hook.dll.sig'
$sums = foreach ($f in $files) { "{0}  {1}" -f (Get-FileHash "dist\$f" -Algorithm SHA256).Hash.ToLower(), $f }
[IO.File]::WriteAllText("$PSScriptRoot\dist\SHA256SUMS.txt", ($sums -join "`n") + "`n")

$new = (Get-Content $Notes -Raw).Trim()
$body = @"
**Install, two ways** (Windows 10 2004 or newer):
- **``Luma-Setup.exe``** installs Luma for your Windows account (no administrator needed): it goes in ``%LOCALAPPDATA%\Programs\Luma``, with Start menu and desktop shortcuts, and you can uninstall it from Settings $([char]0x2192) Apps $([char]0x2192) Installed apps. Running it again reinstalls or updates. Add ``--quiet`` to install without questions.
- **``luma.exe``** is the portable version: put it anywhere and run it, nothing is installed.

Already on v0.2.1 or later? Luma updates itself: click **Restart to update**, or it installs the next time Luma starts.

**New in $tag**
$new

``luma_hook.dll`` and the ``.sig`` files below are for Luma's automatic updater; you don't need to download them.

**Known limits:** the app isn't code-signed, so Windows SmartScreen may warn the first time, and antivirus programs may occasionally misjudge a new version; HEVC clips need Microsoft's HEVC add-on to play inside Luma.

Luma isn't made by or affiliated with Medal or Discord. Its Medal features use Medal's private API with your own account and may stop working when Medal changes things.
"@
[IO.File]::WriteAllText("$PSScriptRoot\dist\notes.md", $body)
Get-ChildItem dist | Format-Table Name, Length -AutoSize | Out-String | Write-Host

if (-not $Publish) {
    Step "Ready in dist\ (not published). Run again with -Publish to release $tag."
    exit 0
}

Step "Commit and push"
git add Cargo.toml hook/Cargo.toml Cargo.lock
git commit -m "Luma $tag"
git push origin HEAD:main
if ($LASTEXITCODE -ne 0) { Fail "push failed" }

Step "GitHub release"
gh release create $tag --target main --prerelease --title "Luma $tag (pre-release)" --notes-file dist\notes.md `
    dist\Luma-Setup.exe dist\luma.exe dist\luma_hook.dll dist\luma.exe.sig dist\luma_hook.dll.sig dist\SHA256SUMS.txt
if ($LASTEXITCODE -ne 0) { Fail "creating the release failed" }
Step "Released $tag"
