// swift-tools-version: 5.9
import PackageDescription

let package = Package(
  name: "MacctlDesktop",
  platforms: [.macOS(.v14)],
  products: [.executable(name: "Macctl", targets: ["MacctlApp"])],
  targets: [
    .target(name: "MacctlKit"),
    .executableTarget(name: "MacctlApp", dependencies: ["MacctlKit"]),
    .testTarget(name: "MacctlKitTests", dependencies: ["MacctlKit"]),
  ]
)
