import AppKit
import MacctlKit
import SwiftUI

struct CareView: View {
  @EnvironmentObject var app: AppModel
  @State private var busy = false
  @State private var result: JSON = .null
  @State private var error: String?
  @State private var root: URL?
  @State private var duplicates = false
  @State private var malware = false
  let coreModules = ["cleanup", "performance", "protection", "updates"]
  var body: some View {
    ScrollView {
      VStack(alignment: .leading, spacing: 24) {
        HStack(spacing: 14) {
          ToolGlyph(symbol: "sparkles", color: .teal, size: 50)
          PageHeading(
            title: "Guided Care", subtitle: "Check the essentials, then choose what to change.")
          Spacer()
        }
        VStack(alignment: .leading, spacing: 0) {
          checkRow("Cleanup", "Caches, logs, Mail downloads and Trash", "paintbrush", .teal)
          Divider().padding(.leading, 58)
          checkRow("Performance", "CPU, memory and battery", "waveform.path.ecg", .pink)
          Divider().padding(.leading, 58)
          checkRow(
            "Protection settings", "SIP, Gatekeeper and FileVault", "checkmark.shield", .purple)
          Divider().padding(.leading, 58)
          checkRow(
            "App updates", "Cached Homebrew update information", "arrow.down.circle", .indigo)
        }.taskSurface()
        DisclosureGroup("Include a folder check") {
          VStack(alignment: .leading, spacing: 14) {
            HStack {
              Button("Choose Folder…") {
                let p = NSOpenPanel()
                p.canChooseDirectories = true
                p.canChooseFiles = false
                if p.runModal() == .OK { root = p.url?.resolvingSymlinksInPath() }
              }.disabled(busy)
              Text(root?.path ?? "Choose a folder to inspect").font(.caption).foregroundStyle(
                .secondary)
            }
            Toggle("Compare exact duplicates", isOn: $duplicates).disabled(busy)
            Toggle("Scan with installed ClamAV", isOn: $malware).disabled(busy)
            Text(
              "Malware scanning requires ClamAV. Protection settings alone cannot establish whether malware is present."
            )
            .font(.caption).foregroundStyle(.secondary)
          }.padding(.top, 12)
        }.font(.system(size: 13)).disabled(busy)
        HStack(spacing: 14) {
          Button(busy ? "Checking your Mac…" : "Start check", systemImage: "magnifyingglass") {
            Task { await run() }
          }.buttonStyle(.borderedProminent).tint(.accentColor).controlSize(.large)
            .disabled(busy || ((duplicates || malware) && root == nil))
          if busy {
            ProgressView().controlSize(.small)
            Button("Request Stop") { Task { await app.requestStop() } }.disabled(
              app.activeJob == nil)
          } else {
            Text("Inspect first. Review every change.").font(.system(size: 12)).foregroundStyle(
              .secondary)
          }
        }
        if let error {
          Label(error, systemImage: "exclamationmark.triangle").foregroundStyle(.orange)
        }
        if !result.isNull {
          Divider()
          Text("Your results").font(.title2.weight(.semibold))
          Text("Nothing has been changed. Each check keeps its own coverage and findings.")
            .foregroundStyle(.secondary)
          ForEach(result["modules"].array, id: \.self) { module in
            VStack(alignment: .leading, spacing: 12) {
              HStack {
                Text(title(module["id"].text)).font(.headline)
                Spacer()
                Text(module["status"].text.capitalized).font(.caption).foregroundStyle(
                  module["status"].string == "error" ? Color.orange : Color.secondary)
              }
              Text(summary(module)).font(.system(size: 13)).foregroundStyle(.secondary)
              HStack {
                Button("Review \(title(module["id"].text))") {
                  let target = destination(module["id"].text)
                  if target == "cleanup", !module["data"]["groups"].isNull {
                    app.cleanup.accept(module["data"])
                    app.navigate("cleanup")
                  } else if let tool = Catalog.tool(target), target != "monitors" {
                    Task {
                      await app.workspace(tool).acceptCareResult(module)
                      app.navigate(target)
                    }
                  } else {
                    app.navigate(target)
                  }
                }
                Spacer()
              }
              DisclosureGroup("Measurement details & coverage") {
                Text(module.pretty).font(.caption).textSelection(.enabled).frame(
                  maxWidth: .infinity, alignment: .leading)
              }
            }.padding(.vertical, 12)
            Divider()
          }
        }
      }.padding(MacStyle.inset).frame(maxWidth: 950, alignment: .leading)
    }
  }
  private func checkRow(_ title: String, _ subtitle: String, _ symbol: String, _ color: Color)
    -> some View
  {
    HStack(spacing: 14) {
      ToolGlyph(symbol: symbol, color: color, size: 40)
      VStack(alignment: .leading, spacing: 4) {
        Text(title).font(.system(size: 14, weight: .semibold))
        Text(subtitle).font(.system(size: 12)).foregroundStyle(.secondary)
      }
      Spacer()
      Text("Included").font(.system(size: 11, weight: .medium)).foregroundStyle(.secondary)
    }.padding(.vertical, 13)
  }
  func title(_ id: String) -> String {
    [
      "cleanup": "Cleanup", "performance": "Performance", "protection": "Protection settings",
      "updates": "App updates", "duplicates": "Duplicates", "malware": "Malware scan",
    ][id] ?? id
  }
  func destination(_ id: String) -> String {
    ["performance": "monitors", "protection": "protection", "malware": "malware"][id] ?? id
  }
  func summary(_ module: JSON) -> String {
    if let message = module["error"]["message"].string { return message }
    let data = module["data"]
    switch module["id"].string {
    case "cleanup" where !data["groups"].isNull:
      return
        "\(spaceBytes(data["reviewable_bytes"].number)) in reviewable items. Open Cleanup to see the categories."
    case "performance":
      let snapshot = MonitorSnapshot(data)
      return
        "CPU \(snapshot.cpu.map { String(format: "%.1f%%", $0) } ?? "unavailable") · Memory pressure: \(snapshot.pressure)."
    case "protection":
      return
        "SIP, Gatekeeper and FileVault observations are ready to review. This is not a malware scan."
    case "updates":
      return
        "Local package metadata checked. Review available updates and supported installation options."
    case "duplicates":
      return "\(data["group_count"].text) groups found. Coverage: \(data["coverage"].text)."
    case "malware":
      return
        "\(data["scanned_files"].text) files scanned. \(data["findings"].array.count) detections. Coverage: \(data["coverage"].text)."
    default:
      return "Scan recorded. Inspect candidate details and coverage before selecting anything."
    }
  }
  func run() async {
    busy = true
    error = nil
    result = .null
    defer { busy = false }
    var modules = coreModules
    if duplicates { modules.append("duplicates") }
    if malware { modules.append("malware") }
    do {
      let response = try await app.perform(
        "care.inspect",
        params: .object([
          "modules": .array(modules.map(JSON.string)),
          "cleanup_details": .bool(true),
          "roots": .array(root.map { [.string($0.path)] } ?? []),
        ]), background: true)
      guard response.succeeded else {
        throw ClientError.message(response.failureMessage ?? "Guided check failed")
      }
      result = response.data
    } catch { self.error = error.localizedDescription }
  }
}
