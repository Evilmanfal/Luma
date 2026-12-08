# Releasing Luma

Luma updates itself from this repo's GitHub releases. The updater only
installs files signed with one of the release keys built into Luma
(`PUBLIC_KEYS` in `src/updater.rs`), so every maintainer who releases has
their own signing key. The private half stays on your PC: never commit it,
send it to anyone or upload it anywhere.

## Once: your signing key

1. Build Luma (`.\build.ps1 build -Release`).
2. Make your key. Keep it outside the repo:

   ```powershell
   .\target\release\luma.exe --new-release-key "$env:USERPROFILE\.luma\release-signing.key"
   ```

   This writes the private key to `release-signing.key` and the public key to
   `release-signing.pub.txt`, next to it. Back the key file up somewhere safe:
   if you lose it, you'll need a new one added (step 4) before you can release
   again.
3. Send the public key (the line of numbers in `release-signing.pub.txt`) to
   Evilmanfal. It's safe to share; the `.key` file is not.
4. Evilmanfal adds it to `PUBLIC_KEYS` in `src/updater.rs` and releases that
   build. Luma accepts your releases from then on, once people have updated
   to a build with your key in it.

## Each release

1. Be on `main`, up to date (`git pull`), with everything committed.
2. Write the "what's new" bullets in a Markdown file (just the bullets; the
   install text is added for you). Say what changed for the people using
   Luma, in plain words.
3. Check it builds, passes the tests, and signs, without publishing:

   ```powershell
   .\release.ps1 -Version 0.2.19 -Key "$env:USERPROFILE\.luma\release-signing.key" -Notes my-notes.md
   ```

   Everything ends up in `dist\` (ignored by git). Try `dist\luma.exe` if you
   want to see it first.
4. Publish:

   ```powershell
   .\release.ps1 -Version 0.2.19 -Key "$env:USERPROFILE\.luma\release-signing.key" -Notes my-notes.md -Publish
   ```

   This commits the version bump, pushes it to `main`, and creates the GitHub
   pre-release with the installer, the portable exe, the signatures and
   `SHA256SUMS.txt`. You need write access to the repo and the `gh` CLI
   signed in (`gh auth login`).

Version numbers only go up: use the next one after the latest release
(`gh release list -L 1`).

## Taking a release down

If a release turns out broken, delete it quickly so no more Luma copies pick
it up (`gh release delete v0.2.19 --cleanup-tag`), fix it, and release the next
version number. Copies that already updated get the fix as their next update.
