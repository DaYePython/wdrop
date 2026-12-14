# Rust migration acceptance checklist

Use the Swift app and `.github/assets/{en,zh}/` images as behavior and visual references. Record macOS version, display geometry, locale, appearance, Accessibility state, source app and fixture data for each manual test.

## Build and native checks

The native checks ran on macOS 27.3, Apple silicon, Simplified Chinese, dark appearance, and a 2560 × 316 pt Sheet at 2× scale. The example uses five sample cards and a private pasteboard. It sends events within the test app. It does not require Accessibility access or send paste events to another process. See [Run the checks](README.rust.md#run-the-checks) for commands.

The management checks ran on the same Mac in Chinese dark and English light appearance. They captured the manager and every settings route at 1120 × 720 pt, then checked the compact settings window at 760 × 480 pt. Native AppKit events ran inside the test app against temporary databases and isolated preferences.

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
- [ ] Check recovery after process termination during a migration or file move. Add later migrations when the Swift schema advances beyond v19.
- [x] Stage raw formats and file references in `clipboard-pending`. Restrict directories to mode `0700` and files to `0600`. Discard incomplete `.writing` directories on recovery.
- [x] Exit a child process after a rejected insert and again in a separate test after a committed save. Reopen twice without duplicating the original or replaying a copy that now belongs to a pinned item.
- [x] Recover Swift v1 fixtures with native color data, rich text, preview and sensitive flags, a file stack, and a bookmark created before a rename. `Scripts/test-rust-storage-parity.sh` generates these fixtures with Swift `Codable`.
- [x] Exercise full and ranged clears during recovery. Check Unix timestamps, time zone offsets, and the inclusive millisecond boundary across SQLite, disk, and memory. A damaged manifest blocks a ranged clear. A full clear can remove it.
- [x] Prune expired sensitive copies despite a blocked save. Retain one copy in memory if the pending directory cannot be written. Check that a failed receipt insert rolls back the save.
- [x] Recover the next queued copy when a committed capture has a receipt but its payload file is missing.
- [x] Retry from **Settings → Clipboard** with recording disabled and a manual pause active. Verify that the warning disappears, the copy is saved once and the manual pause remains active.
- [ ] Preserve `blobs`, thumbnails, outbox, backups and SetAside layout.
- [ ] Match item CRUD, content hashing, file rollback, stacks, collections, recently deleted and reference health.
- [x] Match secret recognition, card-number Luhn validation and 100,000-character Unicode truncation.
- [x] Match short/long search-term split, AND composition, literal wildcard handling and source/OCR fields against Swift examples.
- [x] Port active-zone, recently-deleted and collection scopes, filters, explicit sorting, count/offset pagination and same-member stack filtering to the read-only Rust query API.
- [x] Query v11/v18/v19 fixture schemas using the FTS columns and representation-size structures present in each version.
- [x] `Scripts/test-rust-search-parity.sh` compares 22 Swift and Rust cases for ranking, category names, scopes, filters, facets, sort order, previews, and pagination.
- [x] Verify facet counts, search highlights, and excerpts outside the initial card preview.

## macOS platform behavior

- [ ] Menu-bar icon, menu sections, right-click and drag target.
- [ ] User-configurable global shortcuts, default key-down timing and shortcut suppression while menus are open.
- [ ] Pointer-display placement, status level, Dock overlap, Spaces and full-screen behavior.
- [x] Verify that another app remains frontmost when the Sheet becomes key and after dismissal.
- [ ] Verify the original app's insertion point after dismissal with a physical keyboard.
- [x] Use a private `NSPasteboard` to capture and replay HTML and long UTF-8 text across two items. Verify format order, deduplication, self-write suppression, and file URL order.
- [x] Replace the private pasteboard contents during loading and again after dismissal. Verify cancellation at both points and preservation of the newer copy.
- [x] Exercise the copy-only path with a private pasteboard. Read the localized guidance from the native menu bar button and verify that it clears after three seconds.
- [x] Ignore concealed, transient, auto-generated, and excluded source markers. Skip changes made while paused.
- [x] Run `native_sheet --clipboard-restart` with two GPUI processes and a private pasteboard. Verify the recovered card, original HTML and text, source, cleanup, and new capture after a clear.
- [x] Exercise **Cancel** and **Retry Saving** in the attached AppKit alert. On the 1920 × 316 pt Chinese Sheet, the warning appears beside search and the tabs stay centered. The GPUI test also retries with recording off and preserves a manual pause.
- [x] Exercise clipboard age, sensitive age, undo period, count, and total size limits. Preserve pinned items and source files.
- [ ] Verify automatic paste into a separate receiving app, including focus timing, target changes, secure input, and Accessibility permission changes.
- [ ] NSPasteboard text, RTF, HTML, URL, image, color and file representations.
- [ ] Verify foreground app exclusions during rapid switching and sleep and wake behavior.
- [ ] Drag-shake monitoring, drag operation, promises, Finder Services and status-item drops.
- [ ] File bookmarks, external disks, relocation, trash, restore, cancellation and interrupted moves.
- [ ] Vision OCR, PDF/text extraction, optional link metadata and classification disclosure/network behavior.
- [ ] Keychain API key access, login item, Sparkle verification and install, MCP socket/helper protocol and permissions.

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
- [ ] Verify all card sizes and last-tab behavior with the signed app on multiple displays.
- [ ] Verify search focus, direct typing, IME, Tab and arrow navigation, selection and every Sheet shortcut in a live session.
- [ ] Card menu, stacks, pinning, copy/paste, deletion, undo, Quick Look, text/rich-text editing and image zoom.
- [ ] Drop Mode targets, copy/reference/cut semantics, progress, cancellation and collection assignment.
- [ ] Compare every management and settings label, default and redirect against the matching Swift screen. Native checks exercise routes and selected setting changes but do not compare every control contract.
- [ ] Onboarding and Accessibility guide with exact localized strings and macOS permission routing.
- [ ] Agent approval, access restrictions, session revocation, read/write tools and MCP client setup against signed clients. The helper bundle smoke test checks only the isolated disabled and no-consent paths.

## Visual comparison

- [ ] Sheet Clipboard, Shelf, Library and Drop Mode.
- [ ] Management grid, list, sidebar, inspector and storage view.
- [x] Capture General, Sheet, Clipboard, Shelf and Library, Storage, Privacy, Classification, Categories, Models and Agent Access settings in Chinese dark and English light appearances. Screenshots are in `.build/rust/management-zh/` and `.build/rust/management-en/`.
- [ ] Compare every captured manager and settings screen pixel by pixel with matching Swift references. The current run checked that pages render distinctly and controls remain within the compact layout; it did not complete a full image-diff review.
- [ ] Empty states, paused/error states, single/multiple selection, context menus and confirmation panels.
- [ ] English and Simplified Chinese, dark and light appearances, reduced motion and larger text.
- [ ] Multi-display placement, different menu bar/Dock geometry, full-screen apps and macOS 14/15/26.

## Known differences and remaining platform checks

- The development bundle uses ad-hoc signing because no Apple development identity is configured on this Mac. Swift Agent client-identity checks and Accessibility permission flows need a correctly signed build for acceptance.
- Automatic paste into another app, physical keyboard input, and live IME candidate selection remain unverified. Native smoke tests send events to the test app and use a private pasteboard.
- The About page disables update checks because the development build has no update feed. Sparkle installation and update verification remain on the checklist.
- AI classification and category suggestions need provider credentials and explicit consent. UI routes and deterministic database eligibility are covered, but live provider requests are not.
- The helper smoke test verifies the signed helper bundle, MCP ping, disabled Agent state, disabled link metadata, and EOF. It does not verify the full signed-client approval lifecycle.
