import AppKit
import MacctlKit
import SwiftUI

enum CleanupSection: String, CaseIterable, Identifiable {
  case system, xcode, mail, trash, backups
  var id: String { rawValue }
  var title: String {
    switch self {
    case .system: return "Caches & logs"
    case .xcode: return "Xcode files"
    case .mail: return "Mail downloads"
    case .trash: return "Trash bins"
    case .backups: return "Device backups"
    }
  }
  var symbol: String {
    switch self {
    case .system: return "externaldrive"
    case .xcode: return "hammer"
    case .mail: return "envelope"
    case .trash: return "trash"
    case .backups: return "iphone"
    }
  }
  var detail: String {
    switch self {
    case .system:
      return "App caches and diagnostic logs. Shared system locations are available for inspection."
    case .xcode:
      return
        "Build data, documentation caches and device support. Xcode may need to rebuild or download these again."
    case .mail:
      return
        "Local attachment downloads. Keep copies you’ve edited. Mail messages stay in their mailboxes."
    case .trash:
      return "Items already in Trash on your Mac and mounted drives. Removing them is permanent."
    case .backups: return "Local iPhone and iPad backups. A backup may be your only recovery copy."
    }
  }
}

@MainActor final class CleanupModel: ObservableObject {
  @Published var report: JSON = .null
  @Published var selection = CleanupSelection(report: .null)
  @Published var busy = false
  @Published var error: String?
  @Published fileprivate var section: CleanupSection?
  @Published var query = ""
  @Published fileprivate var batch: CleanupBatch?
  var reviewID: String?

  func finishReview() {
    batch = nil
    accept(.null)
  }
  func accept(_ data: JSON) {
    report = data
    selection = CleanupSelection(report: data)
    error = nil
    section = nil
    query = ""
  }
  func group(_ section: CleanupSection) -> JSON {
    report["groups"].array.first { $0["id"].string == section.rawValue } ?? .null
  }
  func open(_ section: CleanupSection?) {
    self.section = section
    query = ""
  }
  func review(all: Bool) {
    if all { selection.selectAll() }
    guard !selection.selected.isEmpty else { return }
    batch = CleanupBatch(items: selection.selected, all: all)
  }
  func scan(_ app: AppModel) async {
    guard !busy else { return }
    busy = true
    accept(.null)
    defer { busy = false }
    do {
      let result = try await app.perform("cleanup.inspect", params: .object([:]), background: true)
      guard result.succeeded else {
        throw ClientError.message(result.failureMessage ?? "Cleanup scan failed")
      }
      accept(result.data)
    } catch { self.error = error.localizedDescription }
  }
}

private struct CleanupBatch: Identifiable {
  let id = UUID()
  let items: [CleanupItem]
  let all: Bool
  var permanentCount: Int { items.filter(\.permanent).count }
  var bytes: Double { items.reduce(0) { $0 + $1.bytes } }
}

struct CleanupView: View {
  @ObservedObject var model: CleanupModel
  @EnvironmentObject var app: AppModel

  var body: some View {
    GeometryReader { geometry in
      VStack(spacing: 0) {
        HStack(alignment: .top) {
          PageHeading(
            title: "Cleanup",
            subtitle: model.report.isNull
              ? ""
              : "\(model.selection.items.count) items · \(spaceBytes(model.selection.items.reduce(0) { $0 + $1.bytes })) available to review"
          )
          Spacer()
          if !model.report.isNull {
            Button("Scan Again", systemImage: "arrow.clockwise") { Task { await model.scan(app) } }
              .disabled(model.busy || app.activeJob != nil)
          }
        }.padding(MacStyle.inset)
        if let error = model.error {
          InlineMessage(
            title: "Scan needs attention", message: error,
            symbol: "exclamationmark.triangle", color: .orange
          )
          .padding(.horizontal, MacStyle.inset).padding(.bottom, 12)
        }
        if model.busy {
          VStack(spacing: 16) {
            ProgressView("Finding cleanup items…")
            Text(app.jobStage.isEmpty ? "Checking caches, logs and downloads…" : app.jobStage)
              .foregroundStyle(.secondary)
            Button("Stop Scan") { Task { await app.requestStop() } }.disabled(app.activeJob == nil)
          }.frame(maxWidth: .infinity, maxHeight: .infinity)
        } else if model.report.isNull {
          intro
        } else {
          HStack(spacing: 0) {
            categories.frame(width: 186)
            Divider()
            files.frame(maxWidth: .infinity, maxHeight: .infinity)
          }.frame(minHeight: 0, maxHeight: .infinity).clipped()
          Divider()
          actionBar.zIndex(1)
        }
      }
      .frame(width: geometry.size.width, height: geometry.size.height, alignment: .top)
    }
    .modifier(CleanupReviewPresentation(model: model))
  }

