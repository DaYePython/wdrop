# GPUI window probe

This isolated macOS probe checks GPUI `0.2.2`'s `WindowKind::PopUp` path,
which creates an `NSPanel` and includes AppKit's nonactivating style bit at
initialization. It also verifies that objc2 can access the backing `NSWindow`
and configure its level, collection behavior, titlebar style, and key state.

Run it from the repository root with:

```sh
cargo run --manifest-path rust-app/probes/gpui-window/Cargo.toml
```

The probe opens a centered popup panel with `focus: false` and `show: true`.
It strips the title, close, and full-size-content-view style bits, hides title
visibility, sets the status-bar level, joins all Spaces, supports full-screen
auxiliary display, ignores normal window cycling, stays visible on deactivation,
and cannot be moved. In GPUI's root-view callback it then directly calls
`makeKeyAndOrderFront` without calling `App::activate`, and logs `NSApplication`
active state, the frontmost process bundle ID/PID, the probe PID, and whether the
panel became key. It logs process activation state again two seconds later.

## Current machine result

On the test run, `NSWorkspace.frontmostApplication` remained `app.codeg`
(PID 89498) while `NSApplication.isActive()` changed from `false` to `true` as
the panel became key. The panel reported `isKeyWindow() == true`. This shows
that `makeKeyAndOrderFront` on the nonactivating panel can transfer key-window
status while preserving another process as frontmost, but GPUI's NSApplication
still reports active. Whether actual text input is routed to the panel while
another process owns the menu bar still requires an interactive input test.

The AppKit style mask was `NSWindowStyleMask(32897)` at creation and
`NSWindowStyleMask(128)` after removing the title-related bits. The panel
remained visible in the screenshot-free CUA environment, but a screenshot could
not be captured in this session, so visual/titlebar appearance is not yet
verified. AppKit accepted the post-creation `setStyleMask` call and the runtime
mask was borderless plus nonactivating. GPUI initializes its window with a
`GPUIView` as the first responder, so stripping the titled style did not remove
the content view or GPUI responder setup according to the observed key-window
state. This still needs visible UI verification before using it for the Sheet.

## Limitations

- `WindowKind::PopUp` sets the nonactivating panel style at initialization, but
  GPUI also initializes it with `NSTitledWindowMask` (and full-size content
  view when `titlebar: None`). The probe removes those bits after initialization.
  AppKit permits a style-mask update, but GPUI does not offer a native option for
  constructing a borderless `NSPanel` with exactly wdrop's style mask.
- The activation test indicates that AppKit may keep the other app frontmost
  while making this panel key. GPUI's own app activation flag becomes true, so
  equivalence with wdrop's nonactivating `NSPanel` lifecycle is not established.
- It does not add a menu-bar status item, global shortcuts, Finder Services,
  clipboard monitoring, drag/drop, accessibility permission flow, or automatic
  paste. Those remain separate platform tests.
