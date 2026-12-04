import AppKit
import MacctlKit
import SwiftUI

@MainActor final class AppModel: ObservableObject {
  let monitors = MonitorModel()
  let statusBar = StatusBarController()
  var openMainWindow: (() -> Void)?
  @Published var destination: String? = "home"
  @Published var search = ""
  @Published var diskFree: Int64?
  @Published var diskTotal: Int64?
  @Published var diskUpdated: Date?
  @Published var diskUnavailable = false
  @Published var activeJob: String?
  @Published var jobStage = ""
  @Published var cleanupProgress: CleanupProgress?
  @Published var error: String?
  @Published var review: FrozenReview?
  @Published var applying = false
  private var startingJob = false
  @Published var cleanupOutcome: String?
  @Published var resultNotice: String?
  @AppStorage("appearance") var appearance = "system"
  @AppStorage("menuBarEnabled") var menuBarEnabled = true
  @AppStorage("offline") var offline = false
  let cleanup = CleanupModel()
  let spaceExplorer = StorageModel()
  private var workspaces: [String: ToolModel] = [:]
  var client: EngineClient {
    let bundle = Bundle.main.bundleURL.appendingPathComponent("Contents/Helpers/macctl")
    let state =
      ProcessInfo.processInfo.environment["MACCTL_UI_TEST_STATE"].map { URL(fileURLWithPath: $0) }
      ?? FileManager.default.homeDirectoryForCurrentUser.appendingPathComponent(
        "Library/Application Support/macctl")
    return EngineClient(executable: bundle, stateDirectory: state, offline: offline)
  }
  var colorScheme: ColorScheme? {
    appearance == "dark" ? .dark : appearance == "light" ? .light : nil
  }
  func workspace(_ tool: Tool) -> ToolModel {
    if let model = workspaces[tool.id] { return model }
    let model = ToolModel(tool: tool, app: self)
    workspaces[tool.id] = model
    return model
  }
  func navigate(_ id: String) {
    destination = id
    search = ""
  }
  func refreshDisk() async {
    let root = FileManager.default.homeDirectoryForCurrentUser
    let values = await Task.detached { () -> (Int64?, Int64?) in
      let result = try? root.resourceValues(forKeys: [
        .volumeTotalCapacityKey, .volumeAvailableCapacityKey,
      ])
      return (
        result?.volumeTotalCapacity.map(Int64.init), result?.volumeAvailableCapacity.map(Int64.init)
      )
    }.value
    diskTotal = values.0
    diskFree = values.1
    diskUnavailable = values.0 == nil || values.1 == nil
    diskUpdated = diskUnavailable ? nil : Date()
  }
  func perform(_ method: String, params: JSON, background: Bool = false) async throws -> APIResponse
  {
    let engine = client
    if !background { return try await engine.call(method, params) }
    guard activeJob == nil && !startingJob else {
      throw ClientError.message(
        "A job is already running. Follow it in Background Jobs or request a safe stop first.")
    }
    startingJob = true
    defer { startingJob = false }
    let cleaning = method == "plan.apply" && params["skip_unavailable_cleanup"].bool == true
    cleanupProgress = nil
    jobStage = cleaning ? "Preparing cleanup…" : "Starting…"
    let started = try await engine.call(
      "jobs.start",
      .object([
        "detach": .bool(true),
        "request": .object(["api_version": .number(1), "method": .string(method), "params": params]
        ),
      ]))
    guard started.succeeded, let id = started.data["id"].string else {
      throw ClientError.message(started.failureMessage ?? "The background job could not start.")
    }
    activeJob = id
    UserDefaults.standard.set(id, forKey: "lastJobID")
    defer {
      activeJob = nil
      cleanupProgress = nil
      jobStage = ""
    }
    while true {
      let response = try await engine.call("jobs.inspect", .object(["id": .string(id)]))
      guard response.succeeded else {
        throw ClientError.message(
          response.failureMessage
            ?? "Could not inspect this job. Its ID is saved in Background Jobs.")
      }
      let status = response.data["status"].string ?? "unknown"
      jobStage =
        response.data["cancel_requested"].bool == true
        ? "Stopping after the current action…" : displayLabel(status)
      if cleaning && status == "running", response.data["cancel_requested"].bool != true {
        cleanupProgress = CleanupProgress(response.data["cleanup_progress"])
        jobStage = cleanupProgress?.summary ?? "Preparing cleanup…"
      } else if method == "cleanup.inspect" && status == "running", response.data["cancel_requested"].bool != true {
        jobStage = "Checking cleanup locations…"
      }
      if status == "running", response.data["cancel_requested"].bool != true,
        let visited = response.data["visited_entries"].number
      {
        jobStage = "\(Int(visited).formatted()) entries inspected"
      }
      if ["succeeded", "failed", "cancelled", "interrupted"].contains(status) {
        if !response.data["result"].isNull {
          return try JSONDecoder().decode(
            APIResponse.self, from: JSONEncoder().encode(response.data["result"]))
        }
        throw ClientError.message(
          response.data["error"]["message"].string
            ?? "Job \(status). Inspect Background Jobs and Activity before retrying.")
      }
      try await Task.sleep(nanoseconds: 500_000_000)
    }
  }
  func requestStop() async {
    guard let id = activeJob else { return }
    do {
      let response = try await client.call("jobs.cancel", .object(["id": .string(id)]))
      if response.succeeded {
        jobStage = "Stopping after the current action…"
      } else {
        error = response.failureMessage
      }
    } catch { self.error = error.localizedDescription }
  }
  func apply(_ frozen: FrozenReview, irreversible: Bool) async {
    guard !applying else { return }
    applying = true
    defer { applying = false }
    do {
      let fromCleanup = cleanup.reviewID == frozen.id
      var params = try frozen.applyParameters(acceptedIrreversible: irreversible).object
      if fromCleanup {
        // The executor verifies the frozen digest and checks each item just before acting.
        params["skip_unavailable_cleanup"] = .bool(true)
      } else {
        let validation = try await client.call("plan.validate", .object(["id": .string(frozen.id)]))
        guard validation.succeeded else {
          throw ClientError.message(validation.failureMessage ?? "This plan is no longer valid. Create a new review.")
        }
      }
      let result = try await perform("plan.apply", params: .object(params), background: true)
      if fromCleanup && result.data["id"].isNull {
        throw ClientError.message(result.failureMessage ?? "Cleanup couldn’t start. Check the files again.")
      }
      if fromCleanup {
        cleanup.finishReview()
        cleanup.reviewID = nil
      }
      review = nil
      let actions = result.data["actions"].array
      let completed = actions.filter { $0["state"].string == "completed" }
      let skipped = actions.filter { $0["state"].string == "skipped" }
      let finished = ["completed", "completed_with_skips"].contains(result.data["state"].text)
      let recovered = completed.contains { ["files.trash", "files.quarantine"].contains($0["action"]["kind"].text) }
      if fromCleanup && finished {
        var notice = "Last cleanup: \(completed.count) cleaned, \(skipped.count) skipped."
        if !skipped.isEmpty {
          notice += " Skipped items were left in place. Scan again to review them."
        }
        cleanupOutcome = notice
        resultNotice = notice
      } else {
        cleanupOutcome = nil
        resultNotice = finished ? "Operation recorded." : (result.failureMessage ?? "Check the outcome of each item in Activity.")
      }
      navigate(fromCleanup && finished && recovered ? "trash" : "activity")
      if let tool = Catalog.tool("activity") { workspace(tool).accept(result) }
      await refreshDisk()
    } catch { self.error = error.localizedDescription }
  }
}

