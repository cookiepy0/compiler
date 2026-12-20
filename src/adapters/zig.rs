use super::{Adapter, DetectCtx, Detection};

pub struct ZigAdapter;
impl Adapter for ZigAdapter {
    fn id(&self) -> &'static str { "zig" }
    fn display_name(&self) -> &'static str { "Zig" }
    fn tools(&self) -> &'static [&'static str] { &["zig build"] }
    fn description(&self) -> &'static str { "zig build -Doptimize=ReleaseFast and publishes zig-out/bin and zig-out/lib." }
    fn markers(&self) -> &'static [&'static str] { &["build.zig", "*.zig"] }
    fn detect(&self, ctx: &DetectCtx) -> Option<Detection> {
        if ctx.has("build.zig") {
            return Some(Detection { language: self.id(), display: self.display_name(), build_system: "zig build", confidence: 95, reason: "build.zig found".into() });
        }
        None
    }
}
