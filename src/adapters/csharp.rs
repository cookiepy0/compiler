use super::{Adapter, DetectCtx, Detection};

pub struct CSharpAdapter;
impl Adapter for CSharpAdapter {
    fn id(&self) -> &'static str { "csharp" }
    fn display_name(&self) -> &'static str { "C#" }
    fn tools(&self) -> &'static [&'static str] { &[".NET CLI"] }
    fn description(&self) -> &'static str { "dotnet publish -c Release for every *.csproj/*.sln found." }
    fn markers(&self) -> &'static [&'static str] { &["*.csproj", "*.sln", "*.cs"] }
    fn detect(&self, ctx: &DetectCtx) -> Option<Detection> {
        if ctx.has("*.csproj") || ctx.has("*.sln") || ctx.has("*.fsproj") {
            return Some(Detection { language: self.id(), display: self.display_name(), build_system: ".NET CLI", confidence: 95, reason: "C# project file found".into() });
        }
        None
    }
}