  private var intro: some View {
    ScrollView {
      VStack(alignment: .leading, spacing: 24) {
        HStack(alignment: .center, spacing: 20) {
          VStack(alignment: .leading, spacing: 6) {
            Text("Scan this Mac").font(.title2.weight(.medium))
            Text("Review files before moving them to Trash.").foregroundStyle(.secondary)
          }
          Spacer()
          Button("Scan for Cleanup") { Task { await model.scan(app) } }
            .buttonStyle(.borderedProminent).controlSize(.large).disabled(app.activeJob != nil)
        }
        Divider()
        ForEach(CleanupSection.allCases) { section in
          HStack(alignment: .top, spacing: 16) {
            Image(systemName: section.symbol).font(.body).foregroundStyle(.secondary).frame(
              width: 20)
            VStack(alignment: .leading, spacing: 4) {
              Text(section.title).font(.body.weight(.medium))
              Text(section.detail).font(.callout).foregroundStyle(.secondary)
            }
          }
        }
      }.padding(MacStyle.inset).frame(maxWidth: 780, alignment: .leading)
        .frame(maxWidth: .infinity, alignment: .leading)
    }

  }

  private var categories: some View {
    ScrollView {
      VStack(alignment: .leading, spacing: 6) {
        categoryButton(nil, title: "All Items", symbol: "square.grid.2x2")
        Divider().padding(.vertical, 8)
        ForEach(CleanupSection.allCases) { section in
          categoryButton(section, title: section.title, symbol: section.symbol)
        }
      }.padding(12)
    }

  }

  private func categoryButton(_ section: CleanupSection?, title: String, symbol: String)
    -> some View
  {
    let items = model.selection.items.filter { section == nil || $0.group == section?.rawValue }
    let paths = Set(items.map(\.path))
    let count = paths.intersection(model.selection.paths).count
    let partial = section.map { model.group($0)["coverage"].string == "partial" } ?? false
    return HStack(spacing: 9) {
      Button {
        model.selection.set(paths, selected: count != paths.count)
      } label: {
        Image(
          systemName: count == 0
            ? "square" : count == paths.count ? "checkmark.square.fill" : "minus.square.fill"
        )
        .foregroundStyle(count > 0 ? Color.accentColor : Color.secondary)
      }.buttonStyle(.plain).disabled(paths.isEmpty)
        .accessibilityLabel("Select \(title)")
        .accessibilityValue("\(count) of \(paths.count) selected")
      Button {
        model.open(section)
      } label: {
        HStack(spacing: 9) {
          Image(systemName: symbol).frame(width: 18).foregroundStyle(.secondary)
          VStack(alignment: .leading, spacing: 4) {
            Text(title).font(.system(size: 13, weight: .medium))
            Text(
              items.isEmpty
                ? (partial ? "Access needed" : "No items")
                : spaceBytes(items.reduce(0) { $0 + $1.bytes })
            )
            .font(.caption).foregroundStyle(.secondary)
          }
          Spacer(minLength: 0)
        }.contentShape(Rectangle())
      }.buttonStyle(.plain).accessibilityLabel("Show \(title)")
    }.padding(.horizontal, 9).padding(.vertical, 9)
      .background(
        model.section == section ? Color.accentColor.opacity(0.12) : Color.clear,
        in: RoundedRectangle(cornerRadius: 8))
  }

