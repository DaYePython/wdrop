# Run the wdrop Rust development app

The Rust app runs the Sheet, management window, and settings pages on macOS with GPUI 0.2.2. The Swift app remains the reference for behavior, storage, and localization. See the [migration checklist](RUST_MIGRATION_ACCEPTANCE.md) for verified behavior and outstanding work.

## Build and open the app

Use macOS 14 or later, Xcode, and Rust 1.98 or later. Run these commands at the repository root.

```sh
Scripts/build-rust-app.sh
open .build/rust/wdrop-dev.app
```

On first launch, the development app creates `wdrop-rust-dev-data/wdrop.sqlite` beside the app bundle. It uses `~/Library/Application Support/wdrop-rust-dev` if that folder already contains a library or the installation folder is read-only. The app uses the `com.yepyeel.wdrop.rust.dev` preferences domain. It records new clipboard changes by default, including while the Sheet is hidden. Right-click the menu bar icon to pause, resume, or quit.

The default history limits are 30 days, 5,000 entries, and 2,048 MB. Sensitive entries expire after 24 hours. The app checks these limits at startup, after saves, and every ten minutes. The limits apply to Clipboard history. Pinned Library items keep their contents.

## Release the Rust app

The local [wdrop release skill](.agents/skills/wdrop-release/SKILL.md) handles app and PP-OCRv6 releases as separate flows. App releases package the macOS universal DMG and Windows x64 installer, verify assets, publish the GitHub Release, and update Sparkle metadata. OCR releases use independent `ocr-vX.Y.Z` tags, build Windows/Linux runtimes in GitHub Actions and the Apple silicon runtime locally, assemble one shared-model PP-OCRv6 medium plugin ZIP, then publish it in its own Release. The local OCR build requires Python 3.11. Set `WDROP_PPOCR_PYTHON` when `python3.11` is not on PATH. The [Inno Setup installer](Scripts/wdrop.iss) installs `wdrop.exe` and `wdrop-mcp.exe` together for the current user. Windows updates verify the installer and run it to upgrade both files. macOS updates use Sparkle 2 with an Ed25519-signed appcast and support delta packages.

Use `main` to sync the Swift upstream. Prepare app releases on `release` and keep the workspace and installer versions in `Cargo.toml`, `Cargo.lock`, and `Scripts/wdrop.iss` in sync with the bilingual release notes in `CHANGELOG.md`. App tags use `vX.Y.Z`. Publish OCR updates from a release commit with an independent `ocr-vX.Y.Z` tag. The app release helper builds and publishes app assets. The OCR helper assembles and publishes plugin assets without changing the app version or GitHub's Latest app Release pointer.

Windows releases check GitHub Releases and Sparkle-enabled Mac releases check the signed appcast at startup and every two hours by default. In **Settings → General → About**, you can turn off automatic checks, check manually, or read the release notes. When several versions are available, select a version tab to read its changes. Download, install, and skip always apply to the newest offered version.

On an ad-hoc signed Mac, Sparkle verifies the Ed25519-signed update feed and installs the DMG or delta package in the app. Users must manually open the first downloaded app once to trust an unnotarized build. The Windows installer is unsigned and the updater requires a matching SHA-256 checksum. To build the Mac DMG locally, use `$wdrop-release` or provide `WDROP_UPDATE_REPOSITORY`, `WDROP_UPDATE_FEED_URL`, `WDROP_UPDATE_PUBLIC_KEY`, and `WDROP_SPARKLE_FRAMEWORK` before running `Scripts/release-rust.sh`.

To enable Apple Developer ID builds, set the repository variable `WDROP_SIGN_RELEASE` to `true` and configure the following under **Settings → Secrets and variables → Actions**. Sparkle Ed25519 signing is independent from this option and uses the local `wdrop-release` keychain account.

