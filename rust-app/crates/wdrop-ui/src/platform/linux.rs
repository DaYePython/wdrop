use crate::SymbolWeight;
use gpui::Canvas;

pub(crate) const SOURCE_ICON: (f32, f32, f32, f32) = (60., -18., -4., 46.);

pub(crate) fn login_approval(_: bool) -> (&'static str, &'static str) {
    ("Unavailable", "Unavailable")
}

pub(crate) fn source_application_name(_source_app: &str) -> Option<String> {
    None
}

pub(crate) fn control_symbol(name: &'static str, points: u8, weight: SymbolWeight) -> Canvas<()> {
    crate::symbol::control_symbol(name, points, weight)
}

pub(crate) fn symbol_canvas(name: &'static str, points: f32, weight: SymbolWeight) -> Canvas<()> {
    crate::symbol::symbol_canvas(name, points, weight)
}
