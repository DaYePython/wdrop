use crate::{SheetWindow, SymbolWeight, theme};
use gpui::{
    Context, Window, WindowAppearance, WindowBackgroundAppearance, WindowKind, WindowOptions, div,
    prelude::*, px,
};
use std::time::Duration;

pub(crate) const SOURCE_ICON: (f32, f32, f32, f32) = (24., 8., 8., 40.);

struct StartupNotice(&'static str);

impl Render for StartupNotice {
    fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let dark = matches!(
            window.appearance(),
            WindowAppearance::Dark | WindowAppearance::VibrantDark
        );
        div()
            .w(window.bounds().size.width)
            .flex()
            .justify_center()
            .pt(px(10.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .h(px(36.))
                    .px(px(16.))
                    .rounded_full()
                    .shadow_md()
                    .bg(theme::card_fill_color(dark))
                    .border_1()
                    .border_color(theme::card_border_color(dark))
                    .text_color(theme::primary_text_color(dark))
                    .text_size(px(14.))
                    .child(theme::symbol("checkmark", 0x16a36a, 16.))
                    .child(self.0),
            )
    }
}

pub(crate) fn show_startup_notice(sheet: &mut SheetWindow, cx: &mut Context<SheetWindow>) {
    if sheet.notice.is_some() {
        return;
    }
    let message = if sheet.chinese {
        "wdrop 已启动"
    } else {
        "wdrop is running"
    };
    if sheet.shown {
        sheet.show_notice_text(message.to_owned(), cx);
        return;
    }
    let options = WindowOptions {
        titlebar: None,
        kind: WindowKind::PopUp,
        show: false,
        focus: false,
        is_movable: false,
        is_resizable: false,
        is_minimizable: false,
        window_background: WindowBackgroundAppearance::Transparent,
        ..Default::default()
    };
    let handle = match cx.open_window(options, |_, cx| cx.new(|_| StartupNotice(message))) {
        Ok(handle) => handle,
        Err(error) => {
            eprintln!("无法创建启动提示：{error}");
            return;
        }
    };
    let _ = handle.update(cx, |_, window, _| {
        if let Err(error) = wdrop_platform::present_startup_notice(window, 204., 68.) {
            eprintln!("无法显示启动提示：{error}");
            window.remove_window();
        } else {
            window.refresh();
        }
    });
    cx.spawn(async move |_, cx| {
        cx.background_executor().timer(Duration::from_secs(2)).await;
        let _ = handle.update(cx, |_, window, _| window.remove_window());
    })
    .detach();
}

pub(crate) fn source_application_name(source_app: &str) -> Option<String> {
    wdrop_platform::Platform::source_application_name(source_app)
}

pub(crate) fn login_approval(chinese: bool) -> (&'static str, &'static str) {
    if chinese {
        (
            "系统已限制 wdrop 登录启动。请在 Windows 设置 → 应用 → 启动中检查，或联系管理员。",
            "打开启动应用设置",
        )
    } else {
        (
            "Windows has disabled wdrop at login. Check Settings → Apps → Startup or contact your administrator.",
            "Open Startup Apps Settings",
        )
    }
}

pub(crate) fn control_symbol(
    name: &'static str,
    points: u8,
    weight: SymbolWeight,
) -> gpui::Canvas<()> {
    crate::symbol::control_symbol(name, points, weight)
}

pub(crate) fn symbol_canvas(
    name: &'static str,
    points: f32,
    weight: SymbolWeight,
) -> gpui::Canvas<()> {
    crate::symbol::symbol_canvas(name, points, weight)
}