@MainActor final class ToolModel: ObservableObject {
  let tool: Tool
  unowned let app: AppModel
  @Published var operationID: String
  @Published var fields: [InputField] = []
  @Published var values: [String: String] = [:]
  @Published var response: APIResponse?
  @Published var data: JSON = .null
  @Published var busy = false
  @Published var loadingSchema = false
  @Published var error: String?
  @Published var selection: Set<String> = []
  @Published var filter = ""
  @Published var nextCursor: String?
  @Published var actionDraft: ActionDraft?
  @Published var pendingConfirmation: ConfirmedRequest?
  private var lastParams: JSON = .object([:])
  private var resultMethod = ""
  init(tool: Tool, app: AppModel) {
    self.tool = tool
    self.app = app
    operationID = tool.operations.first?.id ?? ""
  }
  var operation: ToolOperation {
    tool.operations.first { $0.id == operationID } ?? tool.operations[0]
  }
  var rows: [ResultRow] {
    ResultRow.extract(data, filter: tool.filter).filter {
      filter.isEmpty || ($0.title + " " + $0.subtitle).localizedCaseInsensitiveContains(filter)
    }
  }
  var selectedRows: [ResultRow] { rows.filter { selection.contains($0.id) } }
  func loadSchema() async {
    let selected = operation
    loadingSchema = true
    error = nil
    defer { loadingSchema = false }
    do {
      let schema = try await app.client.call("schema", .object(["method": .string(selected.id)]))
      guard schema.succeeded else {
        throw ClientError.message(schema.failureMessage ?? "Could not load this tool.")
      }
      guard selected.id == operationID else { return }
      fields = Fields.flatten(schema.data["input"], only: selected.fields)
      values = Fields.initialValues(fields, overrides: selected.defaults)
      if let first = selectedRows.first {
        if !first.value["id"].isNull {
          values["id"] = first.value["id"].text
          values["ids"] = selectedRows.compactMap { $0.value["id"].string }.joined(separator: "\n")
        }
        if let path = first.path { values["path"] = path }
        if let pid = first.value["pid"].number { values["pid"] = String(Int(pid)) }
        if !first.value["version"].isNull { values["version"] = first.value["version"].text }
      }
    } catch { self.error = error.localizedDescription }
  }
  func submit() async {
    let chosen = operation
    do {
      var params = try Fields.parameters(fields, values: values, base: chosen.defaults)
      var authority: JSON? = nil
      if chosen.id == "policies.run" {
        let inspection = try await app.client.call(
          "policies.inspect", .object(["id": params["id"]]))
        guard inspection.succeeded else {
          throw ClientError.message(inspection.failureMessage ?? "Could not inspect this policy.")
        }
        let policy = try FrozenPolicy(record: inspection.data, requested: params)
        params = policy.parameters
        authority = policy.authority
      }
      if ["storage.usage", "storage.large", "storage.old", "duplicates.scan", "security.scan"]
        .contains(chosen.id),
        params["root"].string == nil && params["roots"].array.isEmpty
      {
        throw ClientError.message(
          "Choose a folder first. This tool never scans your whole Mac implicitly.")
      }
      if let message = chosen.confirmation {
        pendingConfirmation = ConfirmedRequest(
          operation: chosen, params: params, message: message, authority: authority)
      } else {
        await execute(chosen, params: params)
      }
    } catch { self.error = error.localizedDescription }
  }
  func execute(_ op: ToolOperation, params: JSON) async {
    guard !busy else { return }
    busy = true
    error = nil
    defer { busy = false }
    do {
      let result = try await app.perform(op.id, params: params, background: op.background)
      accept(result)
      lastParams = params
      resultMethod = op.id
      if result.succeeded && op.createsPlan { app.review = try FrozenReview(plan: result.data) }
      if result.succeeded && ["scan", "storage.usage"].contains(op.id),
        let id = result.data["id"].string
      {
        let pageParams: JSON = .object(["scan_id": .string(id), "limit": .number(100)])
        let page = try await app.client.call("candidates.list", pageParams)
        if page.succeeded {
          data = .object([
            "scan": result.data,
            "items": page.data["items"].isNull ? page.data["candidates"] : page.data["items"],
          ])
          nextCursor = page.meta["next_cursor"].string
          resultMethod = "candidates.list"
          lastParams = pageParams
        }
      }
    } catch { self.error = error.localizedDescription }
  }
  var hasStagedUpdate: Bool {
    data["status"].string == "staged_verified"
      && data["next_action"]["kind"].string == "apps.update"
      && data["next_action"]["target"].string != nil
      && data["next_action"]["options"]["source"].string != nil
  }
  func reviewStagedUpdate() async {
    guard !busy, hasStagedUpdate else { return }
    let next = data["next_action"]
    busy = true
    error = nil
    defer { busy = false }
    do {
      let result = try await app.client.call(
        "plan.create",
        .object([
          "actions": .array([
            .object([
              "action": .string("apps.update"), "target": next["target"],
              "options": next["options"],
            ])
          ])
        ]))
      guard result.succeeded else {
        throw ClientError.message(result.failureMessage ?? "Could not prepare this update.")
      }
      app.review = try FrozenReview(plan: result.data)
    } catch { self.error = error.localizedDescription }
  }
  func acceptCareResult(_ module: JSON) async {
    var envelope = module.object
    envelope["api_version"] = .number(1)
    envelope["request_id"] = .null
    envelope["warnings"] = module["warnings"].isNull ? .array([]) : module["warnings"]
    envelope["meta"] = module["meta"].isNull ? .object([:]) : module["meta"]
    do {
      let response = try JSONDecoder().decode(
        APIResponse.self, from: JSONEncoder().encode(JSON.object(envelope)))
      accept(response)
      if module["id"].string == "cleanup", let id = response.data["id"].string {
        let params: JSON = .object(["scan_id": .string(id), "limit": .number(100)])
        let page = try await app.client.call("candidates.list", params)
        guard page.succeeded else {
          throw ClientError.message(page.failureMessage ?? "Saved scan candidates unavailable")
        }
        data = .object([
          "scan": response.data,
          "items": page.data["items"].isNull ? page.data["candidates"] : page.data["items"],
        ])
        lastParams = params
        resultMethod = "candidates.list"
        nextCursor = page.meta["next_cursor"].string
      }
    } catch { self.error = error.localizedDescription }
  }
  func accept(_ result: APIResponse) {
    error = nil
    response = result
    data = result.data
    selection = []
    nextCursor = result.meta["next_cursor"].string
    if !result.succeeded {
      error = result.failureMessage ?? "The engine could not complete this request."
    }
  }
  func nextPage() async {
    guard let cursor = nextCursor, !busy else { return }
    var params = lastParams.object
    params["cursor"] = .string(cursor)
    let op = ToolOperation(resultMethod, "Next page")
    await execute(op, params: .object(params))
  }
  func prepareAction(_ kind: String) async {
    guard !busy else { return }
    busy = true
    error = nil
    defer { busy = false }
    do {
      let schema = try await app.client.call(
        "schema", .object(["method": .string("action." + kind)]))
      guard schema.succeeded else {
        throw ClientError.message(schema.failureMessage ?? "Action schema unavailable.")
      }
      let selected = selectedRows
      if kind == "images.trash" { try ImageSelection.validate(selected) }
      let targets = selected.compactMap { $0.target(for: kind) }
      if !selected.isEmpty && targets.count != selected.count {
        throw ClientError.message(
          "This selection is not a valid target for that action. Open its details and choose an exact supported target."
        )
      }
      let fields = Fields.flatten(schema.data["input"]).filter {
        $0.id != "options.home" && !(kind != "files.restore" && $0.id == "options.destination")
          && !(kind == "privacy.clear"
            && ["options.time_range", "options.start_unix_ms", "options.end_unix_ms"].contains(
              $0.id))
      }
      var values = Fields.initialValues(fields)
      values["target"] = targets.first ?? ""
      if let row = selected.first {
        if ["duplicates.trash", "images.trash"].contains(kind),
          let keeper = row.value["suggested_keeper"]["display"].string
        {
          values["options.keeper"] = keeper
        }
        for key in ["browser", "profile", "data_type"] {
          if let value = row.value[key].string { values["options." + key] = value }
        }
      }
      if kind == "apps.uninstall" { values["options.components"] = "bundle" }
      if kind == "apps.reset" { values["options.components"] = "cache" }
      if kind == "snapshots.delete" { values["options.volume"] = self.values["volume"] ?? "/" }
      actionDraft = ActionDraft(kind: kind, fields: fields, values: values, targets: targets)
    } catch { self.error = error.localizedDescription }
  }
  func createPlan(_ draft: ActionDraft, values: [String: String]) async {
    guard !busy else { return }
    busy = true
    error = nil
    defer { busy = false }
    do {
      let input = try Fields.parameters(draft.fields, values: values)
      let targets = draft.targets.count > 1 ? draft.targets : [input["target"].text]
      let options = input["options"].isNull ? JSON.object([:]) : input["options"]
      let actions = targets.map {
        JSON.object(["action": .string(draft.kind), "target": .string($0), "options": options])
      }
      let result = try await app.client.call("plan.create", .object(["actions": .array(actions)]))
      guard result.succeeded else {
        throw ClientError.message(result.failureMessage ?? "Could not prepare this selection.")
      }
      actionDraft = nil
      app.review = try FrozenReview(plan: result.data)
    } catch { self.error = error.localizedDescription }
  }
}
struct ActionDraft: Identifiable {
  let id = UUID()
  let kind: String
  let fields: [InputField]
  let values: [String: String]
  let targets: [String]
}
struct ConfirmedRequest: Identifiable {
  let id = UUID()
  let operation: ToolOperation
  let params: JSON
  let message: String
  let authority: JSON?
}
