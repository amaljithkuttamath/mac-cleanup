import AppKit
import MacctlKit
import SwiftUI
import UserNotifications

struct SettingsView: View {
  @AppStorage("monitorNotifications") private var notifications = false
  @State private var notificationError: String?
  @EnvironmentObject var app: AppModel
  var body: some View {
    Form {
      Section("Appearance") {
        Picker("Appearance", selection: $app.appearance) {
          Text("System").tag("system")
          Text("Light").tag("light")
          Text("Dark").tag("dark")
        }.pickerStyle(.segmented)
      }
      Section("General") {
        Toggle("Show Mac Cleanup in the menu bar", isOn: $app.menuBarEnabled)
          .onChange(of: app.menuBarEnabled) { _, enabled in app.statusBar.setEnabled(enabled) }
        Button("Open Menu Bar Monitors") { app.statusBar.show() }.disabled(!app.menuBarEnabled)
        Toggle("Offline operation", isOn: $app.offline)
          .help(
            "Prevent operations that require network coordination. The engine reports unsupported offline actions."
          )
        Text(
          "Background jobs accepted by the engine continue if you close the window or quit. View or stop them in Background Jobs."
        ).font(.caption).foregroundStyle(.secondary)
      }
      Section("Monitor alerts") {
        if notifications {
          Toggle("Local CPU, memory, battery and storage alerts", isOn: $notifications)
        } else {
          Button("Enable Local Alerts…") {
            Task {
              do {
                notifications = try await UNUserNotificationCenter.current().requestAuthorization(
                  options: [.alert])
                if !notifications {
                  notificationError =
                    "Notifications are not authorized. You can enable them in macOS Notifications settings; in-app alerts remain available."
                }
              } catch { notificationError = error.localizedDescription }
            }
          }
        }
        Text(
          "Alerts never run cleanup. Repeated notifications are limited to one per condition every 30 minutes."
        ).font(.caption).foregroundStyle(.secondary)
        if let notificationError { Text(notificationError).font(.caption).foregroundStyle(.orange) }
      }
      Section("Native system controls") {
        Button("Open Login Items & Extensions") {
          if let url = URL(
            string: "x-apple.systempreferences:com.apple.LoginItems-Settings.extension")
          {
            NSWorkspace.shared.open(url)
          }
        }
        Text(
          "Use macOS to manage modern login and background items. Mac Cleanup’s Startup tool controls supported user LaunchAgents."
        ).font(.caption).foregroundStyle(.secondary)
      }
      Section("Access & data") {
        LabeledContent("State location") {
          Text(app.client.stateDirectory.path).font(.caption).textSelection(.enabled)
        }
        Button("Reveal State Folder") {
          NSWorkspace.shared.activateFileViewerSelecting([app.client.stateDirectory])
        }
        Button("Open macOS Privacy Settings") {
          if let url = URL(
            string: "x-apple.systempreferences:com.apple.preference.security?Privacy_AllFiles")
          {
            NSWorkspace.shared.open(url)
          }
        }
        Text(
          "Grant access only when your chosen task needs it. Mac Cleanup does not infer Full Disk Access from a readable folder."
        ).font(.caption).foregroundStyle(.secondary)
      }
      Section("About") {
        let version = Bundle.main.object(forInfoDictionaryKey: "CFBundleShortVersionString") as? String ?? "Unknown"
        let build = Bundle.main.object(forInfoDictionaryKey: "CFBundleVersion") as? String ?? "Unknown"
        LabeledContent("Mac Cleanup", value: "\(version) (\(build))")
        Text(
          "Native SwiftUI interface · Rust maintenance engine\nLocal data. No automatic cleanup or telemetry."
        ).font(.caption).foregroundStyle(.secondary)
      }
    }.formStyle(.grouped).padding(12).frame(minWidth: 520, idealWidth: 560, minHeight: 470)
  }
}
struct CompanionView: View {
  @EnvironmentObject var monitor: MonitorModel
  @EnvironmentObject var app: AppModel
  @State private var detail: String?
  var body: some View {
    VStack(spacing: 0) {
      HStack(spacing: 10) {
        if detail != nil {
          Button {
            detail = nil
          } label: {
            Image(systemName: "chevron.left")
          }
          .buttonStyle(.plain).help("Back to overview").accessibilityLabel("Back to overview")
        } else {
          Image(systemName: "waveform.path").font(.system(size: 17, weight: .medium))
        }
        Text(detail ?? "Your Mac").font(.system(size: 15, weight: .semibold))
        Spacer()
        Button("Open Mac Cleanup") { show("home") }.buttonStyle(.link).font(.system(size: 12))
      }.padding(18)
      Divider()
      ScrollView {
        VStack(alignment: .leading, spacing: 12) {
          if let detail {
            MonitorStatus()
            MonitorDetails(section: detail)
            Button("Open all monitors", systemImage: "arrow.up.right") { show("monitors") }
              .buttonStyle(.link)
          } else {
            StorageSummary(compact: true)
            Divider()
            LazyVGrid(columns: [GridItem(.flexible()), GridItem(.flexible())], spacing: 10) {
              metric(
                "CPU", "cpu", monitor.snapshot.cpuText(isLoading: monitor.isInitialLoading),
                "Processor")
              metric(
                "Memory", "memorychip", monitor.snapshot.pressure.capitalized, "Memory")
              metric(
                "Battery", "battery.100",
                monitor.snapshot.batteryPercent.map { String(format: "%.0f%%", $0) }
                  ?? (monitor.snapshot.raw["battery"]["availability"].string == "not_present"
                    ? "No battery" : "Unavailable"),
                "Battery")
              metric("Network", "network", monitor.snapshot.receivedText, "Network")
            }
            MonitorStatus()
            ForEach(monitor.alerts) { alert in
              Label(alert.title, systemImage: "exclamationmark.triangle").font(.caption)
                .foregroundStyle(.orange)
            }
            Divider()
            HStack {
              Button("Guided Care", systemImage: "sparkles") { show("care") }
                .buttonStyle(.borderedProminent).tint(.accentColor)
              Spacer()
              Button("All monitors", systemImage: "arrow.up.right") { show("monitors") }
                .buttonStyle(.link)
            }
            HStack {
              Button("Explore storage") { show("storage") }.buttonStyle(.link)
              Spacer()
              Button("All tools") { show("all") }.buttonStyle(.link)
            }.font(.system(size: 12))
          }
          if app.activeJob != nil {
            Divider()
            HStack {
              ProgressView().controlSize(.small)
              Text(app.jobStage).font(.caption)
              Spacer()
            }
            HStack {
              Button("View Job") { show("jobs") }
              Spacer()
              Button("Request Stop") { Task { await app.requestStop() } }
            }
          }
        }.padding(18)
      }
      Divider()
      HStack {
        Button {
          show("settings")
        } label: {
          Image(systemName: "gearshape")
        }
        .buttonStyle(.plain).help("Settings").accessibilityLabel("Settings")
        Spacer()
        Button("Quit Mac Cleanup") { NSApplication.shared.terminate(nil) }.buttonStyle(.plain)
          .font(.system(size: 12)).foregroundStyle(.secondary)
      }.padding(.horizontal, 18).padding(.vertical, 12)
    }.frame(width: 390, height: 530)
      .task {
        while !Task.isCancelled {
          await app.refreshDisk()
          try? await Task.sleep(nanoseconds: 30_000_000_000)
        }
      }
  }
  private func metric(
    _ title: String, _ symbol: String, _ value: String, _ section: String
  ) -> some View {
    Button {
      if section == "Processor" { show("monitors") } else { detail = section }
    } label: {
      VStack(alignment: .leading, spacing: 9) {
        HStack {
          Image(systemName: symbol).foregroundStyle(.secondary)
          Text(title).font(.system(size: 11)).foregroundStyle(.secondary)
          Spacer(minLength: 0)
          Image(systemName: "chevron.right").font(.system(size: 9)).foregroundStyle(.secondary)
        }
        Text(value).font(.system(size: 18, weight: .semibold)).monospacedDigit().foregroundStyle(
          .primary
        )
        .lineLimit(1).minimumScaleFactor(0.75)
      }.padding(12).frame(maxWidth: .infinity, alignment: .leading)

        .contentShape(Rectangle())
    }.buttonStyle(.plain)
  }
  private func show(_ destination: String) {
    app.navigate(destination)
    app.statusBar.close()
    app.openMainWindow?()
    NSApp.activate(ignoringOtherApps: true)
  }
}