  private var files: some View {
    let sections = model.section.map { [$0] } ?? CleanupSection.allCases
    let eligible = Set(model.selection.items.map(\.path))
    return VStack(alignment: .leading, spacing: 0) {
      HStack {
        Text(model.section?.title ?? "All Items").font(.title3.weight(.semibold))
        Spacer()
        TextField("Search files", text: $model.query)
          .textFieldStyle(.roundedBorder).frame(maxWidth: 240)
      }.padding(20)
      Divider()
      ScrollView {
        LazyVStack(alignment: .leading, spacing: 22) {
          ForEach(sections) { section in
            let group = model.group(section)
            let rows = group["items"].array.filter {
              model.query.isEmpty
                || ($0["name"].text + " " + $0["location"].text)
                  .localizedCaseInsensitiveContains(model.query)
            }
            if !rows.isEmpty || model.query.isEmpty {
              VStack(alignment: .leading, spacing: 12) {
                if model.section == nil {
                  Text(section.title).font(.system(size: 13, weight: .semibold))
                }
                if model.query.isEmpty
                  && (model.section != nil || section == .trash || section == .backups
                    || section == .mail)
                {
                  Text(section.detail).font(.callout).foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
                }
                if group["coverage"].string == "partial" {
                  DisclosureGroup("Some locations couldn’t be read") {
                    ForEach(Array(group["issues"].array.enumerated()), id: \.offset) { _, issue in
                      Text(issue["path"]["display"].text + "\n" + issue["message"].text)
                        .font(.caption).foregroundStyle(.secondary).textSelection(.enabled)
                    }
                  }.font(.caption)
                }
                ForEach(rows, id: \.self) { row in
                  fileRow(row, selectable: eligible.contains(row["path"]["display"].text))
                  Divider()
                }
                if rows.isEmpty {
                  Text(
                    group["coverage"].string == "partial"
                      ? "Check the scan issues above, then scan again." : "No items found."
                  )
                  .foregroundStyle(.secondary).font(.callout)
                }
                if (group["omitted_children"].number ?? 0) > 0 {
                  Text(
                    "\(group["omitted_children"].text) more entries exceed this scan’s list limit."
                  )
                  .font(.caption).foregroundStyle(.secondary)
                }
              }
            }
          }
          if !model.query.isEmpty
            && !sections.contains(where: { section in
              model.group(section)["items"].array.contains {
                ($0["name"].text + " " + $0["location"].text).localizedCaseInsensitiveContains(
                  model.query)
              }
            })
          {
            ContentUnavailableView.search(text: model.query)
          }
        }.padding(20)
      }
    }
  }

  private func fileRow(_ item: JSON, selectable: Bool) -> some View {
    let path = item["path"]["display"].text
    return HStack(spacing: 12) {
      Toggle(
        "Select \(item["name"].text)",
        isOn: Binding(
          get: { model.selection.paths.contains(path) },
          set: { model.selection.set([path], selected: $0) })
      )
      .labelsHidden().toggleStyle(.checkbox).disabled(!selectable)
      VStack(alignment: .leading, spacing: 3) {
        Text(item["name"].text).font(.body).lineLimit(1).truncationMode(.middle)
        Text(item["location"].text + (selectable ? "" : " · inspection only"))
          .font(.caption).foregroundStyle(.secondary).lineLimit(1)
      }.help(path)
      Spacer(minLength: 8)
      Text(
        (item["coverage"].string == "partial" ? "≥ " : "")
          + spaceBytes(item["allocated_bytes"].number)
      )
      .monospacedDigit().font(.callout)
      if item["path"]["bytes_base64"].isNull {
        Button {
          NSWorkspace.shared.activateFileViewerSelecting([URL(fileURLWithPath: path)])
        } label: {
          Image(systemName: "arrow.up.right.square")
        }
        .buttonStyle(.plain).help("Reveal in Finder").accessibilityLabel(
          "Reveal \(item["name"].text) in Finder")
      }
    }.padding(.vertical, 4)
  }

