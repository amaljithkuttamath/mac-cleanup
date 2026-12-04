import Foundation

public struct MonitorAlert: Identifiable, Equatable, Sendable {
  public let id: String, title: String, detail: String
}
public struct MonitorAlerts: Sendable {
  private var cpuSamples = 0
  private var memorySamples = 0
  public init() {}
  public mutating func observe(_ snapshot: MonitorSnapshot) -> [MonitorAlert] {
    cpuSamples = (snapshot.cpu ?? 0) >= 90 ? cpuSamples + 1 : 0
    memorySamples = snapshot.pressure == "critical" ? memorySamples + 1 : 0
    var alerts: [MonitorAlert] = []
    if cpuSamples >= 3 {
      alerts.append(
        MonitorAlert(
          id: "cpu", title: "Sustained processor load",
          detail:
            "CPU has exceeded 90% in three consecutive samples. Review processes before quitting an app."
        ))
    }
    if memorySamples >= 3 {
      alerts.append(
        MonitorAlert(
          id: "memory", title: "High memory pressure",
          detail:
            "macOS reports sustained critical memory pressure. Review your largest apps and save your work."
        ))
    }
    if let charge = snapshot.batteryPercent, charge <= 15,
      snapshot.battery["power_source"].string == "Battery Power"
    {
      alerts.append(
        MonitorAlert(
          id: "battery", title: "Battery is running low",
          detail: "Battery charge is \(Int(charge))%. Connect power when convenient."))
    }
    if let root = snapshot.raw["volumes"].array.first(where: { $0["path"].string == "/" }),
      let free = root["available_bytes"].number, free < 10 * 1024 * 1024 * 1024
    {
      alerts.append(
        MonitorAlert(
          id: "storage", title: "Startup disk is getting full",
          detail:
            "\(MonitorSnapshot.byteText(free)) is available. Review storage before deciding what to remove."
        ))
    }
    return alerts
  }
}
