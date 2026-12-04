import Charts
import MacctlKit
import SwiftUI

struct HomeView: View {
  @ObservedObject var model: CleanupModel
  @EnvironmentObject private var app: AppModel
  @State private var selectedAngle: Double?

  private var scanned: Bool { !model.report.isNull }
  private var hasItems: Bool { !model.selection.items.isEmpty }
  private var scanLocked: Bool { app.activeJob != nil || model.busy || app.applying }

  var body: some View {
    let items = model.selection.items
    let grouped = Dictionary(grouping: items, by: \.group)
    let categories = CleanupSection.allCases.map { section in
      let members = grouped[section.rawValue] ?? []
      return Category(section: section, count: members.count,
                      bytes: members.reduce(0) { $0 + $1.bytes },
                      partial: model.group(section)["coverage"].string == "partial")
    }.sorted { $0.bytes > $1.bytes }
    let total = items.reduce(0) { $0 + $1.bytes }
    Form {
      Section {
        HStack(spacing: 26) {
          chart(categories, total: total)
            .frame(minWidth: 188, idealWidth: 280, maxWidth: 310)
          VStack(alignment: .leading, spacing: 12) {
            Text(scanned ? "Cleanup results" : "Mac cleanup").font(.largeTitle.bold())
            Text(scanned ? "\(items.count.formatted()) eligible \(items.count == 1 ? "item" : "items")"
                         : "Find caches, logs, and downloads you can clear.")
              .font(.title3).foregroundStyle(.secondary)
            if model.busy {
              ProgressView(app.jobStage.isEmpty ? "Checking files…" : app.jobStage)
              Button("Stop Scan") { Task { await app.requestStop() } }.disabled(app.activeJob == nil)
            } else {
              Button {
                if hasItems { model.review(all: true) } else { Task { await model.scan(app) } }
              } label: {
                Label(hasItems ? "Clean All…" : scanned ? "Scan Again" : "Scan for Cleanup",
                      systemImage: hasItems ? "trash" : "magnifyingglass")
                  .font(.title3.weight(.semibold)).padding(.horizontal, 20).padding(.vertical, 5)
              }.buttonStyle(.borderedProminent).controlSize(.extraLarge).disabled(scanLocked)
              if hasItems {
                Text("Review available files while your apps stay open.")
                  .font(.callout).foregroundStyle(.secondary)
              }
            }
          }.frame(maxWidth: .infinity, alignment: .leading)
        }.padding(.vertical, 10)
      }

      if let error = model.error {
        Section { Label(error, systemImage: "exclamationmark.triangle").foregroundStyle(.secondary) }
      }

      Section(scanned ? "Space by category" : "Included in your scan") {
        ForEach(categories) { category in
          if scanned {
            Button { open(category.section) } label: { row(category, total: total) }
              .buttonStyle(.plain)
          } else {
            row(category, total: total)
          }
        }
      }
      if hasItems {
        Section("Largest cleanup items") {
          ForEach(items.sorted { $0.bytes > $1.bytes }.prefix(3)) { item in
            Button {
              model.open(CleanupSection(rawValue: item.group))
              model.query = item.name
              app.navigate("cleanup")
            } label: {
              HStack {
                Label(item.name, systemImage: "doc").lineLimit(1).truncationMode(.middle)
                Spacer()
                Text(spaceBytes(item.bytes)).monospacedDigit().foregroundStyle(.secondary)
                Image(systemName: "chevron.right").imageScale(.small).foregroundStyle(.tertiary)
              }.contentShape(Rectangle())
            }.buttonStyle(.plain)
          }
        }
      }
    }
    .formStyle(.grouped)
    .toolbar {
      if hasItems {
        Button("Scan Again", systemImage: "arrow.clockwise") { Task { await model.scan(app) } }
          .disabled(scanLocked)
      }
    }
    .modifier(CleanupReviewPresentation(model: model))
  }

  private func open(_ section: CleanupSection) {
    selectedAngle = nil
    model.open(section)
    app.navigate("cleanup")
  }

  private func chart(_ categories: [Category], total: Double) -> some View {
    ZStack {
      if total > 0 {
        Chart(categories.filter { $0.bytes > 0 }) { category in
          SectorMark(angle: .value("Size", category.bytes), innerRadius: .ratio(0.78),
                     angularInset: 1.2)
            .cornerRadius(3).foregroundStyle(category.color)
            .accessibilityLabel(category.section.title).accessibilityValue(spaceBytes(category.bytes))
        }.chartAngleSelection(value: $selectedAngle)
          .onChange(of: selectedAngle) { _, angle in
            guard let angle else { return }
            var end = 0.0
            for category in categories where category.bytes > 0 {
              end += category.bytes
              if angle < end { open(category.section); return }
            }
          }
      } else {
        Circle().strokeBorder(.quaternary, lineWidth: 16).accessibilityHidden(true)
      }
      VStack(spacing: 3) {
        if scanned {
          Text(total == 0 ? "0 bytes" : spaceBytes(total))
            .font(.system(size: 40, weight: .semibold)).tracking(-1.5)
            .lineLimit(1).minimumScaleFactor(0.7)
          Text("Reclaimable estimate").font(.callout).foregroundStyle(.secondary)
        } else {
          Image(systemName: "internaldrive").font(.largeTitle).foregroundStyle(.secondary)
        }
      }.allowsHitTesting(false)
    }.aspectRatio(1, contentMode: .fit).frame(height: 222)
  }

  private func row(_ group: Category, total: Double) -> some View {
    HStack(spacing: 12) {
      Label {
        Text(group.section.title)
      } icon: {
        Image(systemName: group.section.symbol).foregroundStyle(group.color)
      }
      if scanned && group.partial { Text("Partial scan").font(.caption).foregroundStyle(.secondary) }
      Spacer()
      if scanned {
        if group.bytes > 0 && total > 0 {
          Text((group.bytes / total).formatted(.percent.precision(.fractionLength(0))))
            .foregroundStyle(.secondary).monospacedDigit()
        }
        Text(group.count > 0 ? spaceBytes(group.bytes) : group.partial ? "Unknown" : "None found")
          .monospacedDigit().frame(minWidth: 75, alignment: .trailing)
        Image(systemName: "chevron.right").imageScale(.small).foregroundStyle(.tertiary)
      }
    }.frame(minHeight: 27).contentShape(Rectangle())
  }
}

private struct Category: Identifiable {
  let section: CleanupSection
  let count: Int
  let bytes: Double
  let partial: Bool
  var id: String { section.rawValue }
  var color: Color {
    switch section {
    case .system: .teal
    case .xcode: .indigo
    case .mail: .blue
    case .trash: .orange
    case .backups: .pink
    }
  }
}
