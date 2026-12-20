use super::{Adapter, DetectCtx, Detection};

pub struct JavaAdapter;
impl Adapter for JavaAdapter {
    fn id(&self) -> &'static str { "java" }
    fn display_name(&self) -> &'static str { "Java" }
    fn tools(&self) -> &'static [&'static str] { &["Maven", "Gradle"] }
    fn description(&self) -> &'static str { "Maven (pom.xml) or Gradle (build.gradle); publishes JARs." }
    fn markers(&self) -> &'static [&'static str] { &["pom.xml", "build.gradle", "build.gradle.kts", "*.java"] }
    fn detect(&self, ctx: &DetectCtx) -> Option<Detection> {
        if ctx.has("pom.xml") {
            return Some(Detection { language: self.id(), display: self.display_name(), build_system: "Maven", confidence: 96, reason: "pom.xml found".into() });
        }
        let gradle = ctx.has("build.gradle") || ctx.has("build.gradle.kts");
        let has_kt = ctx.has_ext("kt") || ctx.has_ext("kts");
        if gradle && ctx.has_ext("java") && !has_kt {
            return Some(Detection { language: self.id(), display: self.display_name(), build_system: "Gradle", confidence: 88, reason: "Gradle build with Java sources".into() });
        }
        None
    }
}
