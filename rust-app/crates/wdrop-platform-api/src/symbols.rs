//! Shared SF Symbols catalog and optical metrics for all platforms.
//!
//! SVG sources come from `https://sf-symbols.kainoanewton.com/symbols/<name>.svg`
//! and are stored in `wdrop-icons/symbols`. Run `Scripts/sync-symbols.py` to refresh.

pub const CATALOG_BASE_URL: &str = "https://sf-symbols.kainoanewton.com/symbols";

/// Reference point size of the exported SVG artwork.
pub const SVG_BASE_POINTS: f32 = 25.0;

static SYMBOLS: &[(&str, &[u8])] = &[
    ("accessibility", include_bytes!("../../../../wdrop-icons/symbols/accessibility.svg")),
    ("antenna.radiowaves.left.and.right", include_bytes!("../../../../wdrop-icons/symbols/antenna.radiowaves.left.and.right.svg")),
    ("app", include_bytes!("../../../../wdrop-icons/symbols/app.svg")),
    ("app.connected.to.app.below.fill", include_bytes!("../../../../wdrop-icons/symbols/app.connected.to.app.below.fill.svg")),
    ("app.dashed", include_bytes!("../../../../wdrop-icons/symbols/app.dashed.svg")),
    ("apple.terminal", include_bytes!("../../../../wdrop-icons/symbols/apple.terminal.svg")),
    ("archivebox", include_bytes!("../../../../wdrop-icons/symbols/archivebox.svg")),
    ("arrow.clockwise", include_bytes!("../../../../wdrop-icons/symbols/arrow.clockwise.svg")),
    ("arrow.trianglehead.2.clockwise", include_bytes!("../../../../wdrop-icons/symbols/arrow.trianglehead.2.clockwise.svg")),
    ("arrow.turn.up.right", include_bytes!("../../../../wdrop-icons/symbols/arrow.turn.up.right.svg")),
    ("arrow.up", include_bytes!("../../../../wdrop-icons/symbols/arrow.up.svg")),
    ("arrow.up.and.down", include_bytes!("../../../../wdrop-icons/symbols/arrow.up.and.down.svg")),
    ("arrow.up.forward.square", include_bytes!("../../../../wdrop-icons/symbols/arrow.up.forward.square.svg")),
    ("arrow.up.left.and.arrow.down.right", include_bytes!("../../../../wdrop-icons/symbols/arrow.up.left.and.arrow.down.right.svg")),
    ("arrow.up.to.line", include_bytes!("../../../../wdrop-icons/symbols/arrow.up.to.line.svg")),
    ("arrow.uturn.backward", include_bytes!("../../../../wdrop-icons/symbols/arrow.uturn.backward.svg")),
    ("checkmark", include_bytes!("../../../../wdrop-icons/symbols/checkmark.svg")),
    ("checkmark.circle.fill", include_bytes!("../../../../wdrop-icons/symbols/checkmark.circle.fill.svg")),
    ("chevron.down", include_bytes!("../../../../wdrop-icons/symbols/chevron.down.svg")),
    ("chevron.left", include_bytes!("../../../../wdrop-icons/symbols/chevron.left.svg")),
    ("chevron.left.forwardslash.chevron.right", include_bytes!("../../../../wdrop-icons/symbols/chevron.left.forwardslash.chevron.right.svg")),
    ("chevron.right", include_bytes!("../../../../wdrop-icons/symbols/chevron.right.svg")),
    ("chevron.up", include_bytes!("../../../../wdrop-icons/symbols/chevron.up.svg")),
    ("chevron.up.chevron.down", include_bytes!("../../../../wdrop-icons/symbols/chevron.up.chevron.down.svg")),
    ("clock", include_bytes!("../../../../wdrop-icons/symbols/clock.svg")),
    ("clock.arrow.trianglehead.counterclockwise.rotate.90", include_bytes!("../../../../wdrop-icons/symbols/clock.arrow.trianglehead.counterclockwise.rotate.90.svg")),
    ("clock.fill", include_bytes!("../../../../wdrop-icons/symbols/clock.fill.svg")),
    ("cpu", include_bytes!("../../../../wdrop-icons/symbols/cpu.svg")),
    ("curlybraces", include_bytes!("../../../../wdrop-icons/symbols/curlybraces.svg")),
    ("cursorarrow.motionlines", include_bytes!("../../../../wdrop-icons/symbols/cursorarrow.motionlines.svg")),
    ("desktopcomputer", include_bytes!("../../../../wdrop-icons/symbols/desktopcomputer.svg")),
    ("document", include_bytes!("../../../../wdrop-icons/symbols/document.svg")),
    ("document.on.clipboard", include_bytes!("../../../../wdrop-icons/symbols/document.on.clipboard.svg")),
    ("document.on.document", include_bytes!("../../../../wdrop-icons/symbols/document.on.document.svg")),
    ("dot.radiowaves.left.and.right", include_bytes!("../../../../wdrop-icons/symbols/dot.radiowaves.left.and.right.svg")),
    ("ellipsis", include_bytes!("../../../../wdrop-icons/symbols/ellipsis.svg")),
    ("exclamationmark.circle", include_bytes!("../../../../wdrop-icons/symbols/exclamationmark.circle.svg")),
    ("exclamationmark.triangle", include_bytes!("../../../../wdrop-icons/symbols/exclamationmark.triangle.svg")),
    ("exclamationmark.triangle.fill", include_bytes!("../../../../wdrop-icons/symbols/exclamationmark.triangle.fill.svg")),
    ("externaldrive", include_bytes!("../../../../wdrop-icons/symbols/externaldrive.svg")),
    ("eye", include_bytes!("../../../../wdrop-icons/symbols/eye.svg")),
    ("eye.slash", include_bytes!("../../../../wdrop-icons/symbols/eye.slash.svg")),
    ("film", include_bytes!("../../../../wdrop-icons/symbols/film.svg")),
    ("folder", include_bytes!("../../../../wdrop-icons/symbols/folder.svg")),
    ("folder.badge.minus", include_bytes!("../../../../wdrop-icons/symbols/folder.badge.minus.svg")),
    ("folder.badge.plus", include_bytes!("../../../../wdrop-icons/symbols/folder.badge.plus.svg")),
    ("folder.badge.questionmark", include_bytes!("../../../../wdrop-icons/symbols/folder.badge.questionmark.svg")),
    ("folder.fill", include_bytes!("../../../../wdrop-icons/symbols/folder.fill.svg")),
    ("gearshape", include_bytes!("../../../../wdrop-icons/symbols/gearshape.svg")),
    ("gearshape.2", include_bytes!("../../../../wdrop-icons/symbols/gearshape.2.svg")),
    ("gearshape.fill", include_bytes!("../../../../wdrop-icons/symbols/gearshape.fill.svg")),
    ("hand.raised", include_bytes!("../../../../wdrop-icons/symbols/hand.raised.svg")),
    ("hand.wave.fill", include_bytes!("../../../../wdrop-icons/symbols/hand.wave.fill.svg")),
    ("info.circle", include_bytes!("../../../../wdrop-icons/symbols/info.circle.svg")),
    ("internaldrive", include_bytes!("../../../../wdrop-icons/symbols/internaldrive.svg")),
    ("iphone", include_bytes!("../../../../wdrop-icons/symbols/iphone.svg")),
    ("key", include_bytes!("../../../../wdrop-icons/symbols/key.svg")),
    ("key.fill", include_bytes!("../../../../wdrop-icons/symbols/key.fill.svg")),
    ("laptopcomputer", include_bytes!("../../../../wdrop-icons/symbols/laptopcomputer.svg")),
    ("line.3.horizontal.decrease.circle", include_bytes!("../../../../wdrop-icons/symbols/line.3.horizontal.decrease.circle.svg")),
    ("line.3.horizontal.decrease.circle.fill", include_bytes!("../../../../wdrop-icons/symbols/line.3.horizontal.decrease.circle.fill.svg")),
    ("link", include_bytes!("../../../../wdrop-icons/symbols/link.svg")),
    ("list.bullet", include_bytes!("../../../../wdrop-icons/symbols/list.bullet.svg")),
    ("list.bullet.rectangle", include_bytes!("../../../../wdrop-icons/symbols/list.bullet.rectangle.svg")),
    ("lock", include_bytes!("../../../../wdrop-icons/symbols/lock.svg")),
    ("lock.fill", include_bytes!("../../../../wdrop-icons/symbols/lock.fill.svg")),
    ("lock.shield", include_bytes!("../../../../wdrop-icons/symbols/lock.shield.svg")),
    ("macwindow", include_bytes!("../../../../wdrop-icons/symbols/macwindow.svg")),
    ("magnifyingglass", include_bytes!("../../../../wdrop-icons/symbols/magnifyingglass.svg")),
    ("menubar.dock.rectangle", include_bytes!("../../../../wdrop-icons/symbols/menubar.dock.rectangle.svg")),
    ("menubar.rectangle", include_bytes!("../../../../wdrop-icons/symbols/menubar.rectangle.svg")),
    ("minus", include_bytes!("../../../../wdrop-icons/symbols/minus.svg")),
    ("minus.circle", include_bytes!("../../../../wdrop-icons/symbols/minus.circle.svg")),
    ("minus.magnifyingglass", include_bytes!("../../../../wdrop-icons/symbols/minus.magnifyingglass.svg")),
    ("network", include_bytes!("../../../../wdrop-icons/symbols/network.svg")),
    ("number", include_bytes!("../../../../wdrop-icons/symbols/number.svg")),
    ("paintpalette", include_bytes!("../../../../wdrop-icons/symbols/paintpalette.svg")),
    ("pause.circle.fill", include_bytes!("../../../../wdrop-icons/symbols/pause.circle.fill.svg")),
    ("pause.fill", include_bytes!("../../../../wdrop-icons/symbols/pause.fill.svg")),
    ("pencil", include_bytes!("../../../../wdrop-icons/symbols/pencil.svg")),
    ("photo", include_bytes!("../../../../wdrop-icons/symbols/photo.svg")),
    ("photo.fill", include_bytes!("../../../../wdrop-icons/symbols/photo.fill.svg")),
    ("pin", include_bytes!("../../../../wdrop-icons/symbols/pin.svg")),
    ("pin.fill", include_bytes!("../../../../wdrop-icons/symbols/pin.fill.svg")),
    ("plus", include_bytes!("../../../../wdrop-icons/symbols/plus.svg")),
    ("plus.magnifyingglass", include_bytes!("../../../../wdrop-icons/symbols/plus.magnifyingglass.svg")),
    ("power", include_bytes!("../../../../wdrop-icons/symbols/power.svg")),
    ("questionmark.app", include_bytes!("../../../../wdrop-icons/symbols/questionmark.app.svg")),
    ("questionmark.circle.fill", include_bytes!("../../../../wdrop-icons/symbols/questionmark.circle.fill.svg")),
    ("rectangle.on.rectangle", include_bytes!("../../../../wdrop-icons/symbols/rectangle.on.rectangle.svg")),
    ("rectangle.pattern.checkered", include_bytes!("../../../../wdrop-icons/symbols/rectangle.pattern.checkered.svg")),
    ("richtext.page", include_bytes!("../../../../wdrop-icons/symbols/richtext.page.svg")),
    ("scissors", include_bytes!("../../../../wdrop-icons/symbols/scissors.svg")),
    ("server.rack", include_bytes!("../../../../wdrop-icons/symbols/server.rack.svg")),
    ("shippingbox", include_bytes!("../../../../wdrop-icons/symbols/shippingbox.svg")),
    ("sidebar.trailing", include_bytes!("../../../../wdrop-icons/symbols/sidebar.trailing.svg")),
    ("slider.horizontal.3", include_bytes!("../../../../wdrop-icons/symbols/slider.horizontal.3.svg")),
    ("sparkles", include_bytes!("../../../../wdrop-icons/symbols/sparkles.svg")),
    ("square.and.arrow.up", include_bytes!("../../../../wdrop-icons/symbols/square.and.arrow.up.svg")),
    ("square.and.pencil", include_bytes!("../../../../wdrop-icons/symbols/square.and.pencil.svg")),
    ("square.grid.2x2", include_bytes!("../../../../wdrop-icons/symbols/square.grid.2x2.svg")),
    ("square.stack.3d.up", include_bytes!("../../../../wdrop-icons/symbols/square.stack.3d.up.svg")),
    ("tablecells", include_bytes!("../../../../wdrop-icons/symbols/tablecells.svg")),
    ("tag", include_bytes!("../../../../wdrop-icons/symbols/tag.svg")),
    ("tag.slash", include_bytes!("../../../../wdrop-icons/symbols/tag.slash.svg")),
    ("text.alignleft", include_bytes!("../../../../wdrop-icons/symbols/text.alignleft.svg")),
    ("text.document", include_bytes!("../../../../wdrop-icons/symbols/text.document.svg")),
    ("text.viewfinder", include_bytes!("../../../../wdrop-icons/symbols/text.viewfinder.svg")),
    ("textformat", include_bytes!("../../../../wdrop-icons/symbols/textformat.svg")),
    ("timer", include_bytes!("../../../../wdrop-icons/symbols/timer.svg")),
    ("trash", include_bytes!("../../../../wdrop-icons/symbols/trash.svg")),
    ("trash.fill", include_bytes!("../../../../wdrop-icons/symbols/trash.fill.svg")),
    ("tray", include_bytes!("../../../../wdrop-icons/symbols/tray.svg")),
    ("tray.and.arrow.down", include_bytes!("../../../../wdrop-icons/symbols/tray.and.arrow.down.svg")),
    ("tray.full", include_bytes!("../../../../wdrop-icons/symbols/tray.full.svg")),
    ("wand.and.sparkles", include_bytes!("../../../../wdrop-icons/symbols/wand.and.sparkles.svg")),
    ("waveform", include_bytes!("../../../../wdrop-icons/symbols/waveform.svg")),
    ("wifi", include_bytes!("../../../../wdrop-icons/symbols/wifi.svg")),
    ("wifi.slash", include_bytes!("../../../../wdrop-icons/symbols/wifi.slash.svg")),
    ("xmark", include_bytes!("../../../../wdrop-icons/symbols/xmark.svg")),
    ("xmark.circle.fill", include_bytes!("../../../../wdrop-icons/symbols/xmark.circle.fill.svg")),
];

