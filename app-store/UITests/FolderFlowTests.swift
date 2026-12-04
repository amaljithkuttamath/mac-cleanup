import XCTest

final class FolderFlowTests: XCTestCase {
    func testChooseReviewCancelAndTrash() throws {
        continueAfterFailure = false
        let fm = FileManager.default
        guard let path = ProcessInfo.processInfo.environment["MAC_CLEANUP_UI_FIXTURE"] else {
            throw XCTSkip("Run scripts/test-store.sh to create an external disposable folder.")
        }
        let root = URL(fileURLWithPath: path)
        XCTAssertEqual(root.lastPathComponent, "Sample Downloads")
        XCTAssertEqual(root.deletingLastPathComponent().deletingLastPathComponent().path, "/private/tmp")
        XCTAssertTrue(root.deletingLastPathComponent().lastPathComponent.hasPrefix("mac-cleanup-ui."))
        let selected = root.appendingPathComponent("Draft export.mov")
        let keep = root.appendingPathComponent("Keep.txt")
        XCTAssertEqual(try Data(contentsOf: selected), Data(repeating: 0, count: 524288))
        executionTimeAllowance = 90
        let app = XCUIApplication()
        app.launch()
        app.buttons["Choose Folder…"].click()
        app.typeKey("g", modifierFlags: [.command, .shift])
        app.typeText(root.path)
        app.typeKey(.return, modifierFlags: [])
        let choose = app.buttons["OKButton"].firstMatch
        XCTAssertTrue(choose.waitForExistence(timeout: 5))
        choose.click()
        let file = app.staticTexts["Draft export.mov"]
        XCTAssertTrue(file.waitForExistence(timeout: 15))
        file.click()
        let screenshot = XCTAttachment(screenshot: app.windows.firstMatch.screenshot())
        screenshot.name = "Folder results"
        screenshot.lifetime = .keepAlways
        add(screenshot)
        app.buttons["Review Selection…"].click()
        app.buttons["Cancel"].click()
        XCTAssertTrue(fm.fileExists(atPath: selected.path))
        app.buttons["Review Selection…"].click()
        app.buttons["Move to Trash"].click()
        XCTAssertTrue(app.staticTexts["1 file moved to Trash."].waitForExistence(timeout: 15))
        XCTAssertFalse(fm.fileExists(atPath: selected.path))
        XCTAssertEqual(try Data(contentsOf: keep), Data(repeating: 0, count: 2))
    }
}
