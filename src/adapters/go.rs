use super::{Adapter, DetectCtx, Detection};

pub struct GoAdapter;
impl Adapter for GoAdapter {
    fn id(&self) -> &'static str { "go" }
    fn display_name(&self) -> &'static str { "Go" }
    fn tools(&self) -> &'static [&'static str] { &["go build"] }
    fn description(&self) -> &'static str { "go build for all main packages; cross-compiles via --target (e.g. linux/arm64 or GOOS/GOARCH pairs)." }
    fn markers(&self) -> &'static [&'static str] { &["go.mod", "*.go"] }
    fn detect(&self, ctx: &DetectCtx) -> Option<Detection> {
        if ctx.has("go.mod") {
            return Some(Detection { language: self.id(), display: self.display_name(), build_system: "go build", confidence: 97, reason: "go.mod found".into() });
        }
        None
    }
}