| Purpose | Configuration |
| --- | --- |
| Windows Authenticode | Secrets `WINDOWS_SIGNING_PFX_BASE64` and `WINDOWS_SIGNING_PFX_PASSWORD` |
| Apple Developer ID | Secrets `APPLE_TEAM_ID`, `DEVELOPER_ID_CERT_P12_BASE64` and `DEVELOPER_ID_CERT_PASSWORD` |
| Apple notarization | Secrets `ASC_KEY_P8_BASE64`, `ASC_KEY_ID` and `ASC_ISSUER_ID`, or `NOTARY_APPLE_ID` and `NOTARY_APP_PASSWORD` |
| Sparkle 2 | Variable `UPDATE_PUBLIC_KEY` and matching secret `SPARKLE_PRIVATE_KEY`. Set `UPDATE_FEED_URL` only for a custom URL serving this repository’s `gh-pages/appcast.xml`. |

Signed stable releases publish the Sparkle feed to `gh-pages` after uploading the release assets. Use `skip_sparkle` to skip the feed update for a manual release.

## Open management and settings

Choose **Manager & Settings** from the status item menu to open the management window. The Sheet also opens General Settings with `⌘,`. The manager contains Library, Recently Deleted, collection, category, and Clipboard History routes. Use the area picker to switch between content and the ten settings pages.

The manager and settings window are read-only when you launch the app with a copied data directory. Preference controls and destructive actions are disabled for that store.

**Settings → Privacy → Image text recognition** uses system OCR by default. Install PP-OCRv6 medium to run text detection and recognition locally for image search and preview selection. The app resolves the latest stable OCR Release when the plugin is installed. One cross-platform package includes the shared model files and platform-specific helper runtimes, so recognition does not download models at runtime.

## Move or back up your library

**Settings → Storage** shows the active data folder. A new release installation uses `wdrop-data` beside the macOS app bundle or the Windows or Linux executable. Upgrades keep the existing library. Use **Change…** to copy your library into an empty folder or open an existing wdrop library. Confirm and restart to apply the change. **Previous Library…** lets you return to the original. If an external drive is offline, reconnect it and choose **Try Again** or select another folder.

**Export Data…** saves a `.wdropbackup` file outside the library, including clipboard history, Shelf, Library, collections, Recently Deleted and stored attachments. External files remain references. You can also export while browsing read-only. Turn on **Encrypt with Passphrase** before exporting to protect the entire file. Keep the passphrase somewhere safe. Losing it makes the backup unrecoverable.

**Import Data…** verifies the file, asks for a passphrase when needed and shows the backup date, size and item count. Confirming replaces the whole library on restart and keeps the original under `SetAside`. Preferences, model credentials, Agent permissions and paired devices stay local. Review Agent Access and local network sync before turning them back on.

## Recover a pending copy

When **Can't Save · Recording Paused** appears, free up disk space or reconnect the storage. Click the warning in the Sheet and choose **Retry Saving**. You can also retry from the menu bar icon or **Settings → Clipboard**. **Cancel** leaves the copy pending. A retry uses the original copy and skips clipboard changes made during the pause. If you paused recording manually, choose **Resume Recording** separately.

The app writes each supported copy to the private `clipboard-pending` directory beside `wdrop.sqlite` before saving it to SQLite. If the app quits after that write, the next launch recovers pending copies in order, even when recording is off. Recovery keeps the original capture time and source app. It skips expired copies and removes temporary files after a successful save.

If the temporary directory itself is unwritable, the app holds one copy in memory. Retry before quitting. A copy that never reached disk cannot survive a restart.

In **Settings → Clipboard**, **Clear History** removes saved and pending copies in the selected period. If a damaged pending record prevents the app from determining its capture time, a time-limited clear fails. **All History** also removes damaged pending records.

## Browse a copy of the Swift database

Pass the directory that contains `wdrop.sqlite`. Include `blobs` if you want to preview or export stored file copies.

```sh
cargo run -p wdrop -- /path/to/copied-data
```

You can also set `WDROP_DATA_DIRECTORY`. A command-line path takes precedence. Both options open the database for reading only. The app skips migrations, recording, recovery, cleanup, and usage updates for that directory. File exports go to a temporary outbox. A missing database produces an error in the Sheet.

## Storage compatibility and recovery

Rust supports the Swift GRDB migrations through **v20**. The app rejects newer versions even when browsing a copy. Older copies expose only the features their schema supports. The writer requires an unbroken migration history starting at `v1` for an existing store. It stops on unknown or missing steps and never resets the database to make it compatible.

