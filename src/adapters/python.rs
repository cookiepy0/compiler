use super::{Adapter, DetectCtx, Detection};

pub struct PythonAdapter;
impl Adapter for PythonAdapter {
    fn id(&self) -> &'static str { "python" }
    fn display_name(&self) -> &'static str { "Python" }
    fn tools(&self) -> &'static [&'static str] { &["PyInstaller", "Nuitka"] }
    fn description(&self) -> &'static str { "PyInstaller one-file executable by default; Nuitka with --extra-arg nuitka." }
    fn markers(&self) -> &'static [&'static str] { &["pyproject.toml", "requirements.txt", "*.py"] }
    fn detect(&self, ctx: &DetectCtx) -> Option<Detection> {
        let manifest = ctx.has("pyproject.toml") || ctx.has("requirements.txt");
        let py = ctx.has_ext("py");
        if !manifest && !py { return None; }
        Some(Detection {
            language: self.id(), display: self.display_name(),
            build_system: if ctx.has("requirements.txt") { "PyInstaller (pip)" } else { "PyInstaller" },
            confidence: if manifest { 85 } else { 75 },
            reason: if manifest { "Python project manifest found".into() } else { "Python sources found".into() },
        })
    }
}