  private var actionBar: some View {
    HStack(spacing: 14) {
      VStack(alignment: .leading, spacing: 4) {
        Text(
          model.selection.paths.isEmpty
            ? "Choose what to clean"
            : "\(model.selection.paths.count) selected · \(spaceBytes(model.selection.selected.reduce(0) { $0 + $1.bytes }))"
        )
        .font(.system(size: 13, weight: .semibold)).monospacedDigit()
        Text(
          model.selection.paths.isEmpty
            ? "Review the files before cleaning." : "Selection includes all categories and filters."
        ).font(.caption).foregroundStyle(.secondary)
      }
      Spacer(minLength: 6)
      if !model.selection.paths.isEmpty {
        Button("Clear") { model.selection.clear() }.buttonStyle(.link)
        Button("Clean All…") { model.review(all: true) }.controlSize(.large)
        Button("Clean Selected…") { model.review(all: false) }
          .buttonStyle(.borderedProminent).controlSize(.large)
      } else {
        Button("Clean All…") { model.review(all: true) }
          .buttonStyle(.borderedProminent).controlSize(.large)
          .disabled(model.selection.items.isEmpty)
      }
    }.padding(.horizontal, 24).padding(.vertical, 18)
      .background(MacStyle.surface)
      .disabled(app.activeJob != nil || app.applying)
  }
}

struct CleanupReviewPresentation: ViewModifier {
  @ObservedObject var model: CleanupModel
  @EnvironmentObject var app: AppModel

  func body(content: Content) -> some View {
    content.sheet(item: $model.batch) { batch in
      CleanupReviewSheet(batch: batch, model: model).environmentObject(app)
    }
  }
}

private struct CleanupReviewSheet: View {
  let batch: CleanupBatch
  @ObservedObject var model: CleanupModel
  @EnvironmentObject var app: AppModel
  @Environment(\.dismiss) private var dismiss
  @State private var skipped: [String: String] = [:]
  @State private var checked = false
  @State private var permanent = false
  @State private var frozen: FrozenReview?
  @State private var preparing = false
  @State private var error: String?

  private var available: [CleanupItem] { batch.items.filter { skipped[$0.path] == nil } }
  private var permanentCount: Int { available.filter(\.permanent).count }
  private var recoveryCount: Int {
    frozen?.plan["actions"].array.filter { $0["kind"].string == "files.quarantine" }.count ?? 0
  }
  private var trashCount: Int { available.count - permanentCount - recoveryCount }
  private var ready: Bool { checked && !available.isEmpty && (permanentCount == 0 || permanent) }
  private var displayedBytes: Double {
    frozen.map { $0.plan["actions"].array.reduce(0) { $0 + ($1["estimated_bytes"].number ?? 0) } }
      ?? available.reduce(0) { $0 + $1.bytes }
  }
  private func displayedBytes(_ item: CleanupItem) -> Double {
    frozen?.plan["actions"].array.first { $0["params"]["path"]["display"].string == item.path }?[
      "estimated_bytes"
    ].number ?? item.bytes
  }
  var body: some View {
    Group {
      if app.applying {
        VStack(alignment: .leading, spacing: 18) {
          Text("Cleaning your Mac").font(.title2.weight(.semibold))
          if let progress = app.cleanupProgress {
            VStack(alignment: .leading, spacing: 6) {
              ProgressView(value: Double(progress.processed), total: Double(progress.total)) {
                Text(progress.summary).font(.headline).monospacedDigit()
              }.progressViewStyle(.linear)
              HStack {
                Text(progress.detail).lineLimit(1).truncationMode(.middle).help(progress.detail)
                Spacer()
                Text("\(progress.cleaned) cleaned · \(progress.skipped) skipped").monospacedDigit()
              }.font(.callout).foregroundStyle(.secondary)
            }
          } else {
            HStack {
              ProgressView().controlSize(.small)
              Text("Preparing cleanup…").font(.callout)
            }
          }
        }.padding(28)
      } else {
        reviewContent
      }
    }.frame(width: 610)
      .interactiveDismissDisabled(preparing || app.applying)
      .task { await prepare() }
      .onChange(of: app.error) { _, value in if let value { error = value } }
  }

