use super::{Adapter, DetectCtx, Detection};

pub struct RustAdapter;
impl Adapter for RustAdapter {
    fn id(&self) -> &'static str { "rust" }
    fn display_name(&self) -> &'static str { "Rust" }
    fn tools(&self) -> &'static [&'static str] { &["Cargo", "rustc"] }
    fn description(&self) -> &'static str { "Builds with Cargo; publishes executables and cdylibs without a Rust test harness (use --extra-arg --lib for libraries)." }
    fn markers(&self) -> &'static [&'static str] { &["Cargo.toml"] }
    fn detect(&self, ctx: &DetectCtx) -> Option<Detection> {
        ctx.has("Cargo.toml").then(|| Detection {
            language: self.id(), display: self.display_name(), build_system: "Cargo", confidence: 100,
            reason: "Cargo.toml found".into(),
        })
    }
}
