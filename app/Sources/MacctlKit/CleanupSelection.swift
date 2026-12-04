import Foundation

public struct CleanupItem: Identifiable, Hashable, Sendable {
  public let group: String
  public let path: String
  public let name: String
  public let location: String
  public let bytes: Double
  public let action: String
  public var id: String { path }
  public var permanent: Bool { action == "cleanup.purge" }
  public var request: JSON {
    .object([
      "action": .string(action), "target": .string(path),
      "options": .object(["acknowledge_activity_unknown": .bool(true)]),
    ])
  }
}

/// A selection belongs to the scan, so browsing or filtering never changes its scope.
public struct CleanupSelection: Sendable {
  public let items: [CleanupItem]
  public private(set) var paths = Set<String>()
  public init(report: JSON) {
    var seen = Set<String>()
    items = report["groups"].array.flatMap { group in
      group["items"].array.compactMap { row -> CleanupItem? in
        guard let path = row["path"]["display"].string, path.hasPrefix("/"),
          row["path"]["bytes_base64"].isNull, row["coverage"].string == "complete",
          let action = row["action"].string,
          ["cleanup.trash", "cleanup.purge"].contains(action),
          let bytes = row["allocated_bytes"].number, bytes.isFinite, bytes >= 0,
          seen.insert(path).inserted
        else { return nil }
        return CleanupItem(
          group: group["id"].text, path: path, name: row["name"].text,
          location: row["location"].text, bytes: bytes, action: action)
      }
    }
  }
  public static func freeze(plan: JSON, items: [CleanupItem], allowRecoveryFolder: Bool = false) throws -> FrozenReview {
    let review = try FrozenReview(plan: plan)
    let actions = review.plan["actions"].array
    let targets = actions.compactMap { $0["params"]["path"]["display"].string }
    guard Set(targets) == Set(items.map(\.path)), actions.count == items.count,
      items.allSatisfy({ item in
        actions.contains {
          $0["params"]["path"]["display"].string == item.path
            && ($0["kind"].string == (item.permanent ? "trash.purge" : "files.trash")
                || (allowRecoveryFolder && !item.permanent && $0["kind"].string == "files.quarantine"))
            && $0["irreversible"].bool == item.permanent
        }
      })
    else {
      throw ClientError.message(
        "The prepared files differ from this selection. Cancel and scan again.")
    }
    return review
  }
  public var selected: [CleanupItem] { items.filter { paths.contains($0.path) } }
  public mutating func selectAll() { paths = Set(items.map(\.path)) }
  public mutating func clear() { paths.removeAll() }
  public mutating func set(_ targets: Set<String>, selected: Bool) {
    let valid = targets.intersection(Set(items.map(\.path)))
    if selected { paths.formUnion(valid) } else { paths.subtract(valid) }
  }
}

public struct CleanupProgress: Sendable {
  public let total, cleaned, skipped: Int
  public let detail: String
  public var processed: Int { cleaned + skipped }
  public var summary: String { "\(processed) of \(total) items processed" }

  public init?(_ data: JSON) {
    guard let total = data["total"].number.flatMap(Int.init(exactly:)), total > 0,
          let cleaned = data["cleaned"].number.flatMap(Int.init(exactly:)), (0...total).contains(cleaned),
          let skipped = data["skipped"].number.flatMap(Int.init(exactly:)), (0...(total-cleaned)).contains(skipped)
    else { return nil }
    self.total = total
    self.cleaned = cleaned
    self.skipped = skipped
    let item = data["item"].string ?? "item"
    switch data["phase"].string {
    case "checking": detail = "Checking " + item
    case "moving": detail = "Moving " + item
    case "deleting": detail = "Deleting " + item
    case "finishing": detail = "Saving cleanup results…"
    default: return nil
    }
  }
}
