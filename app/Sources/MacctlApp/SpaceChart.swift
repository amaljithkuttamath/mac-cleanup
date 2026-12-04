import MacctlKit
import SwiftUI

func spaceBytes(_ value: Double?) -> String {
  guard let value, value >= 0, let bytes = Int64(exactly: value) else { return "Unavailable" }
  return ByteCountFormatter.string(fromByteCount: bytes, countStyle: .file)
}

struct SpaceChart: View {
  let items: [JSON]
  let shares: [SpaceShare]
  @Binding var focus: Int?
  @AppStorage("storageChartStyle") private var style = "ring"
  @State private var hovered: Int?
  let inspect: (SpaceShare) -> Void
  var total: Double { shares.reduce(0) { $0 + $1.bytes } }
  var focused: SpaceShare? { shares.first { $0.id == focus } ?? shares.first }
  static let palette = [
    Color(red: 0.15, green: 0.36, blue: 0.62), Color(red: 0.10, green: 0.44, blue: 0.45),
    Color(red: 0.38, green: 0.31, blue: 0.58), Color(red: 0.52, green: 0.35, blue: 0.18),
    Color(red: 0.22, green: 0.40, blue: 0.32), Color(red: 0.48, green: 0.28, blue: 0.38),
    Color(red: 0.32, green: 0.38, blue: 0.50),
  ]
  private func color(_ share: SpaceShare) -> Color {
    guard share.index != nil, let rank = shares.firstIndex(where: { $0.id == share.id }) else {
      return Color(red: 0.32, green: 0.35, blue: 0.39)
    }
    return Self.palette[rank % Self.palette.count]
  }
  private func title(_ share: SpaceShare) -> String {
    share.index.map { items[$0]["name"].text } ?? "Other items"
  }
  private func icon(_ share: SpaceShare) -> String {
    guard let i = share.index else { return "ellipsis" }
    return items[i]["kind"].string == "directory" ? "folder.fill" : "doc.fill"
  }
  private func shareText(_ share: SpaceShare) -> String {
    let percent = 100 * share.bytes / total
    return percent < 1 ? "<1%" : String(format: "%.0f%%", percent)
  }
  var body: some View {
    VStack(alignment: .leading, spacing: 12) {
      HStack {
        Text("Size breakdown").font(.headline)
        Spacer()
        Picker("Chart style", selection: $style) {
          Text("Ring").tag("ring")
          Text("Map").tag("map")
          Text("Bars").tag("bars")
        }.labelsHidden().pickerStyle(.segmented).frame(width: 184)
      }
      if shares.isEmpty {
        Text("No allocated file data in this scan.").foregroundStyle(.secondary).padding(
          .vertical, 16)
      } else {
        switch style {
        case "map": map
        case "bars": bars
        default: ring
        }
        if let focused {
          HStack(spacing: 9) {
            Image(systemName: icon(focused)).foregroundStyle(color(focused)).accessibilityHidden(
              true)
            Text(title(focused)).lineLimit(1).truncationMode(.middle).font(
              .callout.weight(.semibold))
            Text("\(spaceBytes(focused.bytes)) · \(shareText(focused))").font(
              .callout
            ).monospacedDigit().foregroundStyle(.secondary)
            Spacer(minLength: 4)
            Button(
              focused.index.map {
                items[$0]["kind"].string == "directory" ? "Open folder" : "Quick Look"
              } ?? "Show items"
            ) { inspect(focused) }
            .disabled(
              focused.index.map {
                !items[$0]["path"]["bytes_base64"].isNull
                  || items[$0]["path"]["display"].string == nil
              } ?? false)
          }.frame(minHeight: 26)
        }
      }
    }
  }
  private var ring: some View {
    HStack(spacing: 26) {
      ZStack {
        ForEach(Array(shares.enumerated()), id: \.element.id) { index, share in
          let start = shares.prefix(index).reduce(0) { $0 + $1.bytes } / total
          let arc = StorageArc(start: start, end: start + share.bytes / total)
          Button {
            focus = share.id
          } label: {
            arc.fill(color(share).gradient).overlay { arc.stroke(MacStyle.surface, lineWidth: 1.5) }
              .opacity(focused?.id == share.id || hovered == share.id ? 1 : 0.8).contentShape(arc)
          }.buttonStyle(.plain).help(description(share)).accessibilityLabel(description(share))
            .onHover { hovered = $0 ? share.id : nil }
        }
        if let focused {
          VStack(spacing: 3) {
            Text(shareText(focused)).font(.system(size: 31, weight: .semibold)).monospacedDigit()
            Text(title(focused)).font(.caption.weight(.medium)).lineLimit(2).truncationMode(.middle)
          }.frame(width: 105).multilineTextAlignment(.center).allowsHitTesting(false)
        }
      }.frame(width: 192, height: 192)
      VStack(spacing: 2) {
        ForEach(shares) { share in
          Button {
            focus = share.id
          } label: {
            HStack(spacing: 9) {
              RoundedRectangle(cornerRadius: 2).fill(color(share)).frame(width: 9, height: 9)
              Text(title(share)).lineLimit(1).truncationMode(.middle)
              Spacer(minLength: 4)
              Text(spaceBytes(share.bytes)).monospacedDigit().foregroundStyle(.secondary)
            }.font(.callout).padding(.horizontal, 8).padding(.vertical, 5)
              .background(
                focused?.id == share.id ? Color.primary.opacity(0.08) : .clear,
                in: RoundedRectangle(cornerRadius: 6)
              ).contentShape(Rectangle())
          }.buttonStyle(.plain).accessibilityLabel(description(share)).accessibilityAddTraits(
            focused?.id == share.id ? .isSelected : [])
        }
      }
    }.padding(16).background(MacStyle.surface, in: RoundedRectangle(cornerRadius: 14))
  }
  private var map: some View {
    GeometryReader { g in
      let tiles = SpaceMap.layout(shares.map(\.bytes), width: g.size.width, height: g.size.height)
      ZStack(alignment: .topLeading) {
        ForEach(tiles) { tile in
          let share = shares[tile.id]
          let width = max(0, tile.width - 2)
          let height = max(0, tile.height - 2)
          Button {
            focus = share.id
          } label: {
            ZStack(alignment: .topLeading) {
              Rectangle().fill(color(share))
              if hovered == share.id { Color.white.opacity(0.09) }
              if width >= 68 && height >= 30 {
                VStack(alignment: .leading, spacing: 4) {
                  if width >= 130 && height >= 85 {
                    HStack {
                      Image(systemName: icon(share))
                      Spacer()
                      Text(shareText(share)).monospacedDigit()
                    }.font(.caption.weight(.semibold))
                    Spacer(minLength: 1)
                  }
                  Text(title(share)).font(
                    .system(size: width >= 180 && height >= 100 ? 19 : 12, weight: .semibold)
                  ).lineLimit(height >= 75 ? 2 : 1).truncationMode(.middle)
                  if height >= 54 {
                    Text(spaceBytes(share.bytes)).font(.caption).monospacedDigit()
                  }
                }.foregroundStyle(.white).padding(width > 130 && height > 70 ? 12 : 6)
              }
            }.frame(width: width, height: height).clipped()
              .overlay {
                if focused?.id == share.id {
                  Rectangle().strokeBorder(.white.opacity(0.92), lineWidth: 2)
                }
              }
              .contentShape(Rectangle())
          }.buttonStyle(.plain).onHover { hovered = $0 ? share.id : nil }
            .position(x: tile.x + tile.width / 2, y: tile.y + tile.height / 2)
            .help(description(share)).accessibilityLabel(description(share))
            .accessibilityAddTraits(focused?.id == share.id ? .isSelected : [])
        }
      }
    }.frame(height: 236).clipShape(RoundedRectangle(cornerRadius: 10))
  }
  private var bars: some View {
    VStack(spacing: 3) {
      ForEach(shares) { share in
        Button {
          focus = share.id
        } label: {
          HStack(spacing: 12) {
            Text(title(share)).lineLimit(1).truncationMode(.middle).frame(
              width: 140, alignment: .leading)
            GeometryReader { g in
              Capsule().fill(Color.primary.opacity(0.06)).overlay(alignment: .leading) {
                Capsule().fill(color(share)).frame(width: g.size.width * share.bytes / total)
              }
            }.frame(height: 8)
            Text(spaceBytes(share.bytes)).frame(width: 72, alignment: .trailing)
            Text(shareText(share)).foregroundStyle(.secondary).frame(
              width: 40, alignment: .trailing)
          }.font(.callout).monospacedDigit().padding(.horizontal, 8).padding(.vertical, 5)
            .background(
              focused?.id == share.id ? Color.primary.opacity(0.07) : .clear,
              in: RoundedRectangle(cornerRadius: 6)
            ).contentShape(Rectangle())
        }.buttonStyle(.plain).accessibilityLabel(description(share))
          .accessibilityAddTraits(focused?.id == share.id ? .isSelected : [])
      }
    }
  }
  private func description(_ share: SpaceShare) -> String {
    "\(title(share)), \(spaceBytes(share.bytes)), \(shareText(share)) of measured space"
  }
}

private struct StorageArc: Shape {
  let start: Double, end: Double
  func path(in rect: CGRect) -> Path {
    let center = CGPoint(x: rect.midX, y: rect.midY)
    let radius = min(rect.width, rect.height) / 2 - 1
    let first = Angle.degrees(360 * start - 90)
    let last = Angle.degrees(360 * end - 90)
    var path = Path()
    path.addArc(center: center, radius: radius, startAngle: first, endAngle: last, clockwise: false)
    path.addArc(
      center: center, radius: radius * 0.64, startAngle: last, endAngle: first, clockwise: true)
    path.closeSubpath()
    return path
  }
}
