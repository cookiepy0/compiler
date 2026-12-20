use super::{Adapter, DetectCtx, Detection};

pub struct TypeScriptAdapter;
impl Adapter for TypeScriptAdapter {
    fn id(&self) -> &'static str { "typescript" }
    fn display_name(&self) -> &'static str { "TypeScript" }
    fn tools(&self) -> &'static [&'static str] { &["tsc", "npm"] }
    fn description(&self) -> &'static str { "npm install, tsc type-check/emit (using tsconfig.json), then npm pack plus the compiled output." }
    fn markers(&self) -> &'static [&'static str] { &["tsconfig.json", "package.json", "*.ts", "*.tsx"] }
    fn detect(&self, ctx: &DetectCtx) -> Option<Detection> {
        let tsconfig = ctx.has("tsconfig.json");
        let ts = ctx.has_ext("ts") || ctx.has_ext("tsx");
        if tsconfig || ts {
            return Some(Detection { language: self.id(), display: self.display_name(), build_system: "tsc + npm", confidence: if tsconfig && ts { 95 } else { 85 }, reason: if tsconfig { "tsconfig.json found".into() } else { "TypeScript sources found".into() } });
        }
        None
    }
}
