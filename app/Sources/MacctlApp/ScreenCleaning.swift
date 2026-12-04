import AppKit
import SwiftUI

@MainActor final class ScreenCleaning: ObservableObject {
  @Published var active = false
  @Published var remaining = 60
  private var windows: [NSWindow] = []
  private var monitor: Any?
  private var timer: Timer?
  private var escapeStarted: Date?
  func start() {
    guard !active else { return }
    active = true
    remaining = 60
    for screen in NSScreen.screens {
      let window = CleaningWindow(
        contentRect: screen.frame, styleMask: [.borderless], backing: .buffered, defer: false)
      window.level = .screenSaver
      window.collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary]
      window.backgroundColor = .black
      window.isOpaque = true
      window.isReleasedWhenClosed = false
      window.contentView = NSHostingView(rootView: CleaningOverlay(controller: self))
      window.makeKeyAndOrderFront(nil)
      windows.append(window)
    }
    NSApp.activate(ignoringOtherApps: true)
    monitor = NSEvent.addLocalMonitorForEvents(matching: [.keyDown, .keyUp, .flagsChanged]) {
      [weak self] event in
      // Keep the standard app exit available. No global event tap or accessibility permission.
      if event.modifierFlags.contains(.command), event.charactersIgnoringModifiers == "q" {
        return event
      }
      if event.keyCode == 53 {
        if event.type == .keyDown, self?.escapeStarted == nil { self?.escapeStarted = Date() }
        if event.type == .keyUp { self?.escapeStarted = nil }
      }
      return nil
    }
    let deadline = Date().addingTimeInterval(60)
    timer = Timer.scheduledTimer(withTimeInterval: 0.1, repeats: true) { [weak self] _ in
      Task { @MainActor in
        guard let self else { return }
        self.remaining = max(0, Int(ceil(deadline.timeIntervalSinceNow)))
        if self.remaining == 0
          || self.escapeStarted.map({ Date().timeIntervalSince($0) >= 3 }) == true
        {
          self.stop()
        }
      }
    }
  }
  func stop() {
    timer?.invalidate()
    timer = nil
    if let monitor { NSEvent.removeMonitor(monitor) }
    monitor = nil
    for window in windows { window.close() }
    windows = []
    escapeStarted = nil
    active = false
  }
}
private final class CleaningWindow: NSWindow { override var canBecomeKey: Bool { true } }
private struct CleaningOverlay: View {
  @ObservedObject var controller: ScreenCleaning
  var body: some View {
    ZStack {
      Color.black.ignoresSafeArea()
      VStack(spacing: 14) {
        Image(systemName: "sparkles").font(.system(size: 30, weight: .light))
        Text("Screen cleaning").font(.title2)
        Text("Hold Escape for 3 seconds to exit.")
        Text("Returns automatically in \(controller.remaining) seconds.").foregroundStyle(.gray)
        Text("System shortcuts remain active. Command-Q also exits.").font(.caption)
          .foregroundStyle(.gray)
      }.foregroundStyle(.white).padding(40).accessibilityElement(children: .combine)
    }.onTapGesture { /* Absorb accidental clicks. */  }
  }
}
struct ScreenCleaningView: View {
  @StateObject private var cleaner = ScreenCleaning()
  var body: some View {
    VStack(alignment: .leading, spacing: 22) {
      Text("A clean screen, too.").font(.system(size: 30, weight: .semibold, design: .rounded))
      Text(
        "Dim every display and absorb keyboard input and clicks inside Mac Cleanup while you wipe your screen."
      ).foregroundStyle(.secondary)
      Label("Hold Escape for 3 seconds to return", systemImage: "escape")
      Label("Automatically unlocks after 60 seconds", systemImage: "timer")
      Text(
        "macOS system shortcuts remain available. This does not lock your Mac or replace its security lock screen."
      ).font(.caption).foregroundStyle(.secondary)
      Button("Start Screen Cleaning", systemImage: "sparkles") { cleaner.start() }.buttonStyle(
        .borderedProminent)
      Spacer()
    }.padding(36).onDisappear { cleaner.stop() }
  }
}
