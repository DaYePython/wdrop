---
name: wdrop-release
description: Release the wdrop Rust app from the release branch with a local Universal macOS build, a Windows GitHub Actions artifact, signed Sparkle metadata, and verified GitHub Release assets.
---

# wdrop Release

Use this skill for a wdrop version release, a failed release continuation, or a Sparkle appcast repair. The repository is `DaYePython/wdrop`. The `release` branch is the Rust release branch. The tag and both platform builds must use the same commit.

## Release order

1. Run the preflight command and resolve Sparkle package dependencies if needed.
2. Prepare the version in `Cargo.toml`, `Cargo.lock`, `CHANGELOG.md`, `README.rust.md`, and `Scripts/wdrop.iss`. Keep both `### 简体中文` and `### English` sections. Validate them with `python3 Scripts/update-appcast-notes.py --check --changelog CHANGELOG.md --version VERSION`.
3. Commit and push the prepared version on `dev`. Merge that commit into the `release` worktree, push `release`, and create `vVERSION` on the resulting `release` commit. Push the tag to `fork`.
4. Build the macOS DMG and Apple silicon OCR runtime from the tag commit. The local build requires Python 3.11. Set `WDROP_PPOCR_PYTHON` when `python3.11` is not on PATH. Use the local Sparkle keychain account `wdrop-release`, the feed `https://raw.githubusercontent.com/DaYePython/wdrop/gh-pages/appcast.xml`, and the public key returned by `generate_keys --account wdrop-release -p`.
5. Wait for the tag-triggered release workflow and download the `wdrop-windows` and `wdrop-linux-ocr` artifacts for the exact tag SHA. They include the Windows x64 installer and the Windows and Linux PP-OCRv6 medium runtime packages with checksums.
6. Generate and sign `appcast.xml` after the DMG exists. Include one delta when a previous signed Sparkle DMG is available. Keep the full DMG as the fallback update.
7. Assemble one universal PP-OCRv6 medium plugin ZIP locally from the Apple silicon Mac runtime and the Windows/Linux workflow artifacts, using one shared model set. Create or update a GitHub Release draft with the DMG, Windows installer, universal plugin ZIP, its `.sha256` file, delta files, and `SHA256SUMS`. Verify every local checksum and every public asset URL.
8. Publish the Release as Latest. Only after all public assets return successfully, update `gh-pages/appcast.xml` with the signed file.
9. Fetch the public appcast and run `sign_update --verify` against the local copy. Report the tag SHA, workflow run, public Release, assets, and checksum results.

## Commands

Run these from the repository root. The script emits JSON for preflight, appcast, and publishing stages.

```sh
python3 .agents/skills/wdrop-release/scripts/release.py preflight --version VERSION
python3 .agents/skills/wdrop-release/scripts/release.py build --version VERSION --build-number BUILD --revision 0
python3 .agents/skills/wdrop-release/scripts/release.py download-windows --sha TAG_SHA --output .build/release/VERSION
python3 .agents/skills/wdrop-release/scripts/release.py appcast --version VERSION --build-number BUILD --dmg .build/release/VERSION/wdrop-VERSION.dmg --output .build/release/VERSION
python3 .agents/skills/wdrop-release/scripts/release.py publish --version VERSION --dmg .build/release/VERSION/wdrop-VERSION.dmg --windows .build/release/VERSION/wdrop-VERSION-windows-x64-setup.exe --asset-dir .build/release/VERSION
python3 .agents/skills/wdrop-release/scripts/release.py publish --publish --version VERSION --dmg .build/release/VERSION/wdrop-VERSION.dmg --windows .build/release/VERSION/wdrop-VERSION-windows-x64-setup.exe --asset-dir .build/release/VERSION
python3 .agents/skills/wdrop-release/scripts/release.py publish-appcast --version VERSION --appcast .build/release/VERSION/appcast.xml
```

The first `publish` invocation creates a draft. The second one makes the existing Release public. Use the draft stage for recovery when an asset or verification step fails. Reuse the same tag and commit when continuing. Stop on a tag collision, a workflow SHA mismatch, a missing Sparkle private key, a public key mismatch, an invalid signature, or a failed public asset download.

## v1.5.4 baseline

`v1.5.4` is the first Sparkle-enabled release. It uses build `38` and revision `0`. There is no previous signed Sparkle appcast, so it publishes the full DMG first. Users on `v1.5.3` perform one manual installation before receiving in-app updates.
