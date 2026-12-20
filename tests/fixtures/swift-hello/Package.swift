// swift-tools-version:5.9
import PackageDescription

let package = Package(
    name: "swift-hello",
    targets: [
        .executableTarget(name: "swift-hello", path: "Sources/swift-hello")
    ]
)