static ALIASES: &[(&str, &str)] = &[
    ("arrow.triangle.2.circlepath", "arrow.trianglehead.2.clockwise"),
    ("arrow.up.arrow.down", "arrow.up.and.down"),
    ("checkerboard.rectangle", "rectangle.pattern.checkered"),
    ("clock.arrow.circlepath", "clock.arrow.trianglehead.counterclockwise.rotate.90"),
    ("doc", "document"),
    ("doc.on.clipboard", "document.on.clipboard"),
    ("doc.on.doc", "document.on.document"),
    ("doc.richtext", "richtext.page"),
    ("doc.text", "text.document"),
    ("terminal", "apple.terminal"),
    ("wand.and.stars", "wand.and.sparkles"),
];

/// SVG-coordinate ink bounds `[x, y, width, height]` and the native
/// medium-weight ink height per point at a 14 pt reference size.
static METRICS: &[(&str, [f32; 4], f32)] = &[
    ("accessibility", [0.0, 0.0, 25.44, 25.44], 1.018),
    ("antenna.radiowaves.left.and.right", [0.0, 0.0003, 26.06, 23.12], 0.95),
    ("app", [0.0, 0.0, 22.91, 22.91], 0.8571),
    ("app.connected.to.app.below.fill", [0.0, 0.0391, 21.94, 26.96], 0.95),
    ("app.dashed", [0.0, 0.0293, 22.91, 22.83], 0.8571),
    ("apple.terminal", [0.0, 0.0, 29.59, 22.96], 0.8571),
    ("archivebox", [0.0, 0.0293, 24.97, 22.95], 0.8571),
    ("arrow.clockwise", [0.0, 0.0, 22.06, 27.06], 1.0),
    ("arrow.trianglehead.2.clockwise", [0.0, 0.0, 25.44, 30.56], 1.01),
    ("arrow.turn.up.right", [0.0, 0.0, 23.6, 19.5], 0.7321),
    ("arrow.up", [0.0, 0.0, 18.91, 23.68], 0.8571),
    ("arrow.up.and.down", [0.0, 0.0, 15.37, 24.48], 0.95),
    ("arrow.up.forward.square", [0.0, 0.0, 22.96, 22.96], 0.8571),
    ("arrow.up.left.and.arrow.down.right", [0.0, 0.0, 23.88, 23.89], 0.95),
    ("arrow.up.to.line", [0.0, 0.0488, 18.91, 25.59], 1.036),
    ("arrow.uturn.backward", [0.0, 2.266, 23.68, 23.17], 0.9286),
    ("checkmark", [0.0, 0.5371, 21.32, 21.29], 0.7857),
    ("checkmark.circle.fill", [0.0, 0.0, 25.44, 25.44], 1.018),
    ("chevron.down", [0.0, 0.9277, 21.33, 12.03], 0.4464),
    ("chevron.left", [0.0, 0.0, 12.02, 21.31], 0.875),
    ("chevron.left.forwardslash.chevron.right", [0.0, 0.0311, 34.72, 23.72], 0.95),
    ("chevron.right", [2.852, 0.0, 12.02, 21.31], 0.875),
    ("chevron.up", [0.0, 0.0, 21.33, 12.03], 0.4464),
    ("chevron.up.chevron.down", [0.0, 0.0, 16.74, 24.03], 0.9107),
    ("clock", [0.0, 0.0, 25.44, 25.44], 1.018),
    ("clock.arrow.trianglehead.counterclockwise.rotate.90", [0.0, 0.0, 27.86, 25.44], 0.95),
    ("clock.fill", [0.0, 0.0, 25.44, 25.44], 1.018),
    ("cpu", [0.0, 0.0293, 24.79, 24.79], 0.9286),
    ("curlybraces", [0.0, 0.0195, 23.01, 26.08], 1.036),
    ("cursorarrow.motionlines", [1.66, 1.828, 24.03, 25.2], 1.018),
    ("desktopcomputer", [0.0, 0.8301, 29.63, 24.96], 1.018),
    ("document", [0.0, 0.0098, 20.97, 26.91], 1.0),
    ("document.on.clipboard", [0.0, 0.0, 25.59, 31.47], 1.25),
    ("document.on.document", [0.0, 0.0, 25.59, 31.47], 1.25),
    ("dot.radiowaves.left.and.right", [0.0, 0.0, 31.78, 22.36], 0.95),
    ("ellipsis", [0.0, 0.0, 22.8, 4.561], 0.1786),
    ("exclamationmark.circle", [0.0, 0.0, 25.44, 25.44], 1.018),
    ("exclamationmark.triangle", [0.0, 0.0, 26.29, 23.87], 0.9464),
    ("exclamationmark.triangle.fill", [0.0, 0.0, 26.29, 23.87], 0.95),
    ("externaldrive", [0.0, 0.0293, 29.39, 21.17], 0.7857),
    ("eye", [0.0, 0.0195, 34.05, 21.46], 0.7857),
    ("eye.slash", [0.0, 1.561, 34.05, 22.9], 0.8571),
    ("film", [0.0, 0.0488, 29.59, 22.97], 0.8571),
    ("folder", [0.0, 0.0, 28.37, 22.8], 0.8571),
    ("folder.badge.minus", [6.553, 1.553, 33.73, 23.26], 0.8571),
    ("folder.badge.plus", [6.553, 1.553, 33.73, 23.26], 0.8571),
    ("folder.badge.questionmark", [6.553, 1.553, 33.73, 23.26], 0.95),
    ("folder.fill", [0.0, 0.0, 28.37, 22.8], 0.8571),
    ("gearshape", [0.0, 0.0, 26.69, 26.67], 1.0),
    ("gearshape.2", [0.0, 0.0, 34.15, 27.17], 1.089),
    ("gearshape.fill", [0.0, 0.0, 26.19, 26.2], 0.9821),
    ("hand.raised", [1.777, 0.0, 20.13, 27.01], 1.107),
    ("hand.wave.fill", [-0.0, 0.0, 23.54, 23.46], 0.9643),
    ("info.circle", [0.0, 0.0, 25.44, 25.44], 1.018),
    ("internaldrive", [0.0, 0.0293, 29.39, 21.17], 0.7857),
    ("iphone", [0.0, 0.0, 15.66, 26.22], 1.0),
    ("key", [0.0, 0.0, 16.47, 31.03], 1.232),
    ("key.fill", [0.0, 0.1291, 15.88, 30.78], 1.232),
    ("laptopcomputer", [0.0, 0.0195, 35.68, 20.09], 0.8214),
    ("line.3.horizontal.decrease.circle", [0.0, 0.0, 25.44, 25.44], 0.95),
    ("line.3.horizontal.decrease.circle.fill", [0.0, 0.0, 25.44, 25.44], 0.95),
    ("link", [0.0, 0.0, 26.33, 26.38], 1.0),
    ("list.bullet", [0.0, 0.0, 25.12, 18.19], 0.75),
    ("list.bullet.rectangle", [0.0, 0.0, 29.59, 22.96], 0.8571),
    ("lock", [0.0, 0.0, 17.14, 24.54], 0.9107),
    ("lock.fill", [0.0, 0.0, 17.14, 24.55], 0.9107),
    ("lock.shield", [0.0, 0.6641, 20.62, 25.2], 0.9286),
    ("macwindow", [0.0, 0.0293, 29.59, 22.95], 0.8571),
    ("magnifyingglass", [0.0, 0.0, 24.4, 24.64], 0.9107),
    ("menubar.dock.rectangle", [0.0, 0.0, 29.59, 22.96], 0.8571),
    ("menubar.rectangle", [0.0, 0.0, 29.59, 22.96], 0.8571),
    ("minus", [0.0, 0.0293, 20.56, 1.914], 0.1071),
    ("minus.circle", [0.0, 0.0, 25.44, 25.44], 1.018),
    ("minus.magnifyingglass", [0.0, 0.0, 24.4, 24.64], 0.9107),
    ("network", [0.0, 0.0, 25.44, 25.44], 1.018),
    ("number", [0.0, 0.1172, 22.52, 24.6], 0.9643),
    ("paintpalette", [0.0, 0.0, 30.02, 24.91], 1.018),
    ("pause.circle.fill", [0.0, 0.0, 25.44, 25.44], 1.018),
    ("pause.fill", [0.0, 0.0, 14.83, 20.54], 0.7857),
    ("pencil", [0.0, 0.0599, 20.04, 19.92], 0.8214),
    ("photo", [0.0, 0.0, 29.59, 22.96], 0.8571),
    ("photo.fill", [0.0, 0.0, 29.59, 22.96], 0.8571),
    ("pin", [0.0, 0.8789, 19.08, 29.05], 1.161),
    ("pin.fill", [0.0, 0.8789, 19.08, 29.05], 1.161),
    ("plus", [0.0, 0.0, 20.56, 20.56], 0.8214),
    ("plus.magnifyingglass", [0.0, 0.0, 24.4, 24.64], 0.9107),
    ("power", [0.0, 0.0, 25.44, 26.19], 0.9821),
    ("questionmark.app", [0.0, 0.0, 22.91, 22.91], 0.8571),
    ("questionmark.circle.fill", [0.0, 0.0, 25.44, 25.44], 1.018),
    ("rectangle.on.rectangle", [0.0, 0.0, 31.06, 25.09], 1.018),
    ("rectangle.pattern.checkered", [0.0, 0.0, 29.59, 22.96], 0.96),
    ("richtext.page", [0.0, 0.0098, 20.97, 26.91], 1.0),
    ("scissors", [1.035, 1.768, 31.94, 24.37], 0.9821),
    ("server.rack", [0.0, 0.0, 29.59, 22.96], 0.8571),
    ("shippingbox", [0.0, 0.1428, 25.27, 27.19], 1.089),
    ("sidebar.trailing", [0.0, 0.0293, 29.59, 22.95], 0.8571),
    ("slider.horizontal.3", [0.0, 0.0488, 25.12, 21.23], 0.7857),
    ("sparkles", [0.0, 0.0, 23.13, 28.68], 1.054),
    ("square.and.arrow.up", [0.0, 2.022, 22.09, 27.92], 1.054),
    ("square.and.pencil", [3.843, 1.557, 24.67, 24.64], 0.9107),
    ("square.grid.2x2", [0.0, 0.0, 22.96, 22.96], 0.8571),
    ("square.stack.3d.up", [3.311, 3.076, 25.34, 27.66], 1.036),
    ("tablecells", [0.0, 0.0, 29.59, 22.96], 0.8571),
    ("tag", [0.0, 1.385, 27.94, 27.92], 1.054),
    ("tag.slash", [0.0, 1.385, 27.94, 27.92], 1.054),
    ("text.alignleft", [0.0, 0.0, 25.12, 21.51], 0.8571),
    ("text.document", [0.0, 0.0098, 20.97, 26.91], 1.0),
    ("text.viewfinder", [0.0, 0.0293, 24.32, 24.32], 0.9107),
    ("textformat", [0.0, 0.0, 28.6, 18.6], 0.7321),
    ("timer", [0.0, 0.0, 25.44, 25.44], 1.018),
    ("trash", [0.0, 0.0, 24.21, 27.89], 1.107),
    ("trash.fill", [0.0, 0.0, 24.21, 27.89], 1.107),
    ("tray", [0.0, 0.0293, 29.59, 21.17], 0.7857),
    ("tray.and.arrow.down", [0.0, 0.0, 29.59, 29.24], 1.071),
    ("tray.full", [0.0, 0.0293, 29.59, 21.17], 0.7857),
    ("wand.and.sparkles", [0.0, 0.0, 24.22, 24.56], 0.9286),
    ("waveform", [0.0, 0.0, 22.51, 26.06], 0.9821),
    ("wifi", [0.0, 0.0098, 28.83, 20.8], 0.8036),
    ("wifi.slash", [0.0, 1.362, 28.83, 23.77], 0.875),
    ("xmark", [0.0, 0.0293, 19.76, 19.75], 0.8036),
    ("xmark.circle.fill", [0.0, 0.0, 25.44, 25.44], 1.018),
];

