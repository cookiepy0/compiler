use super::{Adapter, DetectCtx, Detection};

pub struct NimAdapter;
impl Adapter for NimAdapter {
    fn id(&self) -> &'static str { "nim" }
    fn display_name(&self) -> &'static str { "Nim" }
    fn tools(&self) -> &'static [&'static str] { &["nim c"] }
    fn description(&self) -> &'static str { "Compiles a Nim project to a native executable with nim c in release mode." }
    fn markers(&self) -> &'static [&'static str] { &["*.nimble", "*.nim"] }
    fn detect(&self, ctx: &DetectCtx) -> Option<Detection> {
        if ctx.has("*.nimble") || ctx.has("**/*.nim") || ctx.has_ext("nim") {
            return Some(Detection { language: self.id(), display: self.display_name(), build_system: "Nim", confidence: 94, reason: "Nim source or .nimble file found".into() });
        }
        None
    }
}
