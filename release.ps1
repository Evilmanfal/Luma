# Makes a Luma release: bumps the version, builds, tests, signs and packs it
# into dist\, and with -Publish also commits, pushes to main and creates the
# GitHub pre-release. See RELEASING.md.
#
#   .\release.ps1 -Version 1.0.1 -Key C:\Users\you\.luma\release-signing.key
#   .\release.ps1 -Version 1.0.1 -Key ... -Publish
#   .\release.ps1 -NewKey C:\Users\you\.luma\release-signing.key      (once: a new signing key)
#   .\release.ps1 -EncryptKey C:\Users\you\.luma\release-signing.key  (once: encrypt an older key)
#   .\release.ps1 -RememberPassphrase C:\Users\you\.luma\release-signing.key  (releases stop asking)
#   .\release.ps1 -ForgetPassphrase C:\Users\you\.luma\release-signing.key    (they ask again)
#
# The "what's new" bullets are in release-notes\v<version>.md. Luma shows
# them itself after it updates (they're built into luma.exe), and the GitHub
# release gets them with the install and known-limits text added here.
# Signing keys are stored encrypted; the passphrase is asked for here and
# handed to luma.exe for that one step only. A remembered passphrase is kept
# next to the key, encrypted by Windows for your account on this PC (DPAPI),
# so it only opens for you, here.
[CmdletBinding(DefaultParameterSetName = 'Release')]
param(
    [Parameter(Mandatory, ParameterSetName = 'Release')][string]$Version,
    [Parameter(Mandatory, ParameterSetName = 'Release')][string]$Key,
    [Parameter(ParameterSetName = 'Release')][string]$Notes,
    [Parameter(ParameterSetName = 'Release')][switch]$Publish,
    [Parameter(Mandatory, ParameterSetName = 'NewKey')][string]$NewKey,
    [Parameter(Mandatory, ParameterSetName = 'EncryptKey')][string]$EncryptKey,
    [Parameter(Mandatory, ParameterSetName = 'Remember')][string]$RememberPassphrase,
    [Parameter(Mandatory, ParameterSetName = 'Forget')][string]$ForgetPassphrase
)
# Each step's result is checked below. (No ErrorActionPreference 'Stop':
# cargo writes its progress to stderr, which that turns into a failure.)
Set-Location $PSScriptRoot

function Fail($msg) { Write-Host "release: $msg" -ForegroundColor Red; exit 1 }
function Step($msg) { Write-Host "== $msg" -ForegroundColor Cyan }

# Asks for the key's passphrase (twice when setting one). Typed, not shown.
function Read-Passphrase([string]$prompt, [switch]$Confirm) {
    $plain = { param($s) $b = [Runtime.InteropServices.Marshal]::SecureStringToBSTR($s); try { [Runtime.InteropServices.Marshal]::PtrToStringBSTR($b) } finally { [Runtime.InteropServices.Marshal]::ZeroFreeBSTR($b) } }
    $p = & $plain (Read-Host $prompt -AsSecureString)
    if ($Confirm) {
        if ($p.Length -lt 12) { Fail "use at least 12 characters" }
        if ((& $plain (Read-Host 'Type it again' -AsSecureString)) -ne $p) { Fail "the two didn't match" }
    }
    return $p
}

# Runs luma.exe with the passphrase in its environment for that run only
# (never on its command line, where other programs could read it).
function Invoke-WithPassphrase([string]$pass, [string[]]$arguments) {
    $env:LUMA_KEY_PASSPHRASE = $pass
    try { Start-Process target\release\luma.exe -ArgumentList $arguments -Wait }
    finally { Remove-Item Env:LUMA_KEY_PASSPHRASE -ErrorAction SilentlyContinue }
}

# Where a key's remembered passphrase is kept.
function Get-SavedPath([string]$keyPath) { [IO.Path]::ChangeExtension([IO.Path]::GetFullPath($keyPath), 'passphrase') }

