import XCTest

@testable import MacctlKit

final class CleanupSelectionTests: XCTestCase {
  func testCleanAllIncludesEligibleGroupsAndExcludesUnreadableOrLossyTargets() throws {
    let report = try JSON.parse(
      """
      {"groups":[
        {"id":"system","items":[
          {"path":{"display":"/cache"},"coverage":"complete","action":"cleanup.trash","allocated_bytes":10},
          {"path":{"display":"/partial"},"coverage":"partial","action":"cleanup.trash","allocated_bytes":20},
          {"path":{"display":"/readonly"},"coverage":"complete","action":null,"allocated_bytes":30},
          {"path":{"display":"/lossy","bytes_base64":"YQ=="},"coverage":"complete","action":"cleanup.trash","allocated_bytes":40}]},
        {"id":"trash","items":[
          {"path":{"display":"/trash"},"coverage":"complete","action":"cleanup.purge","allocated_bytes":50},
          {"path":{"display":"/cache"},"coverage":"complete","action":"cleanup.trash","allocated_bytes":10}]}]}
      """)
    var selection = CleanupSelection(report: report)
    XCTAssertTrue(selection.paths.isEmpty)
    selection.selectAll()
    XCTAssertEqual(selection.paths, ["/cache", "/trash"])
    XCTAssertEqual(selection.selected.filter(\.permanent).count, 1)
    XCTAssertEqual(selection.selected.reduce(0) { $0 + $1.bytes }, 60)
    let capturedReview = selection.selected
    selection.set(["/cache"], selected: false)
    XCTAssertEqual(selection.paths, ["/trash"])
    XCTAssertEqual(capturedReview.count, 2, "An open review keeps its captured selection")
    selection.set(["/cache", "/partial", "/invented"], selected: true)
    XCTAssertEqual(selection.paths, ["/cache", "/trash"])
    selection.clear()
    XCTAssertTrue(selection.selected.isEmpty)
  }
}
