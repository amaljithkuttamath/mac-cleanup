import XCTest

final class FolderTests: XCTestCase {
    private var root: URL!
    override func setUpWithError() throws {
        root = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString).resolvingSymlinksInPath()
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: false)
        root = root.resolvingSymlinksInPath().standardizedFileURL
    }
    override func tearDownWithError() throws { try FileManager.default.removeItem(at: root) }
    func testScanRanksVisibleFilesAndSkipsLinksAndPackages() throws {
        let fm = FileManager.default
        for (name, size) in [("small", 1), ("big", 20), (".hidden", 50)] {
            try Data(repeating: 1, count: size).write(to: root.appendingPathComponent(name))
        }
        let package = root.appendingPathComponent("Example.app/Contents")
        try fm.createDirectory(at: package, withIntermediateDirectories: true)
        try Data([0]).write(to: package.appendingPathComponent("private"))
        try fm.createSymbolicLink(at: root.appendingPathComponent("alias"), withDestinationURL: root)
        let report = try FolderReport.scan(root)
        XCTAssertEqual(report.files.map(\.relativePath), ["big", "small"])
        XCTAssertEqual(report.inspected, 2)
    }
    func testChangedAndOutOfScopeFilesCannotBeTrashed() throws {
        let url = root.appendingPathComponent("keep")
        try Data([1]).write(to: url)
        let entry = try XCTUnwrap(FolderReport.scan(root).files.first)
        XCTAssertThrowsError(try entry.moveToTrash(in: root.appendingPathComponent("other")))
        try Data([1, 2]).write(to: url)
        XCTAssertThrowsError(try entry.moveToTrash(in: root))
        XCTAssertEqual(try Data(contentsOf: url), Data([1, 2]))
    }
    func testTrashMovesOnlyReviewedFile() throws {
        let selected = root.appendingPathComponent(UUID().uuidString)
        let keep = root.appendingPathComponent("keep")
        try Data([1]).write(to: selected)
        try Data([2]).write(to: keep)
        let entry = try XCTUnwrap(FolderReport.scan(root).files.first { $0.url.lastPathComponent == selected.lastPathComponent })
        let moved = try XCTUnwrap(try entry.moveToTrash(in: root))
        defer { try? FileManager.default.removeItem(at: moved) }
        XCTAssertEqual(try Data(contentsOf: moved), Data([1]))
        XCTAssertFalse(FileManager.default.fileExists(atPath: selected.path))
        XCTAssertEqual(try Data(contentsOf: keep), Data([2]))
    }
}
