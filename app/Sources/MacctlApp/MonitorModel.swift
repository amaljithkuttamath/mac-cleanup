import Foundation
import MacctlKit
import SwiftUI
import UserNotifications

@MainActor final class MonitorModel: ObservableObject {
  struct Point: Identifiable {
    let id = UUID()
    let time: Date
    let cpu: Double
  }
  @Published var snapshot = MonitorSnapshot(.null)
  @Published var updated: Date?
  @Published var error: String?
  @Published var history: [Point] = []
  @Published var refreshing = false
  @Published var alerts: [MonitorAlert] = []
  private var alertRules = MonitorAlerts()
  private var notified: [String: Date] = [:]
  private var sampler: Task<Void, Never>?
  var isInitialLoading: Bool { updated == nil && error == nil }
  func start(client: EngineClient) {
    guard sampler == nil else { return }
    sampler = Task { [weak self] in
      var count = 0
      while !Task.isCancelled {
        guard let self else { return }
        await self.refresh(client: client, details: count % 6 == 0)
        count += 1
        do { try await Task.sleep(nanoseconds: 5_000_000_000) } catch { break }
      }
    }
  }
  func stop() {
    sampler?.cancel()
    sampler = nil
  }
  func refresh(client: EngineClient, details: Bool = true) async {
    guard !refreshing else { return }
    refreshing = true
    defer { refreshing = false }
    do {
      let response = try await client.call(
        "performance.monitors",
        .object([
          "interval_ms": .number(250), "include_details": .bool(details),
        ]))
      guard response.succeeded else {
        throw ClientError.message(response.failureMessage ?? "Monitor sampling failed")
      }
      var data = response.data.object
      if !details {
        data["devices"] = snapshot.raw["devices"]
        data["volumes"] = snapshot.raw["volumes"]
      }
      snapshot = MonitorSnapshot(.object(data))
      updated = Date()
      error = nil
      alerts = alertRules.observe(snapshot)
      if UserDefaults.standard.bool(forKey: "monitorNotifications") {
        for alert in alerts
        where notified[alert.id].map({ Date().timeIntervalSince($0) > 1800 }) ?? true {
          let content = UNMutableNotificationContent()
          content.title = alert.title
          content.body = alert.detail
          do {
            try await UNUserNotificationCenter.current().add(
              UNNotificationRequest(
                identifier: "macctl-" + alert.id, content: content, trigger: nil))
            notified[alert.id] = Date()
          } catch { /* In-app alerts remain visible when notification permission is unavailable. */
          }
        }
      }
      // Do not join points across sleep or a long provider outage as continuous measurements.
      if let last = history.last, Date().timeIntervalSince(last.time) > 30 { history = [] }
      if let cpu = snapshot.cpu { history.append(Point(time: Date(), cpu: cpu)) }
      history = Array(history.suffix(60))
    } catch { self.error = error.localizedDescription }
  }
}
