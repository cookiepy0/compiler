use super::{Adapter, DetectCtx, Detection};

pub struct KotlinAdapter;
impl Adapter for KotlinAdapter {
    fn id(&self) -> &'static str { "kotlin" }
    fn display_name(&self) -> &'static str { "Kotlin" }
    fn tools(&self) -> &'static [&'static str] { &["Gradle", "Kotlin compiler"] }
    fn description(&self) -> &'static str { "Gradle build (gradlew or gradle), publishes JARs; falls back to kotlinc for a single source tree." }
    fn markers(&self) -> &'static [&'static str] { &["build.gradle.kts", "*.kt"] }
    fn detect(&self, ctx: &DetectCtx) -> Option<Detection> {
        let gradle = ctx.has("build.gradle.kts") || ctx.has("build.gradle");
        let kt = ctx.has_ext("kt");
        if kt && gradle {
            return Some(Detection { language: self.id(), display: self.display_name(), build_system: "Gradle", confidence: 93, reason: "Kotlin Gradle project".into() });
        }
        if kt {
            return Some(Detection { language: self.id(), display: self.display_name(), build_system: "kotlinc", confidence: 70, reason: "Kotlin sources without Gradle build".into() });
        }
        None
    }
}
