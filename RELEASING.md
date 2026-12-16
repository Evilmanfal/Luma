# Releasing Luma

Luma updates itself from this repo's GitHub releases. The updater only
installs files signed with one of the release keys built into Luma
(`PUBLIC_KEYS` in `src/updater.rs`), so every maintainer who releases has
their own signing key. The private half stays on your PC: never commit it,
send it to anyone or upload it anywhere.

Private keys are always stored encrypted with a passphrase you choose
(AES-256-GCM, with the key derived from your passphrase by PBKDF2-HMAC-SHA256
at 600,000 rounds). Signing asks for the passphrase and refuses an
unencrypted key file. Keep the passphrase in a password manager: without it
the key can't sign, and nobody can recover it.

## Once: your signing key

1. Build Luma (`.\build.ps1 build -Release`).
2. Make your key. Keep it outside the repo:

   ```powershell
   .\release.ps1 -NewKey "$env:USERPROFILE\.luma\release-signing.key"
   ```

   It asks for a passphrase (12 characters or more, twice), writes the
   encrypted key to `release-signing.key`, and shows your public key (also
   saved in `release-signing.pub.txt` next to it). Back the key file up
   somewhere safe: if you lose it, you'll need a new one added (step 4) before
   you can release again.

   Already made a key with `luma.exe --new-release-key` before keys were
   encrypted? Encrypt it, then replace any backup copies of the old file:

   ```powershell
   .\release.ps1 -EncryptKey "$env:USERPROFILE\.luma\release-signing.key"
   ```
   Both ask whether to remember the passphrase on this PC (see below).
3. Send the public key (the line of numbers in `release-signing.pub.txt`) to
   Evilmanfal. It's safe to share; the `.key` file and the passphrase are not.
4. Evilmanfal adds it to `PUBLIC_KEYS` in `src/updater.rs` and releases that
   build. Luma accepts your releases from then on, once people have updated
   to a build with your key in it.

## Not typing the passphrase every release

```powershell
.\release.ps1 -RememberPassphrase "$env:USERPROFILE\.luma\release-signing.key"
```

This checks the passphrase opens your key, then saves it next to the key as
`release-signing.passphrase`, encrypted by Windows (DPAPI) so that only your
Windows account on this PC can open it. Releases then don't ask. The key file
copied anywhere else is still locked; the trade-off is that anything running
as you on this PC could sign. To go back to typing it:

```powershell
.\release.ps1 -ForgetPassphrase "$env:USERPROFILE\.luma\release-signing.key"
```

## Each release

1. Be on `main`, up to date (`git pull`), with everything committed.
2. Write the "what's new" bullets in `release-notes\v<version>.md`, for
   example `release-notes\v1.0.1.md`. Luma shows them itself after it
   updates, and the GitHub release gets them with the install text added.
   Say what changed for the people using Luma, in plain words. Each line is
   one of two kinds:

   ```markdown
   - **Groups:** Sort clips into your own groups, like Aces or Funny. <!-- layers -->
   - Fixed: a Medal clip with an accented letter in its file name could crash Luma.
   ```

   A line with a bold title is a change: Luma's What's new sheet shows its
   title and text beside an icon. The comment at the end names the icon
   (GitHub hides it): `ring`, `palette`, `layers`, `drag-out`, `keyboard`,
   `film`, `star`, `folder`, `bell`, `users`, `trophy`, `crosshair`, `tag`,
   `upload`, `search`, `camera` or `volume`. Without one, or with another
   name, the change gets a sparkle. A line without a title is a small note
   under the changes, for fixes. Keep it to about five changes: the sheet
   shows them all at once.
3. Check it builds, passes the tests, and signs, without publishing:

   ```powershell
   .\release.ps1 -Version 1.0.1 -Key "$env:USERPROFILE\.luma\release-signing.key"
   ```

   It asks for your key's passphrase first (unless it's remembered). Everything ends up in `dist\` (ignored by git). Try `dist\luma.exe` if you
   want to see it first.
4. Publish:

   ```powershell
   .\release.ps1 -Version 1.0.1 -Key "$env:USERPROFILE\.luma\release-signing.key" -Publish
   ```

   This commits the version bump and the notes file, pushes them to `main`,
   and creates the GitHub release with the installer, the portable exe, the
   signatures and `SHA256SUMS.txt`. You need write access to the repo and the
   `gh` CLI signed in (`gh auth login`).

Version numbers only go up: use the next one after the latest release
(`gh release list -L 1`). From 1.0.0 on, releases are published as full
releases; 0.x versions were pre-releases.

## Taking a release down

If a release turns out broken, delete it quickly so no more Luma copies pick
it up (`gh release delete v0.2.19 --cleanup-tag`), fix it, and release the next
version number. Copies that already updated get the fix as their next update.