Before upgrading a writable library, Rust saves a SQLite snapshot in `backups/` including committed WAL changes. A failed backup stops the upgrade. The migrations run in one transaction, so a restart can retry an interrupted upgrade. Rust keeps up to three snapshots for up to 30 days. They contain database records only. Keep the matching `blobs/` directory with any copy you plan to restore.

On writable startup, Rust finishes a pending Swift `SetAside/.in-progress` move before opening SQLite. It keeps the database, its sidecar files and `blobs/` together in the named `SetAside/` folder. After opening SQLite, Rust checks `blobs/.pending-moves/` against committed rows. It restores uncommitted originals, adds a number if a name is taken, and keeps committed files in the Library. If a required volume is offline, reconnect it and retry. Leave recovery markers in place.

Rust understands Swift's hash-named move markers and v1 pending clipboard records. Swift cannot replay Rust's move journals or pending clipboard manifests. Let the app that started an operation finish recovery before copying its store.

When Swift adds a migration, port its SQL and any data changes in order. Test the upgrade from the previous version, interruption and retry, and the Swift storage check before raising the supported version in the writer and the app's reader.

## Use the Sheet

Click the menu bar icon or press `⌃⇧⌘V` to toggle the Sheet. The shortcut requires an available key combination. The Sheet opens at the bottom of the display under the pointer.

| Action | Control |
| --- | --- |
| Search the current tab | Type or press `⌘F` |
| Switch between Clipboard, Shelf, and Library | `Tab`, `⇧Tab`, or `⌘←` and `⌘→` |
| Browse collections and recently deleted items | Open the menu beside **Library** |
| Select cards in order | Left and right arrows, `⇧` with arrows, or `⌘` with a click |
| Expand a file stack | Click the stack. Use the back button to return. |
| Copy selected cards and keep the Sheet open | `⌘C` |
| Copy and request a paste | Return, double-click, or `⌘1` through `⌘9` |
| Request a plain text paste | `⇧Return` |
| Close a menu, clear search, or dismiss the Sheet | `Esc` |

For a mixed selection, wdrop joins text in selection order and skips images and files. For a selection of files and images, wdrop writes separate pasteboard items.

If you switch apps or copy something else while wdrop loads your selection, wdrop cancels the request. It checks the foreground app and clipboard again after the Sheet closes. Reopening the Sheet cancels a pending paste.

Automatic paste requires Accessibility access. With secure input active, the Sheet asks for confirmation before pasting. Without Accessibility access, wdrop copies the content and briefly shows **Copied. Press ⌘V to paste.** in the menu bar.

Drag a card to another app to export it. Dragging a selected card includes the ordered selection. References supply the original URL. Copies and moved files use the outbox. **Settings → Sheet** controls dismissal after delivery. **Settings → Shelf & Library** controls removal from Shelf. Reopen the Sheet and press ⌘Z to undo a Shelf removal.

## Run the checks

Run the workspace checks and the Swift compatibility tests.

```sh
cargo fmt --all -- --check
cargo build --workspace
cargo test --workspace --all-features
Scripts/test-rust-search-parity.sh
Scripts/test-rust-storage-parity.sh
```

The search script compares Swift and Rust on the same queries and data. The storage script creates a temporary v19 database with Rust. Swift checks the schema, formats, bookmarks, and file hashes, then adds its own records. Rust checks deduplication and recovers Swift v1 pending copies, including an archived color and a renamed file.

In a logged-in macOS desktop session, keep another app in front and run the native checks.

```sh
cargo run -p wdrop-ui --features native-smoke --example native_sheet -- --clipboard-restart
cargo run -p wdrop-ui --features native-smoke --example native_sheet -- /tmp/wdrop-sheet.png
Scripts/build-rust-app.sh
Scripts/test-rust-bundle.sh
Scripts/test-rust-agent.sh
```

Both native checks use a temporary database and a private `NSPasteboard`. With `--clipboard-restart`, the first process exits after SQLite rejects a copy. The second verifies the recovered card, clears another pending copy, and checks that only the next new copy appears. The `Clipboard save failed` messages come from deliberate failures in the test database.

The full Sheet check sends AppKit events to the test app and invokes its text input client for marked text. It presses **Cancel** and **Retry Saving** in the native alert. The PNG argument saves the initial view and a second image ending in `.save-failure.png`. Omit the path to skip both captures.

