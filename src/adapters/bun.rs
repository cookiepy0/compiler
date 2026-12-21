use super::{Adapter, DetectCtx, Detection};

/// Bun projects are JavaScript/TypeScript projects that opt in to the Bun runtime.
/// Detection relies on Bun-specific files so plain npm/tsc projects keep using the
/// existing adapters; a `package.json` alone is never enough.
pub struct BunAdapter;
impl Adapter for BunAdapter {
    fn id(&self) -> &'static str { "bun" }
    fn display_name(&self) -> &'static str { "Bun" }
    fn tools(&self) -> &'static [&'static str] { &["Bun", "bun build --compile"] }
    fn description(&self) -> &'static str { "bun install, bun run build when defined, then a standalone `bun build --compile` executable (cross-targets via --target)." }
    fn markers(&self) -> &'static [&'static str] { &["bun.lock", "bun.lockb", "bunfig.toml", "*.bun.ts"] }
    fn detect(&self, ctx: &DetectCtx) -> Option<Detection> {
        let lock = ctx.has("bun.lock") || ctx.has("bun.lockb");
        let config = ctx.has("bunfig.toml") || ctx.has("*.bun.ts") || ctx.has("*.bun.js");
        if lock || config {
            let reason = if lock { "Bun lockfile found" } else { "Bun configuration/source found" };
            return Some(Detection {
                language: self.id(),
                display: self.display_name(),
                build_system: "Bun",
                confidence: if lock { 97 } else { 90 },
                reason: reason.into(),
            });
        }
        None
    }
}
