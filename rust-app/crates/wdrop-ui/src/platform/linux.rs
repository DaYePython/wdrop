use crate::SymbolWeight;
use gpui::{Canvas, canvas, prelude::*, px};

pub(crate) const SOURCE_ICON: (f32, f32, f32, f32) = (60., -18., -4., 46.);

pub(crate) fn login_approval(_: bool) -> (&'static str, &'static str) {
    ("Unavailable", "Unavailable")
}

pub(crate) fn source_application_name(_source_app: &str) -> Option<String> {
    None
}

pub(crate) fn control_symbol(_name: &'static str, points: u8, _weight: SymbolWeight) -> Canvas<()> {
    empty_symbol(f32::from(points))
}

pub(crate) fn symbol_canvas(_name: &'static str, points: f32, _weight: SymbolWeight) -> Canvas<()> {
    empty_symbol(points)
}

fn empty_symbol(points: f32) -> Canvas<()> {
    canvas(|_, _, _| (), |_, _, _, _| ())
        .w(px(points + 2.))
        .h(px(16.))
        .flex_shrink_0()
}
