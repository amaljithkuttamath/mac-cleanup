import XCTest

@testable import MacctlKit

final class MacctlKitTests: XCTestCase {
  func testAdvancedOptionsPreserveScopeAndRequiredInputs() throws {
    let schema = try JSON.parse(
      #"{"type":"object","required":["budget_ms"],"properties":{"roots":{"type":"array","items":{"type":"string"}},"limit":{"type":"integer","default":20},"max_bytes":{"type":"integer","default":268435456},"budget_ms":{"type":"integer"},"time_range":{"type":"string"},"include_active":{"type":"boolean"}}}"#
    )
    let fields = Fields.flatten(schema)
    XCTAssertEqual(fields.filter(\.isAdvanced).map(\.key), ["limit", "max_bytes"])
    let values = Fields.initialValues(fields).merging(
      ["roots": "/tmp/fixture", "budget_ms": "5000", "time_range": "all"],
      uniquingKeysWith: { _, new in new })
    let parameters = try Fields.parameters(fields, values: values)
    XCTAssertEqual(parameters["limit"], .number(20))
    XCTAssertEqual(parameters["max_bytes"], .number(268_435_456))
    XCTAssertEqual(parameters["roots"], .array([.string("/tmp/fixture")]))
    XCTAssertEqual(parameters["budget_ms"], .number(5000))
    XCTAssertEqual(parameters["time_range"], .string("all"))
  }

  func testImagesFromDifferentGroupsRequireSeparateReviews() throws {
    let rows = ResultRow.extract(
      try JSON.parse(
        "{\"groups\":[{\"id\":\"g1\",\"members\":[{\"path\":{\"display\":\"/tmp/a.png\"}}]},{\"id\":\"g2\",\"members\":[{\"path\":{\"display\":\"/tmp/b.png\"}}]}]}"
      ))
    XCTAssertThrowsError(try ImageSelection.validate(rows))
    XCTAssertNoThrow(try ImageSelection.validate(Array(rows.prefix(1))))
  }
  func testMonitorAlertsRequireSustainedLoadAndDoNotInventMissingValues() throws {
    var rules = MonitorAlerts()
    let high = MonitorSnapshot(
      try JSON.parse(
        "{\"cpu\":{\"utilization_percent\":99},\"memory\":{\"pressure\":\"critical\"}}"))
    XCTAssertTrue(rules.observe(high).isEmpty)
    XCTAssertTrue(rules.observe(high).isEmpty)
    XCTAssertEqual(Set(rules.observe(high).map(\.id)), Set(["cpu", "memory"]))
    XCTAssertTrue(rules.observe(MonitorSnapshot(.null)).isEmpty)
    XCTAssertTrue(rules.observe(high).isEmpty)
  }
  func testMonitorMissingMetricsRemainUnavailable() throws {
    let snapshot = MonitorSnapshot(
      try JSON.parse(
        "{\"cpu\":{\"utilization_percent\":101},\"memory\":{},\"network\":{\"interfaces\":[]},\"battery\":{\"availability\":\"not_present\"}}"
      ))
    XCTAssertNil(snapshot.cpu)
    XCTAssertNil(snapshot.received)
    XCTAssertNil(snapshot.batteryPercent)
    XCTAssertEqual(snapshot.pressure, "unknown")
    XCTAssertEqual(MonitorSnapshot.byteText(nil), "Unavailable")
    XCTAssertEqual(snapshot.cpuText(isLoading: false), "Unavailable")
    XCTAssertEqual(snapshot.cpuText(isLoading: true), "Measuring…")
    XCTAssertEqual(snapshot.receivedText, "Unavailable")
    XCTAssertEqual(snapshot.primaryInterfaceText, "Unavailable")
    let noRoute = MonitorSnapshot(
      try JSON.parse("{\"network\":{\"availability\":\"available\",\"primary_interface\":null}}"))
    XCTAssertEqual(noRoute.receivedText, "No default route")
    let reset = MonitorSnapshot(
      try JSON.parse(
        "{\"network\":{\"availability\":\"available\",\"primary_interface\":\"en0\",\"interfaces\":[]}}"
      ))
    XCTAssertEqual(reset.receivedText, "Unavailable")
    XCTAssertEqual(reset.primaryInterfaceText, "en0")
  }
  func testSpaceSharesIncludeSmallAndOmittedEntriesInTheTotal() {
    let shares = SpaceShare.breakdown([1, 80, 10, 0, .nan, 2], omittedBytes: 7)
    XCTAssertEqual(shares.map(\.index), [1, 2, nil])
    XCTAssertEqual(shares.map(\.bytes), [80, 10, 10])
    XCTAssertTrue(SpaceShare.breakdown([0], omittedBytes: 0).isEmpty)
    XCTAssertEqual(SpaceShare.breakdown([], omittedBytes: 9).map(\.bytes), [9])
  }

