use super::{Adapter, DetectCtx, Detection};

pub struct DartAdapter;
impl Adapter for DartAdapter {
    fn id(&self) -> &'static str { "dart" }
    fn display_name(&self) -> &'static str { "Dart" }
    fn tools(&self) -> &'static [&'static str] { &["Dart CLI"] }
    fn description(&self) -> &'static str { "dart pub get, then dart compile exe (or compile js with --extra-arg js) for the entrypoint." }
    fn markers(&self) -> &'static [&'static str] { &["pubspec.yaml", "*.dart"] }
    fn detect(&self, ctx: &DetectCtx) -> Option<Detection> {
        ctx.has("pubspec.yaml").then(|| Detection { language: self.id(), display: self.display_name(), build_system: "dart pub", confidence: 95, reason: "pubspec.yaml found".into() })
    }
}