# The remembered passphrase for a key, or $null.
function Get-SavedPassphrase([string]$keyPath) {
    $saved = Get-SavedPath $keyPath
    if (-not (Test-Path $saved)) { return $null }
    try {
        $secure = (Get-Content $saved -Raw).Trim() | ConvertTo-SecureString
        $b = [Runtime.InteropServices.Marshal]::SecureStringToBSTR($secure)
        try { return [Runtime.InteropServices.Marshal]::PtrToStringBSTR($b) } finally { [Runtime.InteropServices.Marshal]::ZeroFreeBSTR($b) }
    } catch { Fail "the remembered passphrase can't be opened (another Windows account or PC?): .\release.ps1 -ForgetPassphrase $keyPath" }
}

# Whether $pass opens the key and the key is one Luma takes, by signing a
# scratch file with it. Returns luma.exe's answer ("Ok(())" or the reason).
function Test-Passphrase([string]$keyPath, [string]$pass) {
    $probe = Join-Path $env:TEMP "luma-key-check-$PID.bin"
    Set-Content $probe 'luma'
    Invoke-WithPassphrase $pass @('--sign-release', "`"$keyPath`"", "`"$probe`"")
    Remove-Item "$probe*" -ErrorAction SilentlyContinue
    $result = [IO.Path]::ChangeExtension($keyPath, 'sign.txt')
    $out = Get-Content $result -Raw
    Remove-Item $result -ErrorAction SilentlyContinue
    return $out
}

# Saves the passphrase, encrypted for this Windows account on this PC.
function Save-Passphrase([string]$keyPath, [string]$pass) {
    ConvertTo-SecureString $pass -AsPlainText -Force | ConvertFrom-SecureString | Set-Content (Get-SavedPath $keyPath)
    Step "Passphrase remembered for your Windows account on this PC. Releases won't ask for it now ('-ForgetPassphrase' undoes this)."
}

function Ask-Remember([string]$keyPath, [string]$pass) {
    if ((Read-Host 'Remember the passphrase on this PC, so releases do not ask for it? (y/n)') -match '^y') { Save-Passphrase $keyPath $pass }
}

if ($PSCmdlet.ParameterSetName -ne 'Release') {
    if ($ForgetPassphrase) {
        $saved = Get-SavedPath $ForgetPassphrase
        if (Test-Path $saved) { Remove-Item $saved; Step "Forgotten: releases will ask for the passphrase again." } else { Step "No passphrase was remembered for that key." }
        exit 0
    }
    if (-not (Test-Path target\release\luma.exe)) { Fail "build Luma first: .\build.ps1 build -Release" }
    if ($NewKey) {
        $path = [IO.Path]::GetFullPath($NewKey)
        if (Test-Path $path) { Fail "$path already exists" }
        New-Item -ItemType Directory -Force (Split-Path $path) | Out-Null
        $pass = Read-Passphrase 'Choose a passphrase for your signing key (12+ characters, keep it somewhere safe)' -Confirm
        Invoke-WithPassphrase $pass @('--new-release-key', "`"$path`"")
        $out = Get-Content ([IO.Path]::ChangeExtension($path, 'pub.txt')) -Raw
        if ($out -match '^error') { Fail $out }
        Step "Encrypted key written to $path"
        Write-Host "Your public key (send this line to Evilmanfal; never the .key file):"
        Write-Host $out
        Ask-Remember $path $pass
    } elseif ($RememberPassphrase) {
        $path = (Resolve-Path $RememberPassphrase).Path
        $pass = Read-Passphrase "Passphrase for $path"
        $out = Test-Passphrase $path $pass
        # A key Luma doesn't list yet still proves the passphrase opens it.
        if ($out -notmatch "^Ok|isn't one of the release keys") { Fail $out }
        Save-Passphrase $path $pass
    } else {
        $path = (Resolve-Path $EncryptKey).Path
        $pass = Read-Passphrase 'Choose a passphrase for this signing key (12+ characters, keep it somewhere safe)' -Confirm
        Invoke-WithPassphrase $pass @('--encrypt-release-key', "`"$path`"")
        $result = [IO.Path]::ChangeExtension($path, 'encrypt.txt')
        $out = Get-Content $result -Raw
        Remove-Item $result -ErrorAction SilentlyContinue
        if ($out -notmatch '^Ok') { Fail $out }
        Step "$path is now encrypted. Replace any backup copies of the old file with this one."
        Ask-Remember $path $pass
    }
    exit 0
}

if ($Version -notmatch '^\d+\.\d+\.\d+$') { Fail "version must look like 0.2.19" }
if (-not (Test-Path $Key)) { Fail "no key file at $Key" }
# The notes Luma shows are release-notes\v<version>.md: the release uses that file too.
$notesFile = "release-notes\v$Version.md"
if (-not $Notes) { $Notes = $notesFile }
if (-not (Test-Path $notesFile)) { Fail "write the notes in $notesFile first (Luma shows them in What's new)" }
if (-not (Test-Path $Notes)) { Fail "no notes file at $Notes" }
if ((Resolve-Path $Notes).Path -ne (Resolve-Path $notesFile).Path) { Fail "put the notes in $notesFile (Luma shows them in What's new)" }
$tag = "v$Version"
# Remembered, or asked first so the build doesn't stop halfway to wait for it.
$pass = Get-SavedPassphrase $Key
$typed = -not $pass
if ($typed) { $pass = Read-Passphrase "Passphrase for $Key" }
if ($Publish) {
    # (A dry run's version bump is fine: this run makes the same one.)
    if (git status --porcelain --untracked-files=no -- . ':!Cargo.toml' ':!hook/Cargo.toml' ':!Cargo.lock' ':!release-notes') { Fail "commit or stash your changes first (git status)" }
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
# Keep the matching symbols locally (not uploaded) so crash logs can be read.
if (Test-Path target\release\luma.pdb) {
    $symDir = "symbols\$tag"
    New-Item -ItemType Directory -Force $symDir | Out-Null
    Copy-Item target\release\luma.pdb "$symDir\luma.pdb" -Force -ErrorAction Stop
}
# Old updaters (0.2.1) want the overlay DLL in a release too.
$dll = Get-ChildItem target\release\build\*\out\luma_hook.dll | Sort-Object LastWriteTime -Descending | Select-Object -First 1
Copy-Item $dll.FullName dist\luma_hook.dll -Force -ErrorAction Stop

Step "Sign"
Remove-Item dist\*.sig -ErrorAction SilentlyContinue
$keyPath = (Resolve-Path $Key).Path
Invoke-WithPassphrase $pass @('--sign-release', "`"$keyPath`"", "`"$PSScriptRoot\dist\luma.exe`"", "`"$PSScriptRoot\dist\luma_hook.dll`"")
$pass = $null
$signed = Get-Content ([IO.Path]::ChangeExtension($keyPath, 'sign.txt')) -Raw
if ($signed -match 'wrong passphrase' -and -not $typed) { Fail "the remembered passphrase no longer opens this key: .\release.ps1 -ForgetPassphrase $Key, then run this again" }
if ($signed -notmatch '^Ok') { Fail "signing failed: $signed" }
if ($typed) { Write-Host "Tip: .\release.ps1 -RememberPassphrase $Key and releases won't ask for it." }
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
git add Cargo.toml hook/Cargo.toml Cargo.lock $notesFile
git commit -m "Luma $tag"
git push origin HEAD:main
if ($LASTEXITCODE -ne 0) { Fail "push failed" }

Step "GitHub release"
# 1.0.0 and later are full releases; 0.x versions are pre-releases.
$kind = if ($Version.StartsWith('0.')) { @('--prerelease', '--title', "Luma $tag (pre-release)") } else { @('--latest', '--title', "Luma $tag") }
gh release create $tag --target main @kind --notes-file dist\notes.md `
    dist\Luma-Setup.exe dist\luma.exe dist\luma_hook.dll dist\luma.exe.sig dist\luma_hook.dll.sig dist\SHA256SUMS.txt
if ($LASTEXITCODE -ne 0) { Fail "creating the release failed" }
Step "Released $tag"
