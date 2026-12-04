import Foundation

public enum JSON: Codable, Hashable, Sendable {
  case object([String: JSON])
  case array([JSON])
  case string(String)
  case number(Double)
  case bool(Bool)
  case null
  public init(from decoder: Decoder) throws {
    let c = try decoder.singleValueContainer()
    if c.decodeNil() {
      self = .null
    } else if let v = try? c.decode(Bool.self) {
      self = .bool(v)
    } else if let v = try? c.decode(String.self) {
      self = .string(v)
    } else if let v = try? c.decode(Double.self) {
      self = .number(v)
    } else if let v = try? c.decode([JSON].self) {
      self = .array(v)
    } else {
      self = .object(try c.decode([String: JSON].self))
    }
  }
  public func encode(to encoder: Encoder) throws {
    var c = encoder.singleValueContainer()
    switch self {
    case .object(let v): try c.encode(v)
    case .array(let v): try c.encode(v)
    case .string(let v): try c.encode(v)
    case .number(let v): try c.encode(v)
    case .bool(let v): try c.encode(v)
    case .null: try c.encodeNil()
    }
  }
  public subscript(_ key: String) -> JSON { object[key] ?? .null }
  public var object: [String: JSON] {
    if case .object(let v) = self { return v }
    return [:]
  }
  public var array: [JSON] {
    if case .array(let v) = self { return v }
    return []
  }
  public var string: String? {
    if case .string(let v) = self { return v }
    return nil
  }
  public var number: Double? {
    if case .number(let v) = self { return v }
    return nil
  }
  public var bool: Bool? {
    if case .bool(let v) = self { return v }
    return nil
  }
  public var isNull: Bool { self == .null }
  public var text: String {
    switch self {
    case .string(let s): return s
    case .number(let n): return n.rounded() == n ? String(format: "%.0f", n) : String(n)
    case .bool(let b): return b ? "Yes" : "No"
    case .null: return "Not available"
    case .array(let v): return v.map(\.text).joined(separator: ", ")
    case .object: return self["display"].string ?? self["name"].string ?? "Details"
    }
  }
  public var pretty: String {
    let encoder = JSONEncoder()
    encoder.outputFormatting = [.prettyPrinted, .sortedKeys, .withoutEscapingSlashes]
    return (try? String(data: encoder.encode(self), encoding: .utf8)) ?? "null"
  }
  public static func parse(_ text: String) throws -> JSON {
    try JSONDecoder().decode(JSON.self, from: Data(text.utf8))
  }
}
public struct APIResponse: Decodable, Sendable {
  public let api_version: Int
  public let request_id: String?
  public let status: String
  public let data: JSON
  public let meta: JSON
  public let warnings: [JSON]
  public let error: JSON?
  public var succeeded: Bool { status == "ok" || status == "partial" }
  public var failureMessage: String? { error?["message"].string }
}
public enum ClientError: LocalizedError {
  case message(String)
  public var errorDescription: String? {
    switch self {
    case .message(let m): return m
    }
  }
}
public func displayLabel(_ key: String) -> String {
  let labels = [
    "id": "Record ID", "pid": "Process ID", "root": "Folder", "roots": "Folders",
    "max_bytes": "Byte limit", "min_bytes": "Minimum bytes", "max_entries": "Entry limit",
    "budget_ms": "Time budget (ms)",
    "acknowledge_activity_unknown": "I understand this item may be in use",
    "owner_bundle": "Original app bundle", "source": "Staged app bundle", "keeper": "Copy to keep",
    "target": "Selected target", "ids": "Selected record IDs", "scan_id": "Scan ID",
    "data_type": "Data to clear", "allow_irreversible": "Allow permanent changes",
    "action_kinds": "Permitted actions", "allowed_risks": "Permitted risk levels",
    "daily_at": "Daily time (HH:MM)", "interval_seconds": "Interval (seconds)",
    "enabled": "Enable schedule", "resident_bytes": "Memory", "cpu_percent": "CPU %",
    "logical_bytes": "Size", "path": "Location",
  ]
  return labels[key] ?? key.replacingOccurrences(of: "_", with: " ").capitalized
}
