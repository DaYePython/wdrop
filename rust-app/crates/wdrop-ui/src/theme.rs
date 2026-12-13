use gpui::{rgb, rgba};

pub(super) fn sheet_surface_color(is_dark: bool) -> gpui::Rgba {
    if is_dark {
        rgba(0x202124e0)
    } else {
        rgba(0xffffffe0)
    }
}

pub(super) fn card_fill_color(is_dark: bool) -> gpui::Rgba {
    if is_dark {
        rgb(0x2c2c2e)
    } else {
        rgb(0xffffff)
    }
}

pub(super) fn card_header_color(is_dark: bool) -> gpui::Rgba {
    if is_dark {
        rgb(0x343434)
    } else {
        rgb(0xf1f1f3)
    }
}

pub(super) fn card_border_color(is_dark: bool) -> gpui::Rgba {
    if is_dark {
        rgba(0xffffff1a)
    } else {
        rgba(0x00000014)
    }
}

pub(super) fn primary_text_color(is_dark: bool) -> gpui::Rgba {
    if is_dark {
        rgb(0xf2f2f2)
    } else {
        rgb(0x202124)
    }
}

pub(super) fn secondary_text_color(is_dark: bool) -> gpui::Rgba {
    if is_dark {
        rgb(0xa6a6aa)
    } else {
        rgb(0x76767a)
    }
}

pub(super) fn tab_track_color(is_dark: bool) -> gpui::Rgba {
    if is_dark {
        rgba(0x7676804d)
    } else {
        rgba(0x76768024)
    }
}

pub(super) fn selected_tab_color(is_dark: bool) -> gpui::Rgba {
    if is_dark {
        rgba(0xffffff38)
    } else {
        rgb(0xffffff)
    }
}