The bundle test requires Python 3. It opens the Sheet via a directory argument and via `WDROP_DATA_DIRECTORY`, then opens management and settings. Each launch checks read-only database access and verifies that the pending files and database contents stay intact.

### Interface functional icons

All interface functional icons (GPUI on macOS/Windows/Linux, macOS AppKit native views and the SwiftUI image preview controls) share the bundled SF Symbols SVG catalog in `wdrop-icons/symbols/`, embedded in `wdrop-platform-api::symbols`. The legacy SF Symbol names used in call sites are mapped to the catalog's current names via `ALIASES`.

Add or refresh icons from the repository root (never hand-edit the generated tables in `symbols.rs` or `wdrop/Shared/SharedSymbolImage.swift`):

```sh
python3 Scripts/sync-symbols.py <symbol.name> [<another.name> ...]
cargo test --locked -p wdrop-platform-api -p wdrop-ui --lib symbol
```

See `Design/Icons/UI_ICON_GUIDELINES.md` and `docs/adr/0002-shared-interface-icons.md` for sizing, weight, state and licensing notes.

Run the following optional checks individually. The APFS test mounts and ejects a temporary image. The login test registers and unregisters a uniquely named test app. The bridge test uses the installed Swift helper with an isolated socket and a temporary application support directory.

```sh
cargo test --locked -p wdrop-persistence --test mounted_volume -- --ignored
Scripts/test-rust-login-item.sh
Scripts/test-agent-bridge.sh /Applications/wdrop.app/Contents/MacOS/wdrop-mcp
```

The following checks use an unlocked desktop and Accessibility permission. The paste test posts ⌘V to a disposable receiver that reads a private pasteboard. The drag tests move the pointer between fixture windows. The receiver checks the original selection, caret, rejected drops, Shelf removal and undo. The secure-input and permission changes are simulated.

```sh
WDROP_PASTE_NATIVE=1 WDROP_TEST_DRAG_OUT=1 Scripts/test-rust-paste.sh
swiftc -swift-version 6 Scripts/RegressionTests/RustFilePromise.swift -o .build/rust/PromiseProvider
cargo run --locked -p wdrop-ui --features native-smoke --example native_drop -- .build/rust/PromiseProvider
```

To exercise the management window and settings pages against temporary data and isolated preferences, run both appearance cases:

```sh
cargo run --locked -p wdrop-ui --features native-smoke --example native_management -- .build/rust/management-zh
cargo run --locked -p wdrop-ui --features native-smoke --example native_management -- .build/rust/management-en en
```

The example exercises management navigation, filters, selection, Recently Deleted actions, all ten settings routes, selected preference changes, the history-clear confirmation, and reopening at the last settings page. It writes screenshots to the supplied directory. It does not compare every control with a Swift screenshot or exercise a real Agent client. See the [migration checklist](RUST_MIGRATION_ACCEPTANCE.md) for the remaining visual and platform checks.

## Compare app windows offline

Use an unlocked desktop for capture and Python 3 with Pillow for comparison. The example uses a temporary store. Run each appearance and language combination separately.

```sh
cargo run --locked -p wdrop-ui --features native-smoke --example native_visual -- .build/rust/visual/rust-zh-Hans-Dark Dark -AppleLanguages '(zh-Hans)'
python3 Scripts/rust-visual/test_compare.py
python3 Scripts/compare-rust-visual.py /path/to/references .build/rust/visual .build/rust/diff --variant zh-Hans-Dark
python3 Scripts/compare-rust-visual.py /path/to/references .build/rust/visual .build/rust/diff-compact --variant zh-Hans-Dark --compact
```

Use `swift-zh-Hans-Dark/screens/general.png` and `rust-zh-Hans-Dark/general.png` for the normal size. Both paths have a `compact/` subdirectory for settings at 975 × 480 pt. The Rust fixture also captures its 760 × 480 minimum. The first argument can be a Swift reference manifest. The default compares 25 screens across English and Simplified Chinese in Light and Dark appearances. Use `--screen OnboardingDisk --screen OnboardingGranted` for the additional first-run steps.

Each output directory contains `report.json` and maximum-channel difference images. Exit 2 indicates missing or invalid input. Exit 0 indicates completed measurement. With `--exact`, differences and unmatched areas return 1.
