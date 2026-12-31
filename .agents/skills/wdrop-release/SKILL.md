---
name: wdrop-release
description: Release the wdrop Rust app or its independently versioned PP-OCRv6 plugin from the release branch.
---

# wdrop Release

Use this skill for an app release, an OCR plugin release, a failed release continuation, or a Sparkle appcast repair. The repository is `DaYePython/wdrop`. The `release` branch is the Rust release branch. App tags use `vVERSION`. OCR tags use the independent `ocr-vOCR_VERSION` form. Each tag and its platform builds use the same commit.

## App release order

1. Run the preflight command and resolve Sparkle package dependencies if needed.
2. Prepare the version in `Cargo.toml`, `Cargo.lock`, `CHANGELOG.md`, `README.rust.md`, and `Scripts/wdrop.iss`. Keep both `### 简体中文` and `### English` sections. Validate them with `python3 Scripts/update-appcast-notes.py --check --changelog CHANGELOG.md --version VERSION`.
3. Commit and push the prepared version on `dev`. Merge that commit into the `release` worktree, push `release`, and create `vVERSION` on the resulting `release` commit. Push the tag to `fork`.
4. Build the macOS universal DMG from the tag commit with `release.py build`. Sparkle uses the local `wdrop-release` keychain account, the feed `https://raw.githubusercontent.com/DaYePython/wdrop/gh-pages/appcast.xml`, and the public key returned by `generate_keys --account wdrop-release -p`.
5. Wait for the tag-triggered desktop workflow and download the `wdrop-windows` artifact for the exact tag SHA. It contains the Windows x64 installer with both the app and MCP helper.
6. Generate and sign `appcast.xml` after the DMG exists. Include one delta when a previous signed Sparkle DMG is available. Keep the full DMG as the fallback update.
7. Create or update the app GitHub Release draft with the DMG, Windows installer, delta files, and `SHA256SUMS`. Verify every local checksum and public asset URL.
8. Publish the app Release as Latest. After all public assets return successfully, update `gh-pages/appcast.xml` with the signed file.
9. Fetch the public appcast and run `sign_update --verify` against the local copy. Report the tag SHA, workflow run, public Release, assets, and checksum results.

## OCR release order

1. Commit OCR changes to `dev`, merge them into `release`, and push an independent `ocr-vOCR_VERSION` tag. OCR version changes do not require an app or Cargo version bump.
2. Wait for `ocr-release.yml` to produce the Windows and Linux runtime artifacts for that exact tag commit.
3. Check out the OCR tag in the release worktree and run `release.py build-ocr --version OCR_VERSION` to build the macOS arm64 runtime. The local build requires Python 3.11. Set `WDROP_PPOCR_PYTHON` when `python3.11` is not on PATH.
4. Run `release.py download-ocr --sha OCR_TAG_SHA --output .build/release/ocr-OCR_VERSION` to download the Windows and Linux artifacts from the matching workflow run.
5. Run `release.py publish-ocr` once to create a draft, verify package checksums, shared models and the universal ZIP, then run it with `--publish`. OCR Releases are explicitly excluded from GitHub's Latest app Release pointer.
6. Publish the initial `ocr-v1.0.0` Release before the first app version that uses independent OCR lookup. Keep existing app Release OCR assets available for older app binaries.

## Commands

Run these from the repository root. App Release commands do not build or download OCR assets.

```sh
python3 .agents/skills/wdrop-release/scripts/release.py preflight --version VERSION
python3 .agents/skills/wdrop-release/scripts/release.py build --version VERSION --build-number BUILD --revision 0
python3 .agents/skills/wdrop-release/scripts/release.py download-windows --sha TAG_SHA --output .build/release/VERSION
python3 .agents/skills/wdrop-release/scripts/release.py appcast --version VERSION --build-number BUILD --dmg .build/release/VERSION/wdrop-VERSION.dmg --output .build/release/VERSION
python3 .agents/skills/wdrop-release/scripts/release.py publish --version VERSION --dmg .build/release/VERSION/wdrop-VERSION.dmg --windows .build/release/VERSION/wdrop-VERSION-windows-x64-setup.exe --asset-dir .build/release/VERSION
python3 .agents/skills/wdrop-release/scripts/release.py publish --publish --version VERSION --dmg .build/release/VERSION/wdrop-VERSION.dmg --windows .build/release/VERSION/wdrop-VERSION-windows-x64-setup.exe --asset-dir .build/release/VERSION
python3 .agents/skills/wdrop-release/scripts/release.py publish-appcast --version VERSION --appcast .build/release/VERSION/appcast.xml
python3 .agents/skills/wdrop-release/scripts/release.py build-ocr --version OCR_VERSION
python3 .agents/skills/wdrop-release/scripts/release.py download-ocr --sha OCR_TAG_SHA --output .build/release/ocr-OCR_VERSION
python3 .agents/skills/wdrop-release/scripts/release.py publish-ocr --version OCR_VERSION --asset-dir .build/release/ocr-OCR_VERSION
python3 .agents/skills/wdrop-release/scripts/release.py publish-ocr --version OCR_VERSION --asset-dir .build/release/ocr-OCR_VERSION --publish
```

The first `publish` or `publish-ocr` invocation creates a draft. The second invocation makes that Release public. Use the draft stage for recovery when an asset or verification step fails. Reuse the same tag and commit when continuing. Stop on a tag collision, a workflow SHA mismatch, a missing Sparkle private key, a public key mismatch, an invalid signature, or a failed public asset download.

## v1.5.4 baseline

`v1.5.4` is the first Sparkle-enabled release. It uses build `38` and revision `0`. There is no previous signed Sparkle appcast, so it publishes the full DMG first. Users on `v1.5.3` perform one manual installation before receiving in-app updates.
