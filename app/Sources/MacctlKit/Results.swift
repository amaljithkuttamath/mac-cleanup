import Foundation

public struct ResultRow: Identifiable, Hashable, Sendable {
  public let id: String
  public let value: JSON
  public var path: String? {
    // A lossy display path must never become mutation authority.
    guard value["path"]["bytes_base64"].isNull else { return nil }
    return value["path"]["display"].string ?? value["path"].string
  }
  public var title: String {
    if let path { return URL(fileURLWithPath: path).lastPathComponent }
    return value["name"].string ?? value["label"].string ?? value["category"].string ?? value[
      "executable"
    ].string.map { URL(fileURLWithPath: $0).lastPathComponent } ?? value["profile"].string ?? value[
      "method"
    ].string ?? value["action"].string ?? value["id"].string ?? value["uuid"].string ?? "Item"
  }
  public var subtitle: String {
    path ?? value["bundle_id"].string ?? value["method"].string ?? value["category"].string
      ?? value["created_at"].string ?? value["reason"].string ?? ""
  }
  public var amount: String {
    if let n = value["logical_bytes"].number ?? value["resident_bytes"].number
      ?? value["logical_bytes_each"].number
    {
      return ByteCountFormatter.string(fromByteCount: Int64(n), countStyle: .file)
    }
    if let cpu = value["cpu_percent"].number { return String(format: "%.1f%% CPU", cpu) }
    return value["version"].isNull ? "" : value["version"].text
  }
  public var status: String {
    value["state"].string ?? value["status"].string ?? value["availability"].string
      ?? (value["running"].bool == true ? "Running" : value["risk"].string ?? "")
  }
  public func target(for action: String) -> String? {
    if let availability = value["availability"].string,
      [
        "absent", "unavailable", "unsupported_capability", "permission_required",
        "excluded_symlink",
      ].contains(availability)
    {
      return nil
    }
    switch action {
    case "processes.terminate": return value["pid"].number.map { String(Int($0)) }
    case "snapshots.delete": return value["uuid"].string
    case "maintenance.run": return value["id"].string
    case "privacy.clear": return value["browser"].string
    case "apps.remove-leftovers": return value["bundle_id"].string
    default: return path
    }
  }
  public static func extract(_ data: JSON, filter: String? = nil) -> [ResultRow] {
    let keys = [
      "items", "candidates", "operations", "entries", "jobs", "policies", "schedules", "scans",
      "snapshots", "findings", "groups", "methods", "actions", "events",
    ]
    var values: [JSON] = data.array
    if values.isEmpty {
      for key in keys where !data[key].array.isEmpty {
        values = data[key].array
        break
      }
    }
    if !data["groups"].array.isEmpty {
      values = data["groups"].array.flatMap { group in
        group["members"].array.map { member in
          var record = member.object
          record["logical_bytes"] = group["logical_bytes_each"]
          record["duplicate_group"] = group["id"]
          record["suggested_keeper"] = group["suggested_keeper"]
          return JSON.object(record)
        }
      }
    }
    if let bundleID = data["bundle_id"].string {
      values = values.map {
        var record = $0.object
        record["bundle_id"] = .string(bundleID)
        return .object(record)
      }
    }
    if values.isEmpty, data["path"].object["display"] != nil { values = [data] }
    if let filter, filter != "containers" {
      values = values.filter { row in
        filter.components(separatedBy: "|").contains {
          row["category"].text.localizedCaseInsensitiveContains($0)
        }
      }
    }
    if filter == "containers" { values = [] }
    return values.enumerated().map {
      ResultRow(id: "\($0.offset):\($0.element["id"].text)", value: $0.element)
    }
  }
}
