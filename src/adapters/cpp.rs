use super::{Adapter, DetectCtx, Detection};

pub struct CppAdapter;
impl Adapter for CppAdapter {
    fn id(&self) -> &'static str { "cpp" }
    fn display_name(&self) -> &'static str { "C++" }
    fn tools(&self) -> &'static [&'static str] { &["G++", "Clang++", "CMake", "Make"] }
    fn description(&self) -> &'static str { "CMake when CMakeLists.txt exists, otherwise Make; selects G++ or Clang++ via --extra-arg CXX=clang++." }
    fn markers(&self) -> &'static [&'static str] { &["CMakeLists.txt", "Makefile", "*.cpp", "*.cc", "*.hpp"] }
    fn detect(&self, ctx: &DetectCtx) -> Option<Detection> {
        let has_cpp = ctx.has_ext("cpp") || ctx.has_ext("cc") || ctx.has_ext("cxx") || ctx.has_ext("hpp") || ctx.has_ext("hh") || ctx.has_ext("hxx");
        let has_c = ctx.has_ext("c");
        if !has_cpp && !(ctx.has("CMakeLists.txt") && has_c) { return None; }
        let cmake = ctx.has("CMakeLists.txt");
        let mf = ctx.has("GNUmakefile") || ctx.has("makefile") || ctx.has("Makefile");
        if !cmake && !mf { return None; }
        Some(Detection {
            language: self.id(), display: self.display_name(),
            build_system: if cmake { "CMake" } else { "Make" }, confidence: if has_cpp { 92 } else { 70 },
            reason: if has_cpp { "C++ sources found".into() } else { "CMake C project with C++ toolchain".into() },
        })
    }
}