/// Map legacy Swift/SF Symbol 3-6 names to the catalog's symbol names.
pub fn canonical_name(name: &str) -> &str {
    for &(alias, target) in ALIASES {
        if alias == name {
            return target;
        }
    }
    name
}

/// Raw SVG document for `name` (accepting legacy names as well).
pub fn svg_bytes(name: &str) -> Option<&'static [u8]> {
    let canonical = canonical_name(name);
    SYMBOLS
        .binary_search_by_key(&canonical, |&(key, _)| key)
        .ok()
        .map(|index| SYMBOLS[index].1)
}

/// SVG-coordinate ink bounds and native ink height per point.
pub fn metrics(name: &str) -> Option<([f32; 4], f32)> {
    let canonical = canonical_name(name);
    METRICS
        .binary_search_by_key(&canonical, |&(key, _, _)| key)
        .ok()
        .map(|index| (METRICS[index].1, METRICS[index].2))
}

/// Extra SVG stroke width (in SVG units, at `SVG_BASE_POINTS`) for a heavier
/// symbol weight. Regular matches the exported outline.
pub fn stroke_extra(weight: super::SymbolWeight) -> f32 {
    match weight {
        super::SymbolWeight::Regular => 0.0,
        super::SymbolWeight::Medium => 0.35,
        super::SymbolWeight::Semibold => 0.6,
        super::SymbolWeight::Bold => 1.0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_is_sorted_and_aliases_resolve() {
        for window in SYMBOLS.windows(2) {
            assert!(window[0].0 < window[1].0);
        }
        for window in ALIASES.windows(2) {
            assert!(window[0].0 < window[1].0);
        }
        for window in METRICS.windows(2) {
            assert!(window[0].0 < window[1].0);
        }
        for &(_, target) in ALIASES {
            assert!(svg_bytes(target).is_some(), "missing target {target}");
        }
    }

    #[test]
    fn bundled_svgs_are_self_contained_and_have_valid_metrics() {
        for &(name, bytes) in SYMBOLS {
            let text = std::str::from_utf8(bytes).unwrap();
            assert!(text.starts_with("<svg"), "{name}");
            assert!(text.contains("viewBox="), "{name}");
            assert!(!text.contains("<script"), "{name}");
            assert!(!text.contains("<image"), "{name}");
            assert!(text.contains("fill=\"currentColor\""), "{name}");
            let ([_, _, width, height], height_per_point) = metrics(name).unwrap();
            assert!(width > 0.0 && height > 0.0, "{name}");
            assert!(
                height_per_point > 0.1 && height_per_point < 2.0,
                "{name} {height_per_point}"
            );
        }
    }

    #[test]
    fn legacy_names_map_to_distinct_state_assets() {
        assert_eq!(canonical_name("doc.on.doc"), "document.on.document");
        assert_eq!(canonical_name("doc.on.clipboard"), "document.on.clipboard");
        assert_ne!(
            svg_bytes("line.3.horizontal.decrease.circle"),
            svg_bytes("line.3.horizontal.decrease.circle.fill")
        );
        assert_ne!(svg_bytes("pin"), svg_bytes("pin.fill"));
        assert!(svg_bytes("nonexistent.symbol.name").is_none());
    }
}
