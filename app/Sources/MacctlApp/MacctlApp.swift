import AppKit
import MacctlKit
import SwiftUI

@main struct MacctlApp: App {
  @StateObject private var model = AppModel()
  @NSApplicationDelegateAdaptor(AppDelegate.self) private var delegate
  var body: some Scene {
    Window("Mac Cleanup", id: "main") {
      MainView().environmentObject(model).environmentObject(model.monitors).preferredColorScheme(
        model.colorScheme
      )
      .frame(minWidth: 940, minHeight: 680)
      .task {
        delegate.model = model
        model.statusBar.connect(model)
        await model.refreshDisk()
        model.monitors.start(client: model.client)
      }
    }
    .defaultSize(width: 1160, height: 810)
    .windowToolbarStyle(.unified)
    .commands {
      CommandGroup(after: .sidebar) {
        Button("Show Menu Bar Monitors") { model.statusBar.show() }
          .keyboardShortcut("m", modifiers: [.command, .option])
        Divider()
        Button("Overview") { model.navigate("home") }.keyboardShortcut("1")
        Button("Tools") { model.navigate("all") }.keyboardShortcut("2")
        Button("Activity") { model.navigate("activity") }.keyboardShortcut("3")
      }
    }
    Settings { SettingsView().environmentObject(model).preferredColorScheme(model.colorScheme) }
  }
}
@MainActor final class AppDelegate: NSObject, NSApplicationDelegate {
  weak var model: AppModel?
  func applicationWillTerminate(_ notification: Notification) { model?.monitors.stop() }
  func applicationShouldTerminateAfterLastWindowClosed(_ sender: NSApplication) -> Bool {
    model?.menuBarEnabled == false
  }
}

struct MainView: View {
  @EnvironmentObject var app: AppModel
  @Environment(\.openWindow) private var openWindow
  var body: some View {
    NavigationSplitView {
      VStack(spacing: 0) {
        HStack(spacing: 10) {
          Image(systemName: "waveform.path").font(.system(size: 21, weight: .medium))
          Text("Mac Cleanup").font(.system(size: 20, weight: .bold))
          Spacer()
        }.padding(.horizontal, 18).padding(.top, 22).padding(.bottom, 14)
        List(selection: $app.destination) {
          sidebarRow("Overview", "square.grid.2x2", "home")
          Section("Your Mac") {
            sidebarRow("Cleanup", "paintbrush", "cleanup")
            sidebarRow("Space Explorer", "internaldrive", "storage")
            sidebarRow("Applications", "square.stack.3d.up", "apps")
            sidebarRow("Live Monitors", "waveform.path.ecg", "monitors")
          }
          Section {
            sidebarRow("Tools", "square.grid.3x3", "all")
            sidebarRow("Activity", "clock.arrow.circlepath", "activity")
          }
        }.listStyle(.sidebar)
        VStack(alignment: .leading, spacing: 10) {
          if app.activeJob != nil {
            HStack {
              ProgressView().controlSize(.small)
              Text(app.jobStage).font(.caption)
            }
            Button("View running job") { app.navigate("jobs") }.buttonStyle(.link)
          }
          HStack {
            Image(systemName: "laptopcomputer").foregroundStyle(.secondary)
            Text("This Mac").font(.caption)
            Spacer()
            SettingsLink { Image(systemName: "gearshape") }.buttonStyle(.plain).help("Settings")
          }
        }.padding(18)
      }.navigationSplitViewColumnWidth(min: 200, ideal: 218, max: 250)
    } detail: {
      ZStack {
        Color(nsColor: .windowBackgroundColor).ignoresSafeArea()
        if app.destination == "screen-cleaning" {
          ScreenCleaningView()
        } else if app.destination == "care" {
          CareView()
        } else if app.destination == "cleanup" {
          CleanupView(model: app.cleanup)
        } else if app.destination == "storage" {
          StorageView(model: app.spaceExplorer)
        } else if app.destination == "trash" {
          RecentlyRemovedView()
        } else if app.destination == "monitors" {
          MonitorView()
        } else if let destination = app.destination, let tool = Catalog.tool(destination),
          destination != "settings"
        {
          ToolView(model: app.workspace(tool)).id(tool.id)
        } else if app.destination == "settings" {
          SettingsView()
        } else if app.destination == "home" || app.destination == nil {
          HomeView(model: app.cleanup)
        } else {
          LibraryView()
        }
      }
      .navigationTitle(title)
      .toolbar {
        ToolbarItem(placement: .primaryAction) {
          if app.activeJob != nil {
            Button {
              app.navigate("jobs")
            } label: {
              Label(app.jobStage, systemImage: "circle.dotted")
            }
          } else {
            Button {
              app.navigate("all")
            } label: {
              Label("Tools", systemImage: "wrench.and.screwdriver")
            }
          }
        }
      }
    }
    .sheet(item: $app.review) { review in ReviewSheet(review: review).environmentObject(app) }
    .onAppear {
      app.openMainWindow = {
        openWindow(id: "main")
        NSApp.activate(ignoringOtherApps: true)
      }
    }
    .onChange(of: app.menuBarEnabled) { _, enabled in app.statusBar.setEnabled(enabled) }
    .alert(
      "Couldn’t complete this step",
      isPresented: Binding(get: { app.error != nil }, set: { if !$0 { app.error = nil } })
    ) {
      Button("OK") { app.error = nil }
    } message: {
      Text(app.error ?? "")
    }
  }
  private func sidebarRow(_ title: String, _ symbol: String, _ destination: String)
    -> some View
  {
    HStack(spacing: 10) {
      Image(systemName: symbol).font(.system(size: 15, weight: .medium))
        .foregroundStyle(app.destination == destination ? Color.white : .secondary)
        .frame(width: 22)
      Text(title).font(.system(size: 13, weight: .medium))
    }.padding(.vertical, 7).tag(destination)
  }
  private var title: String {
    if app.destination == "trash" { return "Recently Removed" }
    if app.destination == "storage" { return "Space Explorer" }
    if let tool = Catalog.tool(app.destination ?? "") { return tool.title }
    return [
      "home": "Overview", "monitors": "Live Monitors", "storage": "Space Explorer",
      "settings": "Settings",
    ][app.destination ?? "home"] ?? "Tools"
  }
}

struct LibraryView: View {
  @EnvironmentObject var app: AppModel
  private let discoveryTools = ["large", "duplicates", "similar-images"]

  var body: some View {
    List {
      Section("Find files to review") {
        ForEach(discoveryTools.compactMap(Catalog.tool)) { tool in row(tool) }
      }
      Section("Recover files") {
        if let tool = Catalog.tool("trash") { row(tool) }
      }
    }.listStyle(.inset)
  }

  private func row(_ tool: Tool) -> some View {
    Button { app.navigate(tool.id) } label: {
      HStack(spacing: 14) {
        Image(systemName: tool.symbol).font(.title2).foregroundStyle(.tint).frame(width: 32)
        VStack(alignment: .leading, spacing: 3) {
          Text(tool.id == "trash" ? "Recently Removed" : tool.title).font(.headline)
          Text(tool.id == "trash" ? "Restore files or delete them to release space." : tool.subtitle).foregroundStyle(.secondary)
        }
        Spacer()
        Image(systemName: "chevron.right").font(.caption).foregroundStyle(.secondary)
      }.padding(.vertical, 8).contentShape(Rectangle())
    }.buttonStyle(.plain)
  }
}
