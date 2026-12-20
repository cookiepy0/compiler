use super::{Adapter, DetectCtx, Detection};

pub struct JavaScriptAdapter;
impl Adapter for JavaScriptAdapter {
    fn id(&self) -> &'static str { "javascript" }
    fn display_name(&self) -> &'static str { "JavaScript" }
    fn tools(&self) -> &'static [&'static str] { &["Node.js", "npm"] }
    fn description(&self) -> &'static str { "Runs npm install/ci, npm run build when defined, and packages the project with npm pack." }
    fn markers(&self) -> &'static [&'static str] { &["package.json", "*.js", "*.mjs", "*.cjs"] }
    fn detect(&self, ctx: &DetectCtx) -> Option<Detection> {
        let pkg = ctx.has("package.json");
        let js = ctx.has_ext("js") || ctx.has_ext("mjs") || ctx.has_ext("cjs") || ctx.has_ext("jsx");
        if pkg && !js && !ctx.has("index.js") && !ctx.has_ext("ts") && !ctx.has_ext("tsx") {
            // package.json only: could be tooling config; still treat as JS if it has no TS signals.
            if !ctx.has("tsconfig.json") {
                return Some(Detection { language: self.id(), display: self.display_name(), build_system: "npm", confidence: 80, reason: "package.json found".into() });
            }
        }
        if (pkg || js) && !ctx.has("tsconfig.json") && !ctx.has_ext("ts") && !ctx.has_ext("tsx") {
            return Some(Detection { language: self.id(), display: self.display_name(), build_system: "npm", confidence: if js { 86 } else { 80 }, reason: "JavaScript sources / package.json found".into() });
        }
        None
    }
}