  func testSpaceMapPreservesAreaAndFiltersInvalidSizes() {
    let tiles = SpaceMap.layout([60, 30, 10, 0, -1, Double.nan], width: 100, height: 100)
    XCTAssertEqual(tiles.count, 3)
    XCTAssertEqual(tiles.reduce(0) { $0 + $1.width * $1.height }, 10000, accuracy: 0.001)
    for tile in tiles {
      XCTAssertGreaterThanOrEqual(tile.x, 0)
      XCTAssertGreaterThanOrEqual(tile.y, 0)
      XCTAssertLessThanOrEqual(tile.x + tile.width, 100.001)
      XCTAssertLessThanOrEqual(tile.y + tile.height, 100.001)
    }
  }

  func testPermanentReviewRequiresAcceptanceAndKeepsIdempotency() throws {
    let plan: JSON = .object([
      "id": .string("p_test"), "digest": .string("sha256:abc"),
      "actions": .array([.object(["irreversible": .bool(true)])]),
    ])
    let frozen = try FrozenReview(plan: plan)
    XCTAssertThrowsError(try frozen.applyParameters(acceptedIrreversible: false))
    let first = try frozen.applyParameters(acceptedIrreversible: true)
    XCTAssertEqual(first, try frozen.applyParameters(acceptedIrreversible: true))
    XCTAssertEqual(first["accept_digest"], plan["digest"])
    XCTAssertThrowsError(try FrozenReview(plan: .object([:])))
  }
  func testPolicyConfirmationPinsTheInspectedAuthority() throws {
    let record: JSON = .object([
      "id": .string("pol_test"), "version": .number(3),
      "policy": .object([
        "name": .string("Limited caches"), "roots": .array([.string("/tmp/fixture")]),
      ]),
    ])
    let pinned = try FrozenPolicy(record: record, requested: .object(["id": .string("pol_test")]))
    XCTAssertEqual(pinned.parameters["version"], .number(3))
    XCTAssertEqual(pinned.authority, record["policy"])
    XCTAssertThrowsError(
      try FrozenPolicy(
        record: record, requested: .object(["id": .string("pol_test"), "version": .number(2)])))
    XCTAssertThrowsError(
      try FrozenPolicy(record: record, requested: .object(["id": .string("pol_other")])))
  }
  func testLossyPathsCannotBecomeMutationTargets() throws {
    let rows = ResultRow.extract(
      try JSON.parse(
        """
        {"items":[{"path":{"display":"/tmp/lossy","bytes_base64":"/w=="}}]}
        """))
    XCTAssertNil(rows.first?.target(for: "files.trash"))
  }
  func testSchemaFieldsPreserveTypesAndRejectInvalidNumbers() throws {
    let schema = try JSON.parse(
      """
      {"$defs":{"Policy":{"type":"object","properties":{"name":{"type":"string"},"max_items":{"type":"integer","minimum":1},"roots":{"type":"array","items":{"type":"string"}}},"required":["name","max_items","roots"]}},"type":"object","properties":{"policy":{"$ref":"#/$defs/Policy"}}}
      """)
    let fields = Fields.flatten(schema)
    let values = [
      "policy.name": "My policy", "policy.max_items": "5", "policy.roots": "/tmp/a b\n/tmp/c",
    ]
    let params = try Fields.parameters(fields, values: values)
    XCTAssertEqual(params["policy"]["max_items"], .number(5))
    XCTAssertEqual(params["policy"]["roots"].array.count, 2)
    var invalid = values
    invalid["policy.max_items"] = "0"
    XCTAssertThrowsError(try Fields.parameters(fields, values: invalid))
    invalid["policy.max_items"] = "1.2"
    XCTAssertThrowsError(try Fields.parameters(fields, values: invalid))
  }
  func testDuplicateMembersAreIndividuallyReviewable() throws {
    let data = try JSON.parse(
      """
      {"groups":[{"id":"g1","logical_bytes_each":20,"suggested_keeper":{"display":"/tmp/a"},"members":[{"path":{"display":"/tmp/a"}},{"path":{"display":"/tmp/b"}}]}]}
      """)
    let rows = ResultRow.extract(data)
    XCTAssertEqual(rows.count, 2)
    XCTAssertEqual(rows[1].target(for: "duplicates.trash"), "/tmp/b")
    XCTAssertEqual(rows[1].value["suggested_keeper"]["display"], .string("/tmp/a"))
  }
  func client() throws -> (EngineClient, URL) {
    guard let binary = ProcessInfo.processInfo.environment["MACCTL_TEST_ENGINE"] else {
      throw XCTSkip("Set MACCTL_TEST_ENGINE to run bundled-engine integration tests.")
    }
    let dir = FileManager.default.temporaryDirectory.appendingPathComponent(
      "macctl-ui-tests-" + UUID().uuidString)
    try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
    return (
      EngineClient(
        executable: URL(fileURLWithPath: binary),
        stateDirectory: dir.appendingPathComponent("state")), dir
    )
  }
  func testEveryToolMapsToRealEngineSchemas() async throws {
    let (engine, dir) = try client()
    defer { try? FileManager.default.removeItem(at: dir) }
    XCTAssertGreaterThanOrEqual(Catalog.tools.count, 30)
    XCTAssertEqual(Set(Catalog.tools.map(\.id)).count, Catalog.tools.count)
    for tool in Catalog.tools {
      for operation in tool.operations {
        let response = try await engine.call("schema", .object(["method": .string(operation.id)]))
        XCTAssertTrue(response.succeeded, "\(operation.id): \(response.failureMessage ?? "")")
        let fields = Fields.flatten(response.data["input"], only: operation.fields)
        for key in operation.fields {
          XCTAssertTrue(
            fields.contains { $0.id == key || $0.id.hasPrefix(key + ".") },
            "\(operation.id) has no field \(key)")
        }
      }
      for action in tool.actions {
        let response = try await engine.call(
          "schema", .object(["method": .string("action." + action)]))
        XCTAssertTrue(response.succeeded, action)
        XCTAssertFalse(Fields.flatten(response.data["input"]).isEmpty)
      }
    }
  }
  func testCleanupReviewSeparatesRecoverableFilesAndPermanentTrash() async throws {
    let (engine, dir) = try client()
    defer { try? FileManager.default.removeItem(at: dir) }
    let home = dir.appendingPathComponent("fixture-home").resolvingSymlinksInPath()
    let cache = home.appendingPathComponent("Library/Caches/example.cache")
    let trash = home.appendingPathComponent(".Trash/disposable.txt")
    for url in [cache, trash] {
      try FileManager.default.createDirectory(
        at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
      try Data("disposable cleanup fixture".utf8).write(to: url)
    }
    let scan = try await job(
      engine, "cleanup.inspect",
      .object([
        "home": .string(home.path), "include_shared": .bool(false),
        "include_external_trash": .bool(false),
      ]))
    XCTAssertTrue(scan.succeeded, scan.failureMessage ?? "")
    func review(_ action: String, _ url: URL) async throws -> FrozenReview {
      let r = try await engine.call(
        "plan.create",
        .object([
          "actions": .array([
            .object([
              "action": .string(action), "target": .string(url.path),
              "options": .object([
                "home": .string(home.path), "acknowledge_activity_unknown": .bool(true),
              ]),
            ])
          ])
        ]))
      XCTAssertTrue(r.succeeded, r.failureMessage ?? "")
      return try FrozenReview(plan: r.data)
    }
    let cacheReview = try await review("cleanup.trash", cache)
    XCTAssertFalse(cacheReview.irreversible)
    let trashReview = try await review("cleanup.purge", trash)
    var all = CleanupSelection(report: scan.data)
    all.selectAll()
    let requests = all.selected.map { item -> JSON in
      var request = item.request.object
      request["options"] = .object([
        "home": .string(home.path), "acknowledge_activity_unknown": .bool(true),
      ])
      return .object(request)
    }
    let combined = try await engine.call("plan.create", .object(["actions": .array(requests)]))
    XCTAssertTrue(combined.succeeded, combined.failureMessage ?? "")
    let combinedReview = try CleanupSelection.freeze(plan: combined.data, items: all.selected)
    XCTAssertThrowsError(try combinedReview.applyParameters(acceptedIrreversible: false))
    XCTAssertThrowsError(try CleanupSelection.freeze(plan: cacheReview.plan, items: all.selected))
    XCTAssertTrue(trashReview.irreversible)
    XCTAssertThrowsError(try trashReview.applyParameters(acceptedIrreversible: false))
    XCTAssertTrue(FileManager.default.fileExists(atPath: trash.path))
    let result = try await job(
      engine, "plan.apply", try trashReview.applyParameters(acceptedIrreversible: true))
    XCTAssertTrue(result.succeeded, result.failureMessage ?? "")
    XCTAssertFalse(FileManager.default.fileExists(atPath: trash.path))
    XCTAssertTrue(FileManager.default.fileExists(atPath: cache.path))
  }

  func testOpenCleanupItemIsSkippedAndRemainingFixtureCanBeCleaned() async throws {
    let (engine, directory) = try client()
    defer { try? FileManager.default.removeItem(at: directory) }
    let home = directory.appendingPathComponent("home").resolvingSymlinksInPath()
    let busy = home.appendingPathComponent("Library/Caches/example/active.db")
    let idle = home.appendingPathComponent(".Trash/disposable-test-file")
    for url in [busy, idle] {
      try FileManager.default.createDirectory(at: url.deletingLastPathComponent(),
                                              withIntermediateDirectories: true)
      try Data("local test fixture".utf8).write(to: url)
    }
    let handle = try FileHandle(forReadingFrom: busy)
    defer { try? handle.close() }
    let options: JSON = .object(["home": .string(home.path), "acknowledge_activity_unknown": .bool(true)])
    let parent = busy.deletingLastPathComponent().path
    let response = try await engine.call("plan.create", .object([
      "available_cleanup_only": .bool(true),
      "actions": .array([
        .object(["action": .string("cleanup.trash"), "target": .string(parent), "options": options]),
        .object(["action": .string("cleanup.purge"), "target": .string(idle.path), "options": options]),
      ])
    ]))
    XCTAssertTrue(response.succeeded, response.failureMessage ?? "")
    XCTAssertEqual(response.data["skipped"].array.map { $0["path"].text }, [parent])
    let targets = response.data["actions"].array.map { URL(fileURLWithPath: $0["params"]["path"]["display"].text) }
    XCTAssertEqual(targets.count, 1)
    let planned = try FileManager.default.attributesOfItem(atPath: XCTUnwrap(targets.first).path)
    let expected = try FileManager.default.attributesOfItem(atPath: idle.path)
    XCTAssertEqual(planned[.systemFileNumber] as? NSNumber, expected[.systemFileNumber] as? NSNumber)
    let prepared = try FrozenReview(plan: response.data)
    let pending = try FileHandle(forReadingFrom: idle)
    let invalid = try await engine.call("plan.validate", .object(["id": .string(prepared.id)]))
    try pending.close()
    XCTAssertFalse(invalid.succeeded)
    let done = try await job(engine, "plan.apply", try prepared.applyParameters(acceptedIrreversible: true))
    XCTAssertTrue(done.succeeded, done.failureMessage ?? "")
    XCTAssertFalse(FileManager.default.fileExists(atPath: idle.path))
    XCTAssertEqual(try handle.readToEnd(), Data("local test fixture".utf8))
  }

  func testChangedDirectoryDoesNotBlockUnchangedCleanupItem() async throws {
    let (engine, directory) = try client()
    defer { try? FileManager.default.removeItem(at: directory) }
    let home = directory.appendingPathComponent("home")
    let changing = home.appendingPathComponent(".Trash/first")
    let stable = home.appendingPathComponent(".Trash/second")
    try FileManager.default.createDirectory(at: changing, withIntermediateDirectories: true)
    try Data("unchanged".utf8).write(to: stable)
    let requests = [changing, stable].map { url in
      JSON.object(["action": .string("cleanup.purge"), "target": .string(url.path),
        "options": .object(["home": .string(home.path), "acknowledge_activity_unknown": .bool(true)])])
    }
    let response = try await engine.call("plan.create", .object([
      "available_cleanup_only": .bool(true), "actions": .array(requests)
    ]))
    let plan = try FrozenReview(plan: response.data)
    let newcomer = changing.appendingPathComponent("added-after-review")
    try Data("keep this".utf8).write(to: newcomer)
    let strict = try await engine.call("plan.apply", try plan.applyParameters(acceptedIrreversible: true))
    XCTAssertFalse(strict.succeeded)
    XCTAssertTrue(FileManager.default.fileExists(atPath: stable.path))
    var options = try plan.applyParameters(acceptedIrreversible: true).object
    options["skip_unavailable_cleanup"] = .bool(true)
    let result = try await job(engine, "plan.apply", .object(options))
    XCTAssertEqual(result.data["state"].string, "completed_with_skips", result.failureMessage ?? "")
    XCTAssertEqual(result.data["actions"].array.map { $0["state"].text }, ["skipped", "completed"])
    XCTAssertEqual(try Data(contentsOf: newcomer), Data("keep this".utf8))
    XCTAssertFalse(FileManager.default.fileExists(atPath: stable.path))
    let replay = try await engine.call("plan.apply", .object(options))
    XCTAssertEqual(replay.data, result.data)
  }

  func testCleanupJobPublishesDurableItemCountsIncludingSkips() async throws {
    let (engine, directory) = try client()
    defer { try? FileManager.default.removeItem(at: directory) }
    let home = directory.appendingPathComponent("home")
    let trash = home.appendingPathComponent(".Trash")
    try FileManager.default.createDirectory(at: trash, withIntermediateDirectories: true)
    let targets = (0..<8).map { trash.appendingPathComponent("progress-fixture-\($0)") }
    let options: JSON = .object(["home": .string(home.path), "acknowledge_activity_unknown": .bool(true)])
    for file in targets { try Data("test".utf8).write(to: file) }
    let actions = targets.map { JSON.object(["action": .string("cleanup.purge"),
        "target": .string($0.path), "options": options]) }
    let plan = try await engine.call("plan.create", .object(["available_cleanup_only": .bool(true),
                                                             "actions": .array(actions)]))
    let review = try FrozenReview(plan: plan.data)
    try Data("preserve this changed item".utf8).write(to: targets[1])
    var params = try review.applyParameters(acceptedIrreversible: true).object
    params["skip_unavailable_cleanup"] = .bool(true)
    let start = try await engine.call("jobs.start", .object(["request": .object([
      "api_version": .number(1), "method": .string("plan.apply"), "params": .object(params)])]))
    let id = try XCTUnwrap(start.data["id"].string)
    var lastProcessed = 0
    for _ in 0..<150 {
      let state = try await engine.call("jobs.inspect", .object(["id": .string(id)]))
      if let progress = CleanupProgress(state.data["cleanup_progress"]) {
        XCTAssertEqual(progress.total, targets.count)
        XCTAssertGreaterThanOrEqual(progress.processed, lastProcessed)
        lastProcessed = progress.processed
      }
      if !state.data["result"].isNull {
        let final = try XCTUnwrap(CleanupProgress(state.data["cleanup_progress"]))
        XCTAssertEqual(final.cleaned, 7)
        XCTAssertEqual(final.skipped, 1)
        XCTAssertEqual(final.processed, final.total)
        XCTAssertEqual(state.data["result"]["data"]["state"].string, "completed_with_skips")
        return
      }
      try await Task.sleep(nanoseconds: 50_000_000)
    }
    XCTFail("Fixture cleanup did not finish")
  }

  func testAvailableCleanupCanMoveAndRestoreDisposableCache() async throws {
    let (engine, directory) = try client()
    defer { try? FileManager.default.removeItem(at: directory) }
    let home = directory.appendingPathComponent("home")
    let cache = home.appendingPathComponent("Library/Caches/macctl-test-" + UUID().uuidString)
    try FileManager.default.createDirectory(at: cache.deletingLastPathComponent(),
                                            withIntermediateDirectories: true)
    try Data("restore my contents".utf8).write(to: cache)
    let request: JSON = .object(["action": .string("cleanup.trash"),
      "target": .string(cache.resolvingSymlinksInPath().path),
      "options": .object(["home": .string(home.resolvingSymlinksInPath().path),
                          "acknowledge_activity_unknown": .bool(true)])])
    let response = try await engine.call("plan.create", .object([
      "actions": .array([request]), "available_cleanup_only": .bool(true)
    ]))
    XCTAssertTrue(response.succeeded, response.failureMessage ?? "")
    let review = try FrozenReview(plan: response.data)
    XCTAssertFalse(review.irreversible)
    let done = try await job(engine, "plan.apply", try review.applyParameters(acceptedIrreversible: false))
    XCTAssertTrue(done.succeeded, done.failureMessage ?? "")
    XCTAssertFalse(FileManager.default.fileExists(atPath: cache.path))
    let listing = try await engine.call("trash.list", .object(["compact": .bool(true)]))
    let entry = try XCTUnwrap(listing.data["items"].array.first)
    XCTAssertEqual(entry["status"].string, "available")
    let restore = try await engine.call("trash.restore-plan", .object(["ids": .array([entry["id"]])]))
    let frozen = try FrozenReview(plan: restore.data)
    let restored = try await job(engine, "plan.apply", try frozen.applyParameters(acceptedIrreversible: false))
    XCTAssertTrue(restored.succeeded, restored.failureMessage ?? "")
    XCTAssertEqual(try Data(contentsOf: cache), Data("restore my contents".utf8))
  }

  func testRealScanReviewBackgroundApplyAndRestoreUseOnlyFixture() async throws {
    let (engine, dir) = try client()
    defer { try? FileManager.default.removeItem(at: dir) }
    let root = dir.appendingPathComponent("fixture")
    try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
    let file = root.appendingPathComponent("notes $(not-a-command) `literal`.txt")
    let original = Data("disposable integration fixture".utf8)
    try original.write(to: file)
    let scan = try await engine.call("scan", .object(["root": .string(root.path)]))
    XCTAssertTrue(scan.succeeded, scan.failureMessage ?? "")
    let candidates = try await engine.call("candidates.list", .object(["scan_id": scan.data["id"]]))
    XCTAssertEqual(ResultRow.extract(candidates.data).count, 1)
    let prepared = try await engine.call(
      "plan.create", .object(["action": .string("files.quarantine"), "target": .string(file.path)]))
    XCTAssertTrue(prepared.succeeded, prepared.failureMessage ?? "")
    let review = try FrozenReview(plan: prepared.data)
    XCTAssertTrue(
      FileManager.default.fileExists(atPath: file.path), "Preparing review must not mutate")
    let applied = try await job(
      engine, "plan.apply", try review.applyParameters(acceptedIrreversible: false))
    XCTAssertTrue(applied.succeeded, applied.failureMessage ?? "")
    XCTAssertFalse(FileManager.default.fileExists(atPath: file.path))
    let restore = try await engine.call("operations.undo-plan", .object(["id": applied.data["id"]]))
    let restoreReview = try FrozenReview(plan: restore.data)
    let restored = try await job(
      engine, "plan.apply", try restoreReview.applyParameters(acceptedIrreversible: false))
    XCTAssertTrue(restored.succeeded, restored.failureMessage ?? "")
    XCTAssertEqual(try Data(contentsOf: file), original)
  }
  func job(_ engine: EngineClient, _ method: String, _ params: JSON) async throws -> APIResponse {
    let start = try await engine.call(
      "jobs.start",
      .object([
        "request": .object(["api_version": .number(1), "method": .string(method), "params": params])
      ]))
    XCTAssertTrue(start.succeeded, start.failureMessage ?? "")
    for _ in 0..<100 {
      let state = try await engine.call("jobs.inspect", .object(["id": start.data["id"]]))
      if !state.data["result"].isNull {
        return try JSONDecoder().decode(
          APIResponse.self, from: JSONEncoder().encode(state.data["result"]))
      }
      try await Task.sleep(nanoseconds: 100_000_000)
    }
    throw ClientError.message("Fixture job did not finish in time")
  }
}
