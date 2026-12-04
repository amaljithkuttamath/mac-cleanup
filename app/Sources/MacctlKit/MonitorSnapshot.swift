import Foundation

public struct MonitorSnapshot: Sendable {
  public let raw: JSON
  public init(_ raw: JSON) { self.raw = raw }
  public var cpu: Double? { validPercent(raw["cpu"]["utilization_percent"]) }
  public func cpuText(isLoading: Bool) -> String {
    cpu.map { String(format: "%.1f%%", $0) } ?? (isLoading ? "Measuring…" : "Unavailable")
  }
  public var primaryInterfaceText: String {
    raw["network"]["primary_interface"].string
      ?? (raw["network"]["availability"].string == "available" ? "No default route" : "Unavailable")
  }
  public var receivedText: String {
    received.map { "↓ " + Self.byteText($0) + "/s" }
      ?? (primaryInterfaceText == "No default route" ? "No default route" : "Unavailable")
  }
  public var unavailableReasons: [String] {
    ["cpu", "memory", "battery", "network", "devices"].compactMap { key in
      guard let reason = raw[key]["reason"].string else { return nil }
      return "\(key.capitalized): \(reason)"
    }
  }
  public var pressure: String { raw["memory"]["pressure"].string ?? "unknown" }
  public var battery: JSON {
    raw["battery"]["sources"].array.first(where: { $0["type"].string == "InternalBattery" })
      ?? raw["battery"]["sources"].array.first ?? .null
  }
  public var batteryPercent: Double? { validPercent(battery["percent"]) }
  public var primaryNetwork: JSON {
    guard let name = raw["network"]["primary_interface"].string else { return .null }
    return raw["network"]["interfaces"].array.first(where: { $0["name"].string == name }) ?? .null
  }
  public var received: Double? { nonnegative(primaryNetwork["received_bytes_per_second"]) }
  public var sent: Double? { nonnegative(primaryNetwork["sent_bytes_per_second"]) }
  public func bytes(_ key: String) -> Double? { nonnegative(raw["memory"][key]) }
  public static func byteText(_ value: Double?) -> String {
    guard let value, value.isFinite, value >= 0, value < Double(Int64.max) else {
      return "Unavailable"
    }
    return ByteCountFormatter.string(fromByteCount: Int64(value), countStyle: .memory)
  }
  private func nonnegative(_ value: JSON) -> Double? {
    guard let n = value.number, n.isFinite, n >= 0 else { return nil }
    return n
  }
  private func validPercent(_ value: JSON) -> Double? {
    guard let n = nonnegative(value), n <= 100 else { return nil }
    return n
  }
}
