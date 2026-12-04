import AppKit
import Combine
import SwiftUI

/// Owns the real status item and its popover. Both the icon and the keyboard
/// command use this same presentation path, including when the main window is closed.
@MainActor final class StatusBarController: NSObject, NSPopoverDelegate {
  private weak var model: AppModel?
  private var item: NSStatusItem?
  private let popover = NSPopover()
  private var observations: Set<AnyCancellable> = []

  func connect(_ model: AppModel) {
    guard self.model == nil else { return }
    self.model = model
    popover.behavior = .transient
    popover.delegate = self
    popover.animates = false
    popover.contentSize = NSSize(width: 390, height: 530)
    popover.contentViewController = NSHostingController(
      rootView: CompanionRoot().environmentObject(model).environmentObject(model.monitors))
    model.monitors.$snapshot.sink { [weak self] _ in
      Task { @MainActor in self?.updateTooltip() }
    }.store(in: &observations)
    setEnabled(model.menuBarEnabled)
  }

  func setEnabled(_ enabled: Bool) {
    if enabled, item == nil {
      let status = NSStatusBar.system.statusItem(withLength: NSStatusItem.squareLength)
      status.autosaveName = "macctl.monitors"
      status.button?.image = NSImage(
        systemSymbolName: "internaldrive", accessibilityDescription: "Mac Cleanup monitors")
      status.button?.image?.isTemplate = true
      status.button?.setAccessibilityLabel("Mac Cleanup menu bar monitors")
      status.button?.target = self
      status.button?.action = #selector(toggle)
      item = status
      updateTooltip()
    } else if !enabled, let item {
      popover.performClose(nil)
      NSStatusBar.system.removeStatusItem(item)
      self.item = nil
    }
  }

  func show() {
    guard let model else { return }
    guard model.menuBarEnabled else {
      model.error = "Enable ‘Show Mac Cleanup in the menu bar’ in Settings first."
      model.openMainWindow?()
      return
    }
    setEnabled(true)
    guard let button = item?.button else { return }
    if !popover.isShown {
      popover.show(relativeTo: button.bounds, of: button, preferredEdge: .minY)
      popover.contentViewController?.view.window?.title = "Mac Cleanup Menu Bar Monitors"
      popover.contentViewController?.view.window?.makeKey()
    }
  }

  func close() { popover.performClose(nil) }

  @objc private func toggle() {
    if popover.isShown { close() } else { show() }
  }

  private func updateTooltip() {
    guard let model else { return }
    item?.button?.toolTip =
      "Mac Cleanup · CPU \(model.monitors.snapshot.cpuText(isLoading: model.monitors.isInitialLoading)) · Memory \(model.monitors.snapshot.pressure)"
  }
}

private struct CompanionRoot: View {
  @EnvironmentObject var app: AppModel
  var body: some View {
    CompanionView()
      .background(Color(nsColor: .windowBackgroundColor))
      .preferredColorScheme(app.colorScheme)
  }
}
