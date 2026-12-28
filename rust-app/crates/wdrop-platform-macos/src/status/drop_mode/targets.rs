use super::*;
use objc2_app_kit::{
    NSBox, NSBoxType, NSColor, NSFont, NSLineBreakMode, NSTextAlignment, NSTextField,
    NSTitlePosition,
};

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Target {
    Shelf,
    Library,
    Collection([u8; 16]),
}

impl Target {
    pub(super) fn zone(self) -> Zone {
        if self == Self::Shelf {
            Zone::Shelf
        } else {
            Zone::Library
        }
    }
    pub(super) fn collection(self) -> Option<[u8; 16]> {
        match self {
            Self::Collection(id) => Some(id),
            _ => None,
        }
    }
}

fn rect(x: f64, y: f64, width: f64, height: f64) -> NSRect {
    NSRect::new(NSPoint::new(x, y), NSSize::new(width, height))
}

pub(super) fn frames(
    size: NSSize,
    collections: &[Collection],
) -> impl Iterator<Item = (Target, NSRect)> + '_ {
    let width = (size.width - 70.) / 2.;
    let right = 42. + width;
    let height = size.height - 134.;
    let offset = if collections.is_empty() { 0. } else { 38. };
    let count = collections.len().max(1) as f64;
    let stride = ((width + 8.) / count).min(188.);
    let left = right + (width - stride * count + 8.) / 2.;
    [
        (Target::Shelf, rect(28., 62., width, height)),
        (
            Target::Library,
            rect(right, 62. + offset, width, height - offset),
        ),
    ]
    .into_iter()
    .chain(
        collections
            .iter()
            .enumerate()
            .map(move |(index, (id, _, _))| {
                (
                    Target::Collection(*id),
                    rect(left + index as f64 * stride, 62., stride - 8., 30.),
                )
            }),
    )
}

fn panel(
    parent: &NSView,
    frame: NSRect,
    radius: f64,
    color: &NSColor,
    active: bool,
) -> Retained<NSBox> {
    let view = NSBox::initWithFrame(NSBox::alloc(parent.mtm()), frame);
    view.setBoxType(NSBoxType::Custom);
    view.setTitlePosition(NSTitlePosition::NoTitle);
    view.setContentViewMargins(NSSize::ZERO);
    view.setCornerRadius(radius);
    view.setBorderWidth(if active { 1.5 } else { 1. });
    let border = if active {
        NSColor::controlAccentColor()
    } else {
        NSColor::separatorColor()
    };
    view.setBorderColor(&border);
    view.setFillColor(color);
    parent.addSubview(&view);
    view
}

fn label(
    parent: &NSView,
    frame: NSRect,
    text: &str,
    size: f64,
    bold: bool,
    align: NSTextAlignment,
) {
    let label = NSTextField::labelWithString(&NSString::from_str(text), parent.mtm());
    label.setFrame(frame);
    label.setAlignment(align);
    label.setLineBreakMode(NSLineBreakMode::ByTruncatingTail);
    let font = if bold {
        NSFont::boldSystemFontOfSize(size)
    } else {
        NSFont::systemFontOfSize(size)
    };
    label.setFont(Some(&font));
    if !bold {
        label.setTextColor(Some(&NSColor::secondaryLabelColor()));
    }
    parent.addSubview(&label);
}

fn collection_tint(color: &str) -> Retained<NSColor> {
    match color {
        "orange" => NSColor::systemOrangeColor(),
        "green" => NSColor::systemGreenColor(),
        "purple" => NSColor::systemPurpleColor(),
        "pink" => NSColor::systemPinkColor(),
        "teal" => NSColor::systemTealColor(),
        "red" => NSColor::systemRedColor(),
        "amber" => NSColor::systemYellowColor(),
        "indigo" => NSColor::systemIndigoColor(),
        "gray" => NSColor::systemGrayColor(),
        _ => NSColor::systemBlueColor(),
    }
}

fn symbol(parent: &NSView, name: &str, frame: NSRect, tint: &NSColor) {
    use objc2_app_kit::NSImageView;
    use wdrop_platform_api::SymbolWeight;
    let points = frame.size.height as f32 * 0.8;
    let Some(image) =
        crate::symbol_assets::image_with_color(name, points, SymbolWeight::Regular, tint)
    else {
        return;
    };
    let view = NSImageView::imageViewWithImage(&image, parent.mtm());
    view.setImageAlignment(objc2_app_kit::NSImageAlignment::AlignCenter);
    view.setImageScaling(objc2_app_kit::NSImageScaling::ScaleProportionallyDown);
    view.setFrame(frame);
    parent.addSubview(&view);
}

