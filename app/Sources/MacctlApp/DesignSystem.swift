import AppKit
import MacctlKit
import SwiftUI

/// Native surfaces and category color are shared across navigation, tasks and the companion.
enum MacStyle {
  static let inset: CGFloat = 28
  static let surface = Color(
    nsColor: NSColor(name: nil) { appearance in
      appearance.bestMatch(from: [.darkAqua, .aqua]) == .darkAqua
        ? NSColor(calibratedRed: 0.16, green: 0.17, blue: 0.18, alpha: 1)
        : NSColor(calibratedRed: 0.96, green: 0.97, blue: 0.98, alpha: 1)
    })
  static func color(_ group: String) -> Color {
    switch group {
    case "Cleanup": return .teal
    case "Storage": return .blue
    case "Applications": return .indigo
    case "Performance & privacy": return .purple
    case "Recovery & automation": return .orange
    default: return .secondary
    }
  }
}
struct ToolGlyph: View {
  let symbol: String
  var color: Color = .teal
  var size: CGFloat = 36
  var body: some View {
    Image(systemName: symbol)
      .font(.system(size: size * 0.47, weight: .medium))
      .foregroundStyle(color)
      .frame(width: size, height: size)

      .accessibilityHidden(true)
  }
}
struct PageHeading: View {
  let title: String
  let subtitle: String
  var body: some View {
    VStack(alignment: .leading, spacing: 6) {
      Text(title).font(.system(size: 30, weight: .medium)).tracking(-0.8)
      if !subtitle.isEmpty {
        Text(subtitle).font(.body).foregroundStyle(.secondary).fixedSize(
          horizontal: false, vertical: true)
      }
    }
  }
}
struct Surface: ViewModifier {
  func body(content: Content) -> some View {
    content.padding(22).background(MacStyle.surface, in: RoundedRectangle(cornerRadius: 14))
  }
}
extension View {
  func taskSurface() -> some View { modifier(Surface()) }
}
struct TaskRow: View {
  @State private var hovered = false
  let title: String, subtitle: String, symbol: String
  var color: Color = .teal
  let action: () -> Void
  var body: some View {
    Button(action: action) {
      HStack(spacing: 12) {
        ToolGlyph(symbol: symbol, color: color)
        VStack(alignment: .leading, spacing: 4) {
          Text(title).font(.system(size: 14, weight: .semibold)).foregroundStyle(.primary)
          Text(subtitle).font(.system(size: 12)).foregroundStyle(.secondary).fixedSize(
            horizontal: false, vertical: true)
        }
        Spacer(minLength: 8)
        Image(systemName: "chevron.right").font(.system(size: 10, weight: .semibold))
          .foregroundStyle(.secondary)
      }.padding(.vertical, 12).padding(.horizontal, 14).contentShape(Rectangle())
    }.buttonStyle(.plain)
      .background(
        hovered ? Color.primary.opacity(0.045) : .clear, in: RoundedRectangle(cornerRadius: 10)
      )
      .onHover { hovered = $0 }
  }
}
struct StorageSummary: View {
  @EnvironmentObject var app: AppModel
  var compact = false
  var body: some View {
    VStack(alignment: .leading, spacing: compact ? 10 : 16) {
      HStack {
        Label("Storage", systemImage: "internaldrive").font(.system(size: 13, weight: .semibold))
        Spacer()
        Button {
          Task { await app.refreshDisk() }
        } label: {
          Image(systemName: "arrow.clockwise").font(.system(size: 11, weight: .medium))
        }.buttonStyle(.plain).help("Refresh storage").accessibilityLabel("Refresh storage")
      }
      if let total = app.diskTotal, let free = app.diskFree, total > 0 {
        VStack(alignment: .leading, spacing: 8) {
          HStack(alignment: .firstTextBaseline, spacing: 8) {
            Text(ByteCountFormatter.string(fromByteCount: free, countStyle: .file))
              .font(.system(size: compact ? 21 : 46, weight: .medium))
              .tracking(compact ? -0.4 : -1.5).monospacedDigit()
            Text("available").font(compact ? .caption : .body).foregroundStyle(.secondary)
          }
          GeometryReader { geometry in
            let used = min(1, max(0, Double(total - free) / Double(total)))
            let count = max(1, Int(geometry.size.width / (compact ? 6 : 9)))
            let step = geometry.size.width / CGFloat(count)
            Canvas { context, size in
              for index in 0..<count {
                let rect = CGRect(
                  x: CGFloat(index) * step, y: 0,
                  width: max(1, step - 2), height: size.height)
                let filled = CGFloat(index) < used * CGFloat(count)
                context.fill(
                  Path(roundedRect: rect, cornerRadius: 1.5),
                  with: .color(filled ? .primary.opacity(0.70) : .secondary.opacity(0.16)))
              }
            }
          }.frame(height: compact ? 10 : 22).accessibilityHidden(true)
          Text(
            "\(ByteCountFormatter.string(fromByteCount: total - free, countStyle: .file)) used of \(ByteCountFormatter.string(fromByteCount: total, countStyle: .file))"
          )
          .font(.system(size: 11)).foregroundStyle(.secondary)
        }
      } else {
        Text(app.diskUnavailable ? "Storage unavailable" : "Measuring storage…")
          .font(.system(size: 13)).foregroundStyle(.secondary)
      }
    }
  }
}
