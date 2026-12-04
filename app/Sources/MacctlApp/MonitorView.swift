import AppKit
import Charts
import MacctlKit
import SwiftUI

struct MonitorView: View {
  @EnvironmentObject var app: AppModel
  @EnvironmentObject var monitor: MonitorModel
  @State private var section = "Processor"
  var body: some View {
    ScrollView {
      VStack(alignment: .leading, spacing: 26) {
        HStack {
          PageHeading(
            title: "Live Monitors", subtitle: "Measured by macOS. Updated every five seconds.")
          Spacer()
          Button("Refresh", systemImage: "arrow.clockwise") {
            Task { await monitor.refresh(client: app.client) }
          }
          .disabled(monitor.refreshing)
        }
        MonitorStatus()
        ForEach(monitor.alerts) { alert in
          VStack(alignment: .leading, spacing: 5) {
            Label(alert.title, systemImage: "exclamationmark.triangle").font(.headline)
            Text(alert.detail).font(.caption).foregroundStyle(.secondary)
          }
        }
        Picker("Monitor", selection: $section) {
          ForEach(["Processor", "Memory", "Battery", "Network", "Storage & devices"], id: \.self) {
            Text($0).tag($0)
          }
        }.pickerStyle(.segmented)
        VStack(alignment: .leading, spacing: 22) {
          if section == "Processor" {
            HStack(alignment: .firstTextBaseline) {
              Label("Processor", systemImage: "cpu").font(.title3.weight(.semibold))
              Spacer()
              Text(monitor.snapshot.cpuText(isLoading: monitor.isInitialLoading))
                .font(.system(size: 27, weight: .medium, design: .rounded)).monospacedDigit()
            }
            if monitor.history.count > 1 {
              Chart(monitor.history) { point in
                LineMark(x: .value("Time", point.time), y: .value("CPU", point.cpu))
                  .foregroundStyle(
                    Color.accentColor)
              }.chartYScale(domain: 0...100).frame(height: 130)
                .accessibilityLabel("Recent CPU utilization, percent")
            } else {
              Text("The utilization history will appear as measurements arrive.").foregroundStyle(
                .secondary
              ).frame(height: 90)
            }
            HStack {
              Text("\(monitor.snapshot.raw["cpu"]["logical_cores"].text) logical processors")
              Spacer()
              Button("View processes") { app.navigate("processes") }
            }.font(.caption)
            HStack {
              LabeledContent(
                "Thermal pressure",
                value: monitor.snapshot.raw["thermal"]["state"].string?.capitalized ?? "Unavailable"
              )
              Spacer()
              LabeledContent("Low Power Mode", value: monitor.snapshot.raw["low_power_mode"].text)
            }.font(.caption).foregroundStyle(.secondary)
          } else {
            MonitorDetails(section: section)
          }
        }.taskSurface()
      }.padding(MacStyle.inset).frame(maxWidth: 1000, alignment: .leading)
    }
  }
}
struct MonitorStatus: View {
  @EnvironmentObject var monitor: MonitorModel
  var body: some View {
    if let error = monitor.error {
      Label(
        "Measurements unavailable: \(error). Previous values may be stale.",
        systemImage: "exclamationmark.triangle"
      )
      .font(.caption).foregroundStyle(.orange).textSelection(.enabled)
    } else if let updated = monitor.updated {
      Text("Last measurement \(updated, style: .relative) ago").font(.caption).foregroundStyle(
        .secondary)
    } else {
      ProgressView("Reading system measurements…").controlSize(.small)
    }
    ForEach(monitor.snapshot.unavailableReasons, id: \.self) { reason in
      Label(reason, systemImage: "exclamationmark.triangle").font(.caption)
        .foregroundStyle(.orange).textSelection(.enabled)
    }
  }
}
struct MonitorDetails: View {
  @EnvironmentObject var monitor: MonitorModel
  let section: String
  var snapshot: MonitorSnapshot { monitor.snapshot }
  var body: some View {
    VStack(alignment: .leading, spacing: 12) {
      Text(section).font(.headline)
      if section == "Memory" {
        LabeledContent("Pressure", value: snapshot.pressure.capitalized)
        ForEach(
          [
            ("Physical memory", "total_bytes"), ("Active", "active_bytes"),
            ("Inactive", "inactive_bytes"), ("Wired", "wired_bytes"),
            ("Compressed", "compressed_bytes"), ("Swap used", "swap_used_bytes"),
          ], id: \.1
        ) { title, key in
          LabeledContent(title, value: MonitorSnapshot.byteText(snapshot.bytes(key)))
        }
        Text("Physical page categories reported by macOS; inactive memory can be reclaimed.").font(
          .caption
        ).foregroundStyle(.secondary)
      } else if section == "Battery" {
        if snapshot.raw["battery"]["availability"].string == "not_present" {
          Text("No battery installed.").foregroundStyle(.secondary)
        } else {
          LabeledContent(
            "Charge",
            value: snapshot.batteryPercent.map { String(format: "%.0f%%", $0) } ?? "Unavailable")
          LabeledContent("Power source", value: snapshot.battery["power_source"].text)
          LabeledContent("Charging", value: snapshot.battery["charging"].text)
          LabeledContent("Health", value: snapshot.battery["health"].text)
          LabeledContent("Cycles", value: snapshot.raw["battery"]["cycle_count"].text)
          if let capacity = snapshot.raw["battery"]["capacity_percent"].number {
            LabeledContent("Maximum capacity", value: String(format: "%.0f%% of design", capacity))
          }
          if let minutes = snapshot.battery["minutes_to_empty"].number, minutes > 0 {
            LabeledContent("Estimated time remaining", value: "\(Int(minutes)) minutes")
          }
        }
      } else if section == "Network" {
        LabeledContent(
          "Primary interface",
          value: snapshot.primaryInterfaceText)
        LabeledContent("Receiving", value: rate(snapshot.received))
        LabeledContent("Sending", value: rate(snapshot.sent))
        DisclosureGroup("Interface details") {
          ForEach(
            snapshot.raw["network"]["interfaces"].array.filter { $0["up"].bool == true }, id: \.self
          ) { item in
            HStack {
              Text(item["name"].text)
              Spacer()
              Text(
                "↓ \(rate(item["received_bytes_per_second"].number))   ↑ \(rate(item["sent_bytes_per_second"].number))"
              ).monospacedDigit()
            }.font(.caption)
          }
        }
        Text(
          "Transfer rates, not an internet speed test. Interfaces are shown separately to avoid counting VPN traffic twice."
        ).font(.caption).foregroundStyle(.secondary)
      } else {
        ForEach(snapshot.raw["volumes"].array, id: \.self) { volume in
          LabeledContent(
            volume["name"].string ?? volume["path"].text,
            value: "\(MonitorSnapshot.byteText(volume["available_bytes"].number)) available")
        }
        ForEach(snapshot.raw["devices"]["items"].array, id: \.self) { device in
          LabeledContent(
            device["name"].text,
            value: device["battery_percent"].number.map { "\(Int($0))%" }
              ?? device["transport"].text)
        }
        Text(snapshot.raw["devices"]["scope"].string ?? "Device inventory unavailable").font(
          .caption
        ).foregroundStyle(.secondary)
      }
    }.font(.system(size: 13))
  }
  func rate(_ n: Double?) -> String {
    n == nil ? "Unavailable" : MonitorSnapshot.byteText(n) + "/s"
  }
}
