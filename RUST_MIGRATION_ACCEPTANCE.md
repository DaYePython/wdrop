# Rust migration acceptance checklist

Use the Swift app and `.github/assets/{en,zh}/` images as behavior and visual references. Record macOS version, display geometry, locale, appearance, Accessibility state, source app and fixture data for each manual test.

## December 19 Agent, MCP and intelligence acceptance

Tested commit `a8eb9d2` with the test isolation correction now recorded in `7a28f74`, in `codex/windows-desktop-prototype`, on Apple M4 and macOS 27.3 build 26C5047e. The single display reported 5120 × 2880 pixels and a 2560 × 1440 logical desktop at 144 Hz. Management fixtures used Simplified Chinese dark and English light appearances. The interactive packaged fixture used English dark appearance and a temporary writable store under `/tmp/wdrop-native-acceptance.OBLUi8/`. It used a copied, ad hoc signed bundle with a unique acceptance bundle identifier.

Real model integration passed through the user-supplied local Magpie gateway. Desktop acceptance remains incomplete because the packaged Keychain workflow required system authorization and the latest Sheet focus check failed.

| Check | Observed result |
| --- | --- |
| Locked workspace check with all targets and features, workspace build, formatting and diff checks | Passed. The build reports an unused `last_os_error()` return in `management/agent/bridge.rs` and future incompatibilities in `block` and `proc-macro-error2`. |
| Locked workspace tests with all features | Passed after the test isolation correction. Cargo output reports 351 passes and two ignored tests across suites, including isolated child-process output. |
| Agent, IPC, protocol and MCP script | Passed 49 tests, including real helper standard input/output, Unix socket transport, cancellation and revocation fixtures. |
| Swift/Rust compatibility | Passed 22 search cases and storage interoperability through GRDB v19, including Swift v1 pending clipboard fixtures. |
| Development app packaging | Passed ad hoc signature verification, packaged MCP ping, seven read-only launches, Finder service resources and all three Sheet heights at level 25. |
| Native management examples | Passed Chinese and English runs through all ten settings routes, navigation, filtering, selection, restore, confirmation and last-page reopening. Captures are in `.build/rust/management-{zh,en}/`. |
| Two-process clipboard recovery | Passed staged-copy recovery, rich-text ordering, source preservation and exclusion of cleared or paused copies. |
| Interactive packaged Agent access | Enabled through the disclosure UI. A Python client launched the bundled helper, received the native unverified/session approval card, and completed `add_to_shelf`, `search_items` and `list_collections` after approval. The settings page displayed all three completed activity entries. The helper exited with status 0 on EOF. |
| Native Vision OCR | The packaged app processed a synthetic PNG. SQLite contained `WDROP OCR ACCEPTANCE 2026` in `recognizedText`, and an FTS query returned the fixture. |
| Responses integration with local HTTP fixture | `model_probe` passed model discovery, Responses and Chat connection checks, classification, bilingual category search, suggestion adoption, reclassification, revocation and audit. A second run injected HTTP 503 after 3/13 trial items. Resuming completed the trial, matched eight recipes with zero overlap among five controls, and reclassified all eight accepted items. Output is in `.build/rust/model-probe-dec19.log`. |
| Real model through local Magpie gateway | Passed against `http://127.0.0.1:3567/v1` using `auto/deepseek-v4-flash`. The gateway listed 133 models and returned `group/auto-deepseek-v4-flash` for Responses, Chat Completions and Responses classification connection checks. The probe discovered eight MCP tools, approved its first write, classified the invoice, searched built-in, renamed and bilingual category names, and tried suggestions on 13 items. The real model proposed 食谱与烹饪, matched eight items with zero overlap among five controls, and reclassified all eight after adoption. MCP queries, revocation and denial audit passed. Output is in `.build/rust/model-probe-magpie-dec19.log`. The previous environment-configured gateway had returned HTTP 401. |
| Packaged model settings and Keychain | Responses provider selection and separate server-address editing worked. Saving a synthetic key triggered SecurityAgent authorization and timed out in desktop automation. CLI-preseeded synthetic credentials did not appear configured in the subsequent observed model page. End-to-end key save/load and connection testing remain open. |
| Latest native Sheet focus check | Failed before input checks. The panel reported `visible=false`, `key=false`, `nonactivating=true` and preserved foreground. RustDesk was frontmost in the logged-in console session. This run leaves Sheet focus and subsequent physical-input acceptance open. |