  private var reviewContent: some View {
    VStack(alignment: .leading, spacing: 18) {
      Text("Review Cleanup").font(.system(size: 25, weight: .semibold))
      Text(
        "\(available.count) \(available.count == 1 ? "item" : "items") · \(spaceBytes(displayedBytes)) \(frozen == nil ? "on disk" : "file size")"
      )
      .font(.title3).monospacedDigit()
      if checked && trashCount > 0 {
        Text(
          "\(trashCount) \(trashCount == 1 ? "item will" : "items will") move to Trash. Empty Trash later to release disk space."
        )
        .font(.callout).foregroundStyle(.secondary)
      }
      if recoveryCount > 0 {
        Text("Finder’s Trash is unavailable. \(recoveryCount) \(recoveryCount == 1 ? "item will" : "items will") move to Recently Removed in Mac Cleanup. Restore them there, or delete them there to release space.")
          .font(.callout).foregroundStyle(.secondary)
      }
      if permanentCount > 0 {
        Label(
          "\(permanentCount) \(permanentCount == 1 ? "item" : "items") already in Trash will be permanently deleted.",
          systemImage: "exclamationmark.triangle"
        )
        .font(.callout).foregroundStyle(.orange)
      }
      ScrollView {
        LazyVStack(alignment: .leading, spacing: 12) {
          ForEach(available) { item in
            HStack(alignment: .top) {
              VStack(alignment: .leading, spacing: 3) {
                Text(item.name).font(.body.weight(.medium))
                Text(item.path).font(.caption).foregroundStyle(.secondary).textSelection(.enabled)
                if item.permanent {
                  Text("Permanent removal").font(.caption).foregroundStyle(.orange)
                }
              }
              Spacer()
              Text(spaceBytes(displayedBytes(item))).font(.callout).monospacedDigit()
            }
            Divider()
          }
        }
      }.frame(height: 230)
      if checked && !available.isEmpty {
        Text("Files that change or come into use before cleanup are skipped.")
          .font(.caption).foregroundStyle(.secondary)
      }
      if !skipped.isEmpty {
        DisclosureGroup("\(skipped.count) skipped") {
          ScrollView {
            VStack(alignment: .leading, spacing: 6) {
              ForEach(batch.items.filter { skipped[$0.path] != nil }) { item in
                Text(item.name + " — " + (skipped[item.path] ?? "")).font(.callout).help(item.path)
              }
            }.frame(maxWidth: .infinity, alignment: .leading)
          }.frame(maxHeight: 105)
        }
      }
      if checked && available.isEmpty {
        Text("No items are ready to clean. You can keep using your apps and check again later.")
          .foregroundStyle(.secondary)
      }
      if permanentCount > 0 {
        Toggle(
          "I understand the selected Trash items will be permanently deleted.", isOn: $permanent)
      }
      if preparing {
        HStack {
          ProgressView().controlSize(.small)
          Text("Checking open files and preparing cleanup…").font(.callout)
        }
      }
      if checked && available.isEmpty && error == nil {
        Button("Check Again") { Task { await prepare() } }
      }
      if let error {
        Text(error).font(.callout).foregroundStyle(.red).textSelection(.enabled)
        Button("Check Again") { Task { await prepare() } }.disabled(preparing)
      }
      Divider()
      HStack {
        Button("Cancel") { dismiss() }.keyboardShortcut(.cancelAction)
        Spacer()
        Button(skipped.isEmpty ? (batch.all ? "Clean All" : "Clean Selected") : "Clean Available") {
          guard let frozen, ready else { return }
          Task { await app.apply(frozen, irreversible: permanent) }
        }.buttonStyle(.borderedProminent).controlSize(.large)
          .disabled(!ready || frozen == nil || preparing || app.applying || error != nil)
      }
    }.padding(28)
  }

  private func prepare() async {
    guard !preparing else { return }
    preparing = true
    checked = false
    frozen = nil
    permanent = false
    error = nil
    defer { preparing = false }
    do {
      let response = try await app.client.call(
        "plan.create",
        .object([
          "actions": .array(batch.items.map(\.request)), "available_cleanup_only": .bool(true)
        ]))
      guard response.succeeded else {
        throw ClientError.message(response.failureMessage ?? "Could not prepare cleanup")
      }
      var omissions: [String: String] = [:]
      let requested = Set(batch.items.map(\.path))
      for row in response.data["skipped"].array {
        guard let path = row["path"].string, requested.contains(path),
              let reason = row["reason"].string, omissions[path] == nil else {
          throw ClientError.message("The skipped files did not match this review. Scan again.")
        }
        omissions[path] = reason
      }
      skipped = omissions
      if available.isEmpty && response.data["actions"].array.isEmpty {
        checked = true
        return
      }
      let review = try CleanupSelection.freeze(plan: response.data, items: available, allowRecoveryFolder: true)
      checked = true
      frozen = review
      model.reviewID = review.id
    } catch { self.error = error.localizedDescription }
  }
}
