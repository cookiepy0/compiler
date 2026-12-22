use super::{Adapter, DetectCtx, Detection};

pub struct ValaAdapter;
impl Adapter for ValaAdapter {
    fn id(&self) -> &'static str { "vala" }
    fn display_name(&self) -> &'static str { "Vala" }
    fn tools(&self) -> &'static [&'static str] { &["valac", "GLib"] }
    fn description(&self) -> &'static str { "Compiles Vala sources with valac and GLib into a native executable." }
    fn markers(&self) -> &'static [&'static str] { &["*.vala", "meson.build"] }
    fn detect(&self, ctx: &DetectCtx) -> Option<Detection> {
        if ctx.has_ext("vala") {
            return Some(Detection { language: self.id(), display: self.display_name(), build_system: "valac", confidence: 93, reason: "Vala source file found".into() });
        }
        None
    }
}