The initial parallel UI test run failed three menu tests. `status_menu_follows_classification_queue_and_preferences` left classification enabled in the shared smoke preference suite, which added a Recategorize entry to other tests' menus. Running the affected tests individually and the UI suite serially passed. The correction uses the existing isolated fixture process and clears the classification preference keys. Both the parallel UI suite and full workspace suite passed afterward.

On December 20, the packaged app opened a temporary directory passed on the command line in read-only mode. With no window requested, the process stayed alive and the Sheet stayed hidden. The bundle checks passed for explicit `WDROP_OPEN_WINDOW` values of `sheet`, `management` and `settings`.

The Rust app stores AI model API keys in plain text in its preferences. The Models page and classification queue use the same provider-specific entries. Users with keys in macOS Keychain must enter them again. The native management smoke opened all ten settings pages, including Models, without a Keychain prompt. The bundle checks passed with a read-only store.

The interactive desktop fixture and failure-injection probe used synthetic items and a local model-response server. The later Magpie probe sent synthetic items to the real model through the user-supplied local gateway, using a temporary database and the API key supplied through standard input. Its first classification pass left two recipe items without a category. All eight recipe items passed the suggestion trial and were assigned the adopted category. The production Swift store was outside the fixture. The development preference domain was backed up before interactive testing and restored afterward, with a decoded property-list equality check. The two acceptance-specific Keychain accounts were removed. Interactive suggestion resume, packaged client revocation, physical keyboard/IME input and Team ID signed approval persistence remain pending.

## Build and native checks

