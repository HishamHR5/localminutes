// swift-tools-version: 5.9
import PackageDescription

let package = Package(
    name: "tapcap",
    platforms: [.macOS("14.2")],
    targets: [
        .executableTarget(
            name: "tapcap",
            path: "Sources/tapcap",
            exclude: ["Info.plist"],
            linkerSettings: [
                // Embed an Info.plist with the usage strings into the binary.
                .unsafeFlags(["-Xlinker", "-sectcreate", "-Xlinker", "__TEXT", "-Xlinker", "__info_plist",
                              "-Xlinker", "Sources/tapcap/Info.plist"]),
            ]
        ),
    ]
)
