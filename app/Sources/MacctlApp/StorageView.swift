import AppKit
import MacctlKit
import SwiftUI

@MainActor final class StorageModel: ObservableObject {
  @Published var data: JSON = .null
  @Published var busy = false
  @Published var error: String?
  @Published var selection: Set<String> = [] {
    didSet { if selection != oldValue { acknowledgeActivity = false } }
  }
  @Published var acknowledgeActivity = false
  @Published var trail: [URL] = []
  var shares: [SpaceShare] {
    SpaceShare.breakdown(
      items.map { $0["allocated_bytes"].number ?? 0 },
      omittedBytes: data["omitted_allocated_bytes"].number ?? 0)
  }
  var current: URL? { trail.last }
  var items: [JSON] { data["items"].array }
  func path(_ item: JSON) -> String? {
    guard item["path"]["bytes_base64"].isNull else { return nil }
    return item["path"]["display"].string
  }
  func scan(_ url: URL, app: AppModel, newTrail: [URL]? = nil) async {
    guard !busy else { return }
    busy = true
    error = nil
    acknowledgeActivity = false
    selection = []
    data = .null
    if let newTrail { trail = newTrail } else { trail.append(url) }
    defer { busy = false }
    do {
      let result = try await app.perform(
        "storage.tree",
        params: .object([
          "path": .string(url.path), "mode": .string("full"), "limit": .number(1000),
        ]), background: true)
      guard result.succeeded else {
        throw ClientError.message(result.failureMessage ?? "Folder scan failed")
      }
      data = result.data
    } catch { self.error = error.localizedDescription }
  }
}
struct StorageView: View {
  @EnvironmentObject var app: AppModel
  @ObservedObject var model: StorageModel
  @State private var focus: Int?
  @State private var search = ""
  @State private var onlyOther = false
  var body: some View {
    ScrollViewReader { reader in
      ScrollView {
        VStack(alignment: .leading, spacing: 19) {
          HStack(spacing: 12) {
            ToolGlyph(symbol: "internaldrive", color: .blue, size: 38)
            Text("Space Explorer").font(.system(size: 26, weight: .bold)).tracking(-0.5)
            Spacer()
            Button("Choose Folder…", systemImage: "folder") { choose() }
              .disabled(model.busy)
          }.id("top")
          if let current = model.current {
            folderHeader(current)
            if model.busy && model.data.isNull {
              VStack(spacing: 14) {
                ProgressView("Measuring \(current.lastPathComponent)…")
                Text(app.jobStage.isEmpty ? "Starting scan…" : app.jobStage).font(.callout)
                  .foregroundStyle(
                    .secondary)
                Button("Stop scan") { Task { await app.requestStop() } }.disabled(
                  app.activeJob == nil)
              }.frame(maxWidth: .infinity, minHeight: 180)
            }
            if let error = model.error { Text(error).foregroundStyle(.red).textSelection(.enabled) }
            if !model.data.isNull {
              if model.data["coverage"].string == "partial" { partialNotice }
              let shares = model.shares
              if model.data["traversal_finished"].bool == true {
                SpaceChart(items: model.items, shares: shares, focus: $focus) { share in
                  if let index = share.index {
                    let item = model.items[index]
                    if item["kind"].string == "file", let path = model.path(item) {
                      preview(path)
                    } else {
                      enter(item)
                    }
                  } else {
                    onlyOther = true
                    search = ""
                    reader.scrollTo("contents", anchor: .top)
                  }
                }
              }
              Divider()
              contents(shares).id("contents")
              if !model.data["errors"].array.isEmpty {
                DisclosureGroup("Scan issue details (\(model.data["errors"].array.count) shown)") {
                  Text(model.data["errors"].pretty).font(.caption).textSelection(.enabled)
                }
              }
            }
          } else {
            startView
          }
        }.padding(MacStyle.inset).frame(maxWidth: 1100, alignment: .leading)
      }.onChange(of: model.trail) { _, _ in
        resetFocus()
        reader.scrollTo("top", anchor: .top)
      }.onChange(of: model.data) { _, _ in resetFocus() }
    }
  }
  private func resetFocus() {
    focus = nil
    search = ""
    onlyOther = false
  }
  private var startView: some View {
    VStack(alignment: .leading, spacing: 22) {
      StorageSummary().taskSurface()
      Text("Explore a location").font(.title3.weight(.semibold))
      VStack(spacing: 0) {
        place("Home folder", "house", FileManager.default.homeDirectoryForCurrentUser)
        Divider()
        place(
          "Downloads", "arrow.down.circle",
          FileManager.default.urls(for: .downloadsDirectory, in: .userDomainMask)[0])
        Divider()
        place(
          "Documents", "doc.on.doc",
          FileManager.default.urls(for: .documentDirectory, in: .userDomainMask)[0])
      }.taskSurface()
    }
  }
  private func place(_ name: String, _ symbol: String, _ url: URL) -> some View {
    Button {
      begin(url)
    } label: {
      HStack(spacing: 13) {
        Image(systemName: symbol).foregroundStyle(.blue).frame(width: 22)
        Text(name).font(.body.weight(.medium))
        Spacer()
        Image(systemName: "chevron.right").font(.caption).foregroundStyle(.secondary)
      }.padding(.vertical, 13).contentShape(Rectangle())
    }.buttonStyle(.plain).disabled(model.busy)
  }
  private func begin(_ url: URL) {
    let root = url.resolvingSymlinksInPath()
    Task { await model.scan(root, app: app, newTrail: [root]) }
  }
  private func folderHeader(_ current: URL) -> some View {
    VStack(alignment: .leading, spacing: 10) {
      HStack {
        ScrollView(.horizontal) {
          HStack(spacing: 6) {
            Image(systemName: "folder").foregroundStyle(.secondary)
            ForEach(Array(model.trail.enumerated()), id: \.offset) { index, url in
              if index > 0 {
                Image(systemName: "chevron.right").font(.caption2).foregroundStyle(.secondary)
              }
              let name = url.lastPathComponent.isEmpty ? "/" : url.lastPathComponent
              if index == model.trail.count - 1 {
                Text(name).fontWeight(.semibold)
              } else {
                Button(name) {
                  Task {
                    await model.scan(
                      url, app: app, newTrail: Array(model.trail.prefix(index + 1)))
                  }
                }.buttonStyle(.link).disabled(model.busy)
              }
            }
          }
        }.scrollIndicators(.hidden).help(current.path)
        Spacer(minLength: 8)
        Button("Rescan", systemImage: "arrow.clockwise") {
          Task { await model.scan(current, app: app, newTrail: model.trail) }
        }.disabled(model.busy)
      }
      if !model.data.isNull {
        HStack(alignment: .firstTextBaseline, spacing: 7) {
          Text(spaceBytes(model.data["allocated_bytes"].number)).font(
            .system(size: 24, weight: .semibold)
          ).monospacedDigit()
          Text(model.data["coverage"].string == "partial" ? "on disk in readable files" : "on disk")
            .foregroundStyle(.secondary)
          Spacer()
          Text(
            model.data["total_children"].number == 1
              ? "1 item" : "\(model.data["total_children"].text) items"
          ).foregroundStyle(.secondary)
        }.help("Allocated filesystem blocks, counted once per inode. Reclaimable space can differ.")
        Text(
          "Logical file size: \(spaceBytes(model.data["logical_bytes"].number)) · \(Int(model.data["visited_entries"].number ?? 0).formatted()) entries inspected"
        )
        .font(.caption).foregroundStyle(.secondary)
      }
    }
  }
  private var partialNotice: some View {
    let count = Int(model.data["error_count"].number ?? 0)
    return Label(
      model.data["traversal_finished"].bool == true
        ? "\(count) scan issues. Shares cover readable files only."
        : "Scan stopped early. Folder proportions are unavailable.", systemImage: "info.circle"
    )
    .font(.callout).foregroundStyle(.secondary)
  }
  private func contents(_ shares: [SpaceShare]) -> some View {
    let featured = Set(shares.compactMap(\.index))
    let rows = model.items.enumerated().filter { index, item in
      (!onlyOther || !featured.contains(index))
        && (search.isEmpty || item["name"].text.localizedCaseInsensitiveContains(search))
    }
    return VStack(alignment: .leading, spacing: 8) {
      HStack {
        Text(onlyOther ? "Other items" : "Folder contents").font(.headline)
        if onlyOther { Button("Show all") { onlyOther = false }.buttonStyle(.link) }
        Spacer()
        TextField("Find an item", text: $search).textFieldStyle(.roundedBorder).frame(width: 150)
      }
      if !model.selection.isEmpty {
        VStack(alignment: .leading, spacing: 8) {
          HStack {
            Text("\(model.selection.count) selected").fontWeight(.semibold)
            Spacer()
            Button("Clear") { model.selection = [] }
            Button("Review Selection…") { Task { await review() } }.disabled(
              model.busy || !model.acknowledgeActivity)
          }
          Toggle(
            "I have closed apps using the selected items and reviewed their contents.",
            isOn: $model.acknowledgeActivity
          ).font(.caption)
        }.padding(12).background(MacStyle.surface, in: RoundedRectangle(cornerRadius: 8)).disabled(
          model.busy)
      }
      LazyVStack(spacing: 0) {
        ForEach(rows, id: \.offset) { _, item in
          fileRow(item)
          Divider()
        }
      }
      if rows.isEmpty {
        Text(search.isEmpty ? "No items to show." : "No matching items.").foregroundStyle(
          .secondary
        ).padding(.vertical, 10)
      }
      if (model.data["omitted_children"].number ?? 0) > 0 {
        Text(
          "\(model.data["omitted_children"].text) additional items are included in the measured total but exceed the list limit."
        ).font(.caption).foregroundStyle(.secondary)
      }
    }
  }
  private func fileRow(_ item: JSON) -> some View {
    let path = model.path(item)
    let folder = item["kind"].string == "directory"
    return HStack(spacing: 10) {
      Toggle(
        "Select \(item["name"].text)",
        isOn: Binding(
          get: { path.map(model.selection.contains) ?? false },
          set: { selected in
            guard let path else { return }
            if selected { model.selection.insert(path) } else { model.selection.remove(path) }
          })
      ).labelsHidden().toggleStyle(.checkbox).disabled(
        model.busy || path == nil || !["file", "directory"].contains(item["kind"].text))
      Image(systemName: folder ? "folder.fill" : "doc").foregroundStyle(
        folder ? Color.blue : .secondary
      ).frame(width: 20)
      Button(item["name"].text) { enter(item) }.buttonStyle(.plain).lineLimit(1).truncationMode(
        .middle
      ).help(path ?? item["name"].text).disabled(path == nil || model.busy)
      Spacer()
      Text(sizeLabel(item)).monospacedDigit()
        .foregroundStyle(.secondary)
      if let path {
        if item["kind"].string == "file" {
          Button {
            preview(path)
          } label: {
            Image(systemName: "eye")
          }.buttonStyle(.plain).help("Quick Look").accessibilityLabel("Quick Look")
        }
        Button {
          NSWorkspace.shared.activateFileViewerSelecting([URL(fileURLWithPath: path)])
        } label: {
          Image(systemName: "arrow.up.right.square")
        }.buttonStyle(.plain).help("Reveal in Finder").accessibilityLabel("Reveal in Finder")
      }
    }.padding(.vertical, 8)
  }
  private func sizeLabel(_ item: JSON) -> String {
    let bytes = item["allocated_bytes"].number ?? 0
    if item["coverage"].string == "partial" {
      return bytes == 0 ? "Unmeasured" : "≥ " + spaceBytes(bytes)
    }
    return spaceBytes(bytes)
  }
  private func preview(_ path: String) {
    do { try FilePreview.shared.show(path) } catch { model.error = error.localizedDescription }
  }
  func choose() {
    let panel = NSOpenPanel()
    panel.canChooseDirectories = true
    panel.canChooseFiles = false
    if panel.runModal() == .OK, let url = panel.url { begin(url) }
  }
  func enter(_ item: JSON) {
    guard let path = model.path(item), !model.busy else { return }
    let url = URL(fileURLWithPath: path)
    if item["kind"].string == "directory" {
      Task { await model.scan(url, app: app) }
    } else {
      NSWorkspace.shared.activateFileViewerSelecting([url])
    }
  }
  func review() async {
    guard !model.busy, model.acknowledgeActivity, !model.selection.isEmpty else { return }
    let selectedPaths = model.selection.sorted()
    model.busy = true
    defer { model.busy = false }
    do {
      let response = try await app.client.call(
        "plan.create",
        .object([
          "actions": .array(
            selectedPaths.map {
              .object([
                "action": .string("files.trash"), "target": .string($0),
                "options": .object(["acknowledge_activity_unknown": .bool(true)]),
              ])
            })
        ]))
      guard response.succeeded else {
        throw ClientError.message(response.failureMessage ?? "Selection could not be planned")
      }
      app.review = try FrozenReview(plan: response.data)
    } catch { model.error = error.localizedDescription }
  }
}