The December 16 run used macOS 27.3 on Apple silicon, one 1920 × 1080 display at 1× and temporary fixture stores. The workspace suite passed 242 tests including doctests, counting each isolated child test once. Both opt-in tests passed separately on a temporary APFS volume and a Swift extraction fixture. See [Run the checks](README.rust.md#run-the-checks).

The default Sheet test uses in-process AppKit events. The opt-in paste and drag tests use separate AppKit processes and synthetic input. The paste receiver reads only a private pasteboard. The packaged app passed seven read-only launches, including three explicit card sizes. Earlier measurements at 2560 × 1440 and 2× predate the icon changes.

- [x] `cargo fmt --all -- --check`
- [x] `cargo test --workspace --all-features`
- [x] `cargo build --workspace`
- [x] `Scripts/build-rust-app.sh` assembles an ad-hoc signed app with a separate bundle identifier.
- [x] SQLite compatibility probe against a backup of the local Swift database. The report found GRDB migrations v1-v19 and FTS5.
- [x] Verify Rust reads recent Clipboard records from the copied database.
- [x] Verify missing database and newer-schema errors fail closed.
- [x] Verify the read-only SQLite connection rejects a write.
- [x] Verify sensitive Clipboard entries render as “Sensitive content”.
- [x] Match the Swift medium-card dimensions, header/footer heights, full-display width and panel height in layout constants.
- [x] Launch the development app from a copied Swift database. Quartz reported a visible 1920×316 pt primary-display window at status level, while the production database timestamp and size stayed unchanged.
- [x] GPUI panel probe kept another process frontmost when its NSPanel became key. `NSApplication.isActive()` became true.
- [x] Verify stored SHA-256 fingerprint vectors match Swift.
- [x] Verify SQL search covers short/long terms, AND composition, ASCII case-insensitive matching, literal SQL wildcards, source-app and OCR fields.
- [x] GPUI search control implements UTF-16 selection ranges, marked text, caret and mouse selection; Sheet subscribes to query and card-navigation events.
- [x] `native_sheet` verifies direct typing, Command-F replacement, Tab, Escape, hide, and reopen with AppKit key events. The GPUI view receives text while another app stays frontmost.
- [x] After reopening, the native text input client accepts marked text, commits Chinese text and an emoji once, and reports the correct UTF-16 caret position.
- [ ] Verify physical keyboard input and candidate selection in a live IME session.
- [x] Compare the captured Sheet with `.github/assets/zh/sheet-clipboard.webp` at 2×. The screenshot has wider tabs. The current `SheetTabBar.swift` uses natural label widths. The GPUI layout test checks centering with search open and a long collection name.
- [x] Compare the English `native_sheet` capture with `.github/assets/en/sheet-clipboard.webp` at 2× in dark mode. Both panels are 316 pt high with 196 × 224 pt medium cards. The 2560 pt Rust panel has five sample cards. The 1488 pt reference shows seven full cards, wider tabs, a Category filter and a More menu. GPUI follows the current `SheetTabBar.swift` layout with centered, natural-width labels capped at 160 pt.

## Data and business logic

- [x] Model all Swift UserDefaults key names and registered defaults without reading real user preferences.
- [x] Read the development preferences for the opening tab, card size, language, recording policy, and paste ordering. Save the last tab on dismissal.
- [x] Observe clipboard policy changes while the app is running. Verify settings values and immediate recorder behavior in isolated preference tests.
- [x] Read GRDB `grdb_migrations` identifiers and reject versions newer than v19.
- [x] `Scripts/test-rust-storage-parity.sh` checks that Swift accepts a Rust database without a schema reset. Both apps read and deduplicate each other's data, including original file URL paths. Swift verifies bookmarks, file and directory hashes, and collection membership.
- [x] Upgrade a v18 fixture to v19 with a backup of committed WAL data. Roll back a failed migration, retry, and reject future or invalid migration histories before writing.
- [x] On failed file import, restore the previous database state, remove new blobs, and keep shared blobs and the original files.
- [x] Create and maintain only the default `wdrop-rust-dev` store. `Scripts/test-rust-bundle.sh` checks the signed app, status-level window, read-only file descriptors, and unchanged data with a command-line directory or `WDROP_DATA_DIRECTORY`.
- [x] Recover a killed v18 migration and interrupted moves on both sides of the SQLite commit. The compatibility boundary is GRDB v19.
- [x] Stage raw formats and file references in `clipboard-pending`. Restrict directories to mode `0700` and files to `0600`. Discard incomplete `.writing` directories on recovery.
- [x] Exit a child process after a rejected insert and again in a separate test after a committed save. Reopen twice without duplicating the original or replaying a copy that now belongs to a pinned item.
- [x] Recover Swift v1 fixtures with native color data, rich text, preview and sensitive flags, a file stack, and a bookmark created before a rename. `Scripts/test-rust-storage-parity.sh` generates these fixtures with Swift `Codable`.
- [x] Exercise full and ranged clears during recovery. Check Unix timestamps, time zone offsets, and the inclusive millisecond boundary across SQLite, disk, and memory. A damaged manifest blocks a ranged clear. A full clear can remove it.
- [x] Prune expired sensitive copies despite a blocked save. Retain one copy in memory if the pending directory cannot be written. Check that a failed receipt insert rolls back the save.
- [x] Recover the next queued copy when a committed capture has a receipt but its payload file is missing.
- [x] Retry from **Settings → Clipboard** with recording disabled and a manual pause active. Verify that the warning disappears, the copy is saved once and the manual pause remains active.
- [x] Preserve `blobs`, thumbnails, outbox, backups and SetAside layout.
- [x] Verify CRUD, content hashing, file rollback, stacks, collections, recently deleted and reference health with the mutation fixtures.
- [x] Match secret recognition, card-number Luhn validation and 100,000-character Unicode truncation.
- [x] Match short/long search-term split, AND composition, literal wildcard handling and source/OCR fields against Swift examples.
- [x] Port active-zone, recently-deleted and collection scopes, filters, explicit sorting, count/offset pagination and same-member stack filtering to the read-only Rust query API.
- [x] Query v11/v18/v19 fixture schemas using the FTS columns and representation-size structures present in each version.
- [x] `Scripts/test-rust-search-parity.sh` compares 22 Swift and Rust cases for ranking, category names, scopes, filters, facets, sort order, previews, and pagination.
- [x] Verify facet counts, search highlights, and excerpts outside the initial card preview.

## macOS platform behavior

- [x] Check menu bar icon, menu sections, click handling and status drop host using the native fixtures.
- [x] Test shortcut registration, duplicates, restoration, key-down handling and menu suppression with platform tests and AppKit fixtures.
- [x] Verify the signed app on the pointer display at status level 25. All three heights (280, 316, 362 pt) spanned 1920 pt and aligned to the bottom edge across the Dock.
- [x] Verify that another app remains frontmost when the Sheet becomes key and after dismissal.
- [ ] Verify the original app's insertion point after dismissal with a physical keyboard.
- [x] Use a private `NSPasteboard` to capture and replay HTML and long UTF-8 text across two items. Verify format order, deduplication, self-write suppression, and file URL order.
- [x] Replace the private pasteboard contents during loading and again after dismissal. Verify cancellation at both points and preservation of the newer copy.
- [x] Exercise the copy-only path with a private pasteboard. Read the localized guidance from the native menu bar button and verify that it clears after three seconds.
- [x] Ignore concealed, transient, auto-generated, and excluded source markers. Skip changes made while paused.
- [x] Run `native_sheet --clipboard-restart` with two GPUI processes and a private pasteboard. Verify the recovered card, original HTML and text, source, cleanup, and new capture after a clear.
- [x] Exercise **Cancel** and **Retry Saving** in the attached AppKit alert. On the 1920 × 316 pt Chinese Sheet, the warning appears beside search and the tabs stay centered. The GPUI test also retries with recording off and preserves a manual pause.
- [x] Exercise clipboard age, sensitive age, undo period, count, and total size limits. Preserve pinned items and source files.
- [x] Post a targeted ⌘V to an AppKit receiver using a private pasteboard. Verify the original selection, final caret, target switches, reopening, cancellation and focus after both save-alert actions.
- [x] Capture and replay text, RTF, HTML, URL, image, color and file representations on a private pasteboard.
- [x] Exercise source exclusions, pause and resume, lock and wake notifications using controlled events.
- [x] Exercise Finder service selectors, packaged menu translations, status drops, ordinary file URLs and the named drag board. A synthetic mouse shake during an AppKit drag fired the monitor once.
- [x] Receive two promised attachments in order from a separate AppKit process. Check the saved Shelf bytes after the provider exits. Partial delivery retains valid files and reports missing ones.
- [x] On a disposable APFS disk image, follow a renamed bookmark, cancel a cross-volume move, eject, retry a committed journal with system Trash, remount and restore beside a replacement file.
- [x] Verify Swift OCR, PDF and text extraction via Rust Library previews. Provider fixtures exercise disclosure, consent and withdrawal.
- [x] Verify isolated Keychain accounts, denial fixtures and Agent scope, activity, revocation, suspension and EOF. The signed Swift reference passed 12 bridge and seven MCP protocol tests with isolated application support directories.

## Clipboard recovery differences and limits

Rust stages each supported copy on disk. Swift keeps up to 64 MiB of queued payloads in memory before spilling to disk. Rust can read Swift v1 pending snapshots. Rust writes its own manifest in the development store. The Swift app cannot read that manifest. Neither app can recover a copy that never reached disk.

macOS bookmarks followed a renamed file in both tests. When a different file occupied the old path, macOS 27.3 resolved the stale bookmark to that replacement in both Swift and Rust. The recorder keeps the original bookmark and copied path. File identity after path reuse still needs a separate policy.

## Pages and interactions

- [x] Exercise Clipboard, Shelf, Library, collection filters, recently deleted items, stack navigation, and ordered selection in GPUI tests.
- [x] Verify Command-C, Return, and Command-1 with the private pasteboard. Check mixed selection order, full text, and stale card IDs in the persistence tests.
- [x] Open the independent management window from the Sheet shortcut and status menu. Switch between content and settings while preserving each area's navigation state.
- [x] Exercise Library, collection, category, Recently Deleted, and Clipboard History routes. Verify grid and list layouts, filtering, inspection, restore, deletion, search, and selection.
- [x] Exercise all ten settings routes in Chinese dark and English light appearances. Verify shortcut recording and duplicate rejection, preference changes, history-clear confirmation, storage totals, and last-page restoration after closing the window.
- [x] Verify the largest-item storage row opens the item preview and a deleted item can be restored. The GPUI settings test uses a temporary database.
- [x] Verify all three sizes and last-used Library via synthetic AppKit events. Check the signed bundle geometry separately.
- [x] Verify search focus, direct typing, marked text, Tab, arrows and selection in the native Sheet fixture.
- [x] Exercise card menus, stacks, pinning, copy and paste, deletion, undo, Quick Look, text and RTF editing and image zoom.
- [x] Check Drop Mode targets, copy, reference, cut, progress, cancellation and collection assignment. A second app accepted and rejected Shelf drags. The test checked both preference settings and ⌘Z after reopening.
- [x] Verify all ten settings routes and selected live effects. All 186 English and 735 Simplified Chinese string entries in the installed Swift app matched the packaged Rust catalog. Both Finder menu catalogs matched.
- [x] Verify the Swift 1.4.3 first-run sequence, independent skips, simulated permission outcomes and restart at tips. A trusted launch starts at the optional Full Disk Access step.
- [x] Use `SMAppService` in a fresh ad hoc signed test bundle. The observed state went from Disabled to Enabled to Disabled. Unit tests also cover approval and failed removal.
- [x] Run the local Sparkle 2.10.1 feed through scheduled checks, skip, reminder, cancel, tamper rejection, suspension denial and installation. The development bundle reports an unavailable feed.

## Visual comparison

The installed Swift app is 1.4.3 build 33. Its helper and host share a verified Team ID. The migration checkout contains Swift 1.4.2. The reference build used tag `v1.4.3` (`21f7dd0`) with extra debug commands for window placement, Drop Mode and inspector selection. All final references were visible and unobscured. The GPUI example captured the same two Clipboard and seven Library samples in English and Simplified Chinese, in light and dark appearances.

| Capture set | Pairs measured | Equal dimensions | Pairs with pixel changes |
| --- | ---: | ---: | ---: |
| Sheet including Drop Mode, manager, inspector, editor, first-run introduction and ten settings pages | 100 | 96 | 100 |
| Ten compact settings pages | 40 | 40 | 40 |
| Full Disk Access and tips | 8 | 8 | 8 |

The main panel measured 1920 × 316 pt, the manager 1120 × 720 pt and onboarding 440 × 488 pt. After switching to list view, the Swift manager rendered at 975 × 480 pt for a requested 760 × 480. The comparison used the observed 975 pt width on both sides. GPUI also captured its 760 × 480 minimum separately. The editor measured 560 × 464 in Swift including its outer transparent margin and 480 × 410 in GPUI. The comparator records unmatched areas separately and compares raw RGBA at the common scale from the top left.

The reviewed differences include translucent Sheet and Drop Mode surfaces, editor chrome, table selection color, action labels, timestamps, permission state and the disabled development updater. The GPUI-only captures include pause, error, context menus, masked and revealed content and confirmation. The local reports are under `.build/rust/acceptance-dec16/final/` in `comparison`, `comparison-compact` and `comparison-intro`.

The 1× Simplified Chinese dark selection bar originally used AppKit-native SF Symbols. (Interface functional icons have since been unified across macOS, Windows and Linux onto one bundled SF Symbols SVG catalog; see `docs/adr/0002-shared-interface-icons.md` and `Design/Icons/UI_ICON_GUIDELINES.md`.) With the same 26 px crops and a contrast threshold of 24, the folder badge grew from 13 × 9 to 17 × 12 px and the copy glyph's vertical offset fell from +1.5 to 0 px. The Dock comparison used 76 × 76 px crops of the running apps. The new bundle uses the Swift Icon Composer artwork and explicitly installs its ICNS image.

## Remaining platform checks

- [ ] Verify physical keyboard shortcuts, live IME candidate selection, secure input and actual Accessibility permission changes. Permission revocation and secure input were simulated. Verify the live guide and every remaining external settings effect.
- [ ] Verify physical drive removal and reconnection, Finder menu discovery, human drag-shake, physical sleep and wake. AppKit logged sandbox extension diagnostics during file URL and login-item tests. File contents and login state passed the assertions.
- [ ] Verify first-use approval, persisted limits and revocation in a Team ID signed Rust app with matching helpers. The signed Swift reference passed. The Rust build uses ad hoc signing and the isolated Debug bridge attempt failed three Team ID prerequisites.
- [ ] Review the remaining pixel differences, Reduce Motion, larger text and 2× icon rendering. Compare multiple physical displays, Spaces, side Dock placement and macOS 14, 15 and 26. An earlier run observed the Sheet above a full-screen host.
