// Native status items belong to AXExtrasMenuBar, outside XCTest's window hierarchy.
// Run with "swift scripts/test-menu.swift <path-to-test-app>" in an unlocked session.
import AppKit
import ApplicationServices
import Foundation

struct CheckError: LocalizedError {
    let reason: String
    var errorDescription: String? { reason }
}
func attribute(_ element: AXUIElement, _ key: String) -> CFTypeRef? {
    var value: CFTypeRef?
    guard AXUIElementCopyAttributeValue(element, key as CFString, &value) == .success else { return nil }
    return value
}
func children(_ element: AXUIElement, key: String = kAXChildrenAttribute) -> [AXUIElement] {
    attribute(element, key) as? [AXUIElement] ?? []
}
func element(_ root: AXUIElement, label: String, depth: Int = 0) -> AXUIElement? {
    if [kAXTitleAttribute, kAXDescriptionAttribute].contains(where: { (attribute(root, $0) as? String) == label }) {
        return root
    }
    guard depth < 12 else { return nil }
    for child in children(root) {
        if let found = element(child, label: label, depth: depth + 1) { return found }
    }
    return nil
}
func wait<T>(_ description: String, _ condition: () -> T?) throws -> T {
    let deadline = Date().addingTimeInterval(8)
    repeat {
        if let result = condition() { return result }
        RunLoop.current.run(until: Date().addingTimeInterval(0.1))
    } while Date() < deadline
    throw CheckError(reason: "Timed out waiting for \(description).")
}
func press(_ element: AXUIElement) throws {
    guard AXUIElementPerformAction(element, kAXPressAction as CFString) == .success else {
        throw CheckError(reason: "The accessibility press failed.")
    }
}
func verify(_ path: String) throws {
    guard AXIsProcessTrusted() else { throw CheckError(reason: "Accessibility access is required for this UI test.") }
    let url = URL(fileURLWithPath: path).standardizedFileURL
    let config = NSWorkspace.OpenConfiguration()
    config.createsNewApplicationInstance = true
    let state = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
    try FileManager.default.createDirectory(at: state, withIntermediateDirectories: false)
    config.environment = ["MACCTL_UI_TEST_STATE": state.path]
    var launch: Result<NSRunningApplication, Error>?
    NSWorkspace.shared.openApplication(at: url, configuration: config) { process, error in
        if let process { launch = .success(process) }
        else { launch = .failure(error ?? CheckError(reason: "The app did not launch.")) }
    }
    let process = try wait("test app launch") { launch }.get()
    defer {
        process.terminate()
        _ = try? wait("test app exit") { process.isTerminated ? true : nil }
        try? FileManager.default.removeItem(at: state)
    }
    let app = AXUIElementCreateApplication(process.processIdentifier)
    let main = try wait("main window") { children(app, key: kAXWindowsAttribute).first }
    guard let close = attribute(main, kAXCloseButtonAttribute) else { throw CheckError(reason: "Missing close button.") }
    try press(close as! AXUIElement)
    _ = try wait("closed window") { children(app, key: kAXWindowsAttribute).isEmpty ? true : nil }
    let icon = try wait("status item after window close") { () -> AXUIElement? in
        guard let menu = attribute(app, kAXExtrasMenuBarAttribute) else { return nil }
        return children(menu as! AXUIElement).first
    }
    try press(icon)
    let open = try wait("Open Mac Cleanup in status popover") { element(app, label: "Open Mac Cleanup") }
    try press(open)
    _ = try wait("reopened main window") {
        children(app, key: kAXWindowsAttribute).first { attribute($0, kAXCloseButtonAttribute) != nil }
    }
    print("Passed window close, status-item click, popover, and reopen for \(path)")
}
do {
    guard CommandLine.arguments.count == 2 else { throw CheckError(reason: "Supply one test app bundle path.") }
    try verify(CommandLine.arguments[1])
} catch { FileHandle.standardError.write(Data((error.localizedDescription + "\n").utf8)); exit(1) }
