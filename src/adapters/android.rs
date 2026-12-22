use super::{Adapter, DetectCtx, Detection};

/// Android applications built with Gradle and the Android SDK/NDK.
/// Produces APK archives (debug or release depending on the profile).
pub struct AndroidAdapter;
impl Adapter for AndroidAdapter {
    fn id(&self) -> &'static str { "android" }
    fn display_name(&self) -> &'static str { "Android (APK)" }
    fn tools(&self) -> &'static [&'static str] { &["Gradle", "Android SDK", "APK"] }
    fn description(&self) -> &'static str { "Android Gradle projects (gradlew/gradle assembleDebug/assembleRelease), publishing APK files." }
    fn markers(&self) -> &'static [&'static str] { &["AndroidManifest.xml", "**/AndroidManifest.xml", "*.apk"] }
    fn detect(&self, ctx: &DetectCtx) -> Option<Detection> {
        if ctx.has("**/AndroidManifest.xml") || ctx.has("AndroidManifest.xml") {
            return Some(Detection { language: self.id(), display: self.display_name(), build_system: "Android Gradle", confidence: 99, reason: "AndroidManifest.xml found".into() });
        }
        None
    }
}
