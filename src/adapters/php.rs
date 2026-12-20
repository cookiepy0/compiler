use super::{Adapter, DetectCtx, Detection};

pub struct PhpAdapter;
impl Adapter for PhpAdapter {
    fn id(&self) -> &'static str { "php" }
    fn display_name(&self) -> &'static str { "PHP" }
    fn tools(&self) -> &'static [&'static str] { &["Composer"] }
    fn description(&self) -> &'static str { "composer install --no-dev --optimize-autoloader and packages the deployable tree (source + vendor) as a tar.gz." }
    fn markers(&self) -> &'static [&'static str] { &["composer.json", "*.php"] }
    fn detect(&self, ctx: &DetectCtx) -> Option<Detection> {
        ctx.has("composer.json").then(|| Detection { language: self.id(), display: self.display_name(), build_system: "Composer", confidence: 94, reason: "composer.json found".into() })
    }
}
