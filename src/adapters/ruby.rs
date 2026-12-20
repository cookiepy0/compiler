use super::{Adapter, DetectCtx, Detection};

pub struct RubyAdapter;
impl Adapter for RubyAdapter {
    fn id(&self) -> &'static str { "ruby" }
    fn display_name(&self) -> &'static str { "Ruby" }
    fn tools(&self) -> &'static [&'static str] { &["Bundler"] }
    fn description(&self) -> &'static str { "bundle install and builds the gem (*.gemspec) or packages the app with vendored gems as tar.gz." }
    fn markers(&self) -> &'static [&'static str] { &["Gemfile", "*.gemspec", "*.rb"] }
    fn detect(&self, ctx: &DetectCtx) -> Option<Detection> {
        (ctx.has("Gemfile") || ctx.has("*.gemspec")).then(|| Detection { language: self.id(), display: self.display_name(), build_system: "Bundler", confidence: 93, reason: "Gemfile/gemspec found".into() })
    }
}
