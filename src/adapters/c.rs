use super::{Adapter, DetectCtx, Detection};

pub struct CAdapter;
impl Adapter for CAdapter {
    fn id(&self) -> &'static str { "c" }
    fn display_name(&self) -> &'static str { "C" }
    fn tools(&self) -> &'static [&'static str] { &["GCC", "Clang", "CMake", "Make"] }
    fn description(&self) -> &'static str { "CMake when CMakeLists.txt exists, otherwise Make; selects GCC or Clang via --extra-arg CC=clang." }
    fn markers(&self) -> &'static [&'static str] { &["CMakeLists.txt", "Makefile", "*.c"] }
    fn detect(&self, ctx: &DetectCtx) -> Option<Detection> {
        let has_c = ctx.has_ext("c") || ctx.has("*.h");
        let has_cpp = ctx.has_ext("cpp") || ctx.has_ext("cc") || ctx.has_ext("cxx") || ctx.has_ext("hpp") || ctx.has_ext("hh");
        if !has_c && !ctx.has("CMakeLists.txt") && !ctx.has("Makefile") { return None; }
        if has_cpp || (!has_c && !ctx.has("*.c")) { return None; }
        let cmake = ctx.has("CMakeLists.txt");
        let mf = ctx.has("GNUmakefile") || ctx.has("makefile") || ctx.has("Makefile");
        if !cmake && !mf { return None; }
        Some(Detection {
            language: self.id(), display: self.display_name(),
            build_system: if cmake { "CMake" } else { "Make" }, confidence: if has_c { 90 } else { 60 },
            reason: if cmake { "CMakeLists.txt found with C sources".into() } else { "Makefile found with C sources".into() },
        })
    }
}
