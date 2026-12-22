//! Language adapters.
//!
//! Adding a language means creating a new module implementing [`Adapter`], adding
//! it to [`registry`] and adding a build script in `.github/scripts/<id>.sh`.
//! The CLI core never needs to change.

pub mod android;
pub mod bun;
pub mod c;
pub mod cpp;
pub mod csharp;
pub mod dart;
pub mod fortran;
pub mod go;
pub mod java;
pub mod javascript;
pub mod kotlin;
pub mod nim;
pub mod php;
pub mod python;
pub mod ruby;
pub mod rust;
pub mod swift;
pub mod typescript;
pub mod vala;
pub mod zig;

use crate::utils::glob_match;

/// Result of inspecting a project.
#[derive(Debug, Clone)]
pub struct Detection {
    pub language: &'static str,
    pub display: &'static str,
    pub build_system: &'static str,
    pub confidence: u8,
    pub reason: String,
}

/// Read-only view of the project files used by detectors.
pub struct DetectCtx<'a> {
    pub files: &'a [String],
}

impl DetectCtx<'_> {
    /// Exact root-level file, or glob pattern (e.g. `*.csproj`, `src/**/*.ts`).
    pub fn has(&self, marker: &str) -> bool {
        if marker.contains('*') || marker.contains('?') {
            self.files.iter().any(|f| glob_match(marker, f) || (marker.starts_with("**/") && glob_match(&marker[3..], f)))
        } else {
            self.files.iter().any(|f| f == marker)
        }
    }
    /// Any file with the given extension (no dot).
    pub fn has_ext(&self, ext: &str) -> bool {
        self.files.iter().any(|f| f.rsplit_once('.').map(|(_, e)| e.eq_ignore_ascii_case(ext)).unwrap_or(false))
    }
}

pub trait Adapter: Send + Sync {
    fn id(&self) -> &'static str;
    fn display_name(&self) -> &'static str;
    fn tools(&self) -> &'static [&'static str];
    fn description(&self) -> &'static str;
    fn markers(&self) -> &'static [&'static str];
    fn detect(&self, ctx: &DetectCtx) -> Option<Detection>;
}

/// Global registry. Order only matters as a tie-breaker on equal confidence.
pub fn registry() -> Vec<Box<dyn Adapter>> {
    vec![
        Box::new(rust::RustAdapter),
        Box::new(android::AndroidAdapter),
        Box::new(bun::BunAdapter),
        Box::new(typescript::TypeScriptAdapter),
        Box::new(javascript::JavaScriptAdapter),
        Box::new(csharp::CSharpAdapter),
        Box::new(swift::SwiftAdapter),
        Box::new(kotlin::KotlinAdapter),
        Box::new(java::JavaAdapter),
        Box::new(c::CAdapter),
        Box::new(cpp::CppAdapter),
        Box::new(python::PythonAdapter),
        Box::new(go::GoAdapter),
        Box::new(dart::DartAdapter),
        Box::new(php::PhpAdapter),
        Box::new(ruby::RubyAdapter),
        Box::new(zig::ZigAdapter),
        Box::new(nim::NimAdapter),
        Box::new(vala::ValaAdapter),
        Box::new(fortran::FortranAdapter),
    ]
}

pub fn find(id: &str) -> Option<Box<dyn Adapter>> {
    let key = id.to_ascii_lowercase();
    registry().into_iter().find(|a| {
        a.id() == key
            || a.display_name().eq_ignore_ascii_case(id)
            || match key.as_str() {
                "golang" | "golang go" => a.id() == "go",
                "c++" | "cplusplus" => a.id() == "cpp",
                "js" | "node" | "nodejs" => a.id() == "javascript",
                "ts" => a.id() == "typescript",
                "bun" | "bunjs" => a.id() == "bun",
                "apk" | "android" | "android apk" => a.id() == "android",
                "cs" | "c#" | "dotnet" | "dotnet cli" => a.id() == "csharp",
                _ => false,
            }
    })
}

/// Return every matching adapter, best (highest confidence) first.
pub fn detect_all(files: &[String]) -> Vec<Detection> {
    let ctx = DetectCtx { files };
    let mut found: Vec<Detection> = registry().iter().filter_map(|a| a.detect(&ctx)).collect();
    found.sort_by(|a, b| b.confidence.cmp(&a.confidence));
    found
}

pub fn all_ids() -> Vec<&'static str> {
    registry().iter().map(|a| a.id()).collect()
}
