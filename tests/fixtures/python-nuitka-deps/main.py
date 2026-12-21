import requests
from rich.console import Console

console = Console()
console.print("[bold green]Hello from Compiler Lite (Python/Nuitka with third-party dependencies)[/bold green]")
print(f"requests {requests.__version__}, urllib3 {requests.packages.urllib3.__version__}")
