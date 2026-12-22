use super::{Adapter, DetectCtx, Detection};

pub struct FortranAdapter;
impl Adapter for FortranAdapter {
    fn id(&self) -> &'static str { "fortran" }
    fn display_name(&self) -> &'static str { "Fortran" }
    fn tools(&self) -> &'static [&'static str] { &["gfortran"] }
    fn description(&self) -> &'static str { "Compiles Fortran sources with gfortran into a native executable." }
    fn markers(&self) -> &'static [&'static str] { &["*.f90", "*.f95", "*.f"] }
    fn detect(&self, ctx: &DetectCtx) -> Option<Detection> {
        if ctx.has_ext("f90") || ctx.has_ext("f95") {
            return Some(Detection { language: self.id(), display: self.display_name(), build_system: "gfortran", confidence: 92, reason: "Fortran source file found".into() });
        }
        None
    }
}
