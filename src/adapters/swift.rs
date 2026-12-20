use super::{Adapter, DetectCtx, Detection};

pub struct SwiftAdapter;
impl Adapter for SwiftAdapter {
    fn id(&self) -> &'static str { "swift" }
    fn display_name(&self) -> &'static str { "Swift" }
    fn tools(&self) -> &'static [&'static str] { &["Swift Package Manager"] }
    fn description(&self) -> &'static str { "swift build -c release and publishes executables from .build/release." }
    fn markers(&self) -> &'static [&'static str] { &["Package.swift"] }
    fn detect(&self, ctx: &DetectCtx) -> Option<Detection> {
        ctx.has("Package.swift").then(|| Detection { language: self.id(), display: self.display_name(), build_system: "SwiftPM", confidence: 95, reason: "Package.swift found".into() })
    }
}