impl SheetDropView {
    pub(super) fn render_targets(&self) {
        let state = self.ivars();
        let session = state.session.borrow();
        let Some(session) = session.as_ref() else {
            return;
        };
        let zh = state.destination.ivars().chinese;
        let text = |en: &'static str, cn: &'static str| if zh { cn } else { en };
        let size = self.bounds().size;
        let overlay = NSView::initWithFrame(NSView::alloc(self.mtm()), self.bounds());
        let reduced = PlatformCapabilities::prefers_reduced_motion();
        let previous_indicator = state.indicator.take();
        let entering = state.overlay.borrow().is_none();
        if entering {
            overlay.setAlphaValue(0.);
        }
        self.addSubview(&overlay);
        NSAnimationContext::beginGrouping();
        NSAnimationContext::currentContext().setDuration(0.2);
        if entering {
            overlay.animator().setAlphaValue(1.);
        }
        let surface = rect(12., -24., size.width - 24., size.height + 8.);
        panel(
            &overlay,
            surface,
            24.,
            &NSColor::windowBackgroundColor(),
            false,
        );
        let hover = &session.hover;
        let count = hover.files + hover.promised;
        let mut header = if count > 0 {
            if zh {
                format!("正在拖入 {count} 个文件")
            } else if count == 1 {
                "Dragging 1 file".into()
            } else {
                format!("Dragging {count} files")
            }
        } else if hover.image {
            text("Dragging an image", "正在拖入图片").into()
        } else {
            text("Dragging text", "正在拖入文本").into()
        };
        if let Some(name) = &hover.name {
            header.push_str(&format!(" ({} {name})", text("from", "来自")));
        }
        let half = size.width / 2. - 32.;
        label(
            &overlay,
            rect(32., size.height - 55., half, 21.),
            &header,
            13.,
            true,
            NSTextAlignment::Left,
        );
        label(
            &overlay,
            rect(size.width / 2., size.height - 55., half, 21.),
            text("Press Esc before releasing to cancel", "松手前按 Esc 取消"),
            13.,
            false,
            NSTextAlignment::Right,
        );
        let redirected = session.active == Some((Target::Shelf, StorageMode::Moved));
        let mode = session.active.map(|(_, mode)| mode);
        let caption = match mode {
            _ if hover.promised > 0 => text(
                "These files come from another app, so wdrop saves a copy.",
                "这些文件来自其他 App，wdrop 会保存副本。",
            ),
            _ if hover.files == 0 => text(
                "Text and web images have no original file, so wdrop always saves a copy.",
                "文字和网页图片没有原文件，wdrop 会保存副本。",
            ),
            _ if redirected => text("Cut · goes to the library", "剪切 · 将放入库"),
            Some(StorageMode::Reference) => text(
                "Reference · The original stays put",
                "引用 · 原文件留在原处",
            ),
            Some(StorageMode::Copy) => text("Copy · A separate copy", "副本 · 保留独立副本"),
            Some(StorageMode::Moved) => text(
                "Cut · The file moves into the library",
                "剪切 · 文件将移入库",
            ),
            None => text(
                "The shelf keeps a reference; the library keeps a copy.",
                "暂存默认引用，库默认保存副本。",
            ),
        };
        for (target, frame) in frames(size, &session.collections) {
            let hot = if redirected {
                target == Target::Library
            } else {
                session.active.is_some_and(|(active, _)| active == target)
            };
            let fill = if hot {
                NSColor::controlAccentColor().colorWithAlphaComponent(0.16)
            } else {
                NSColor::controlColor()
            };
            let tile = panel(
                &overlay,
                frame,
                if target.collection().is_some() {
                    15.
                } else {
                    18.
                },
                &fill,
                hot,
            );
            if hot && !reduced {
                let inset = (0.015 * frame.size.width).min(3.);
                tile.animator().setFrame(rect(
                    frame.origin.x - inset,
                    frame.origin.y - frame.size.height * 0.015,
                    frame.size.width + 2. * inset,
                    frame.size.height * 1.03,
                ));
            }
            let (title, subtitle) = match target {
                Target::Shelf => (
                    text("Add to Shelf", "放入暂存"),
                    text("Temporary, gone when you're done", "临时存放，用完即走"),
                ),
                Target::Library => (
                    text("Pin to Library", "钉住到库"),
                    text("Kept until you delete it", "一直保留，直到你删除"),
                ),
                Target::Collection(id) => {
                    if let Some((_, name, color)) = session.collections.iter().find(|c| c.0 == id) {
                        let tint = collection_tint(color);
                        if hot {
                            tile.setBorderColor(&tint);
                            tile.setFillColor(&tint.colorWithAlphaComponent(0.22));
                        }
                        symbol(
                            &overlay,
                            if hot { "folder.fill" } else { "folder" },
                            rect(frame.origin.x + 8., 69., 18., 16.),
                            &tint,
                        );
                        label(
                            &overlay,
                            rect(
                                frame.origin.x + 30.,
                                67.,
                                (frame.size.width - 36.).max(0.),
                                20.,
                            ),
                            name,
                            12.5,
                            hot,
                            NSTextAlignment::Left,
                        );
                    }
                    continue;
                }
            };
            let center = frame.origin.y + frame.size.height / 2.;
            let mid = center - 19.;
            let icon = if target == Target::Shelf {
                "tray.and.arrow.down"
            } else {
                "archivebox"
            };
            let tint = if hot {
                NSColor::controlAccentColor()
            } else {
                NSColor::secondaryLabelColor()
            };
            symbol(
                &overlay,
                icon,
                rect(
                    frame.origin.x + frame.size.width / 2. - 20.,
                    center + 8.,
                    40.,
                    34.,
                ),
                &tint,
            );
            label(
                &overlay,
                rect(frame.origin.x, mid, frame.size.width, 23.),
                title,
                17.,
                true,
                NSTextAlignment::Center,
            );
            let detail = if redirected && hot {
                text("Cut files go here", "剪切的文件会放到这里")
            } else {
                subtitle
            };
            label(
                &overlay,
                rect(frame.origin.x, mid - 21., frame.size.width, 18.),
                detail,
                12.,
                false,
                NSTextAlignment::Center,
            );
        }
        let mut left = 32.;
        let mut right = size.width - 32.;
        if hover.files > 0 {
            if size.width >= 960. {
                for (storage, name, title, width) in [
                    (
                        StorageMode::Reference,
                        "arrow.turn.up.right",
                        text("Reference", "引用"),
                        if zh { 80. } else { 112. },
                    ),
                    (StorageMode::Copy, "doc.on.doc", text("Copy", "副本"), 80.),
                    (StorageMode::Moved, "scissors", text("Cut", "剪切"), 76.),
                ] {
                    let selected = mode == Some(storage);
                    let tint = if selected {
                        NSColor::controlAccentColor()
                    } else {
                        NSColor::secondaryLabelColor()
                    };
                    if selected {
                        let destination = rect(left, 18., width, 28.);
                        state.indicator.set(Some(destination));
                        let indicator = panel(
                            &overlay,
                            previous_indicator
                                .filter(|_| !reduced)
                                .unwrap_or(destination),
                            14.,
                            &NSColor::controlColor(),
                            false,
                        );
                        indicator.animator().setFrame(destination);
                    }
                    symbol(&overlay, name, rect(left + 10., 23., 18., 18.), &tint);
                    label(
                        &overlay,
                        rect(left + 32., 22., width - 34., 19.),
                        title,
                        13.,
                        selected,
                        NSTextAlignment::Left,
                    );
                    left += width + 2.;
                }
                left += 12.;
            }
            let width = if zh { 212. } else { 254. };
            right -= width;
            label(
                &overlay,
                rect(right, 22., width, 19.),
                text(
                    "⌥ Copy     ⌘ Cut     ⌥⌘ Reference",
                    "⌥ 副本     ⌘ 剪切     ⌥⌘ 引用",
                ),
                12.,
                false,
                NSTextAlignment::Right,
            );
        }
        label(
            &overlay,
            rect(left, 22., (right - left).max(0.), 19.),
            caption,
            12.,
            false,
            NSTextAlignment::Left,
        );
        NSAnimationContext::endGrouping();
        if let Some(old) = state.overlay.replace(Some(overlay)) {
            old.removeFromSuperview();
        }
    }
}
