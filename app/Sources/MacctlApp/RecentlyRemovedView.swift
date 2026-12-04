import MacctlKit
import SwiftUI

struct RecentlyRemovedView: View {
  @EnvironmentObject private var app: AppModel
  @State private var entries: [JSON] = []
  @State private var selected = Set<String>()
  @State private var cursor: String?
  @State private var busy = false
  @State private var error: String?

  var body: some View {
    VStack(spacing: 0) {
      if let outcome = app.cleanupOutcome {
        Text(outcome).font(.callout).padding().frame(maxWidth: .infinity, alignment: .leading)
        Divider()
      }
      if let error {
        Text(error).foregroundStyle(.secondary).textSelection(.enabled).padding()
      }
      List(selection: $selected) {
        ForEach(entries, id: \.self) { entry in
          let path = entry["source"]["display"].text
          HStack {
            VStack(alignment: .leading) {
              Text(URL(fileURLWithPath: path).lastPathComponent)
              Text(path).font(.caption).foregroundStyle(.secondary).lineLimit(1).truncationMode(.middle)
            }
            Spacer()
            Text(spaceBytes(entry["logical_bytes"].number)).monospacedDigit()
          }.padding(.vertical, 3).tag(entry["id"].text)
        }
      }.overlay {
        if busy && entries.isEmpty { ProgressView() }
        else if entries.isEmpty && error == nil {
          ContentUnavailableView("No recently removed files", systemImage: "trash",
                                 description: Text("Files you clean with Mac Cleanup can be restored or deleted here."))
        }
      }
      Divider()
      HStack {
        Button("Refresh", systemImage: "arrow.clockwise") { Task { await load(reset: true) } }
        if cursor != nil { Button("Load More") { Task { await load(reset: false) } } }
        Spacer()
        Button("Restore…") { Task { await review("trash.restore-plan") } }.disabled(selected.isEmpty)
        Button("Delete Permanently…", role: .destructive) {
          Task { await review("trash.purge-plan") }
        }.disabled(selected.isEmpty)
      }.padding().disabled(busy || app.applying || app.activeJob != nil)
    }.task { await load(reset: true) }
  }

  private func load(reset: Bool) async {
    guard !busy else { return }
    busy = true
    defer { busy = false }
    error = nil
    do {
      var args: [String: JSON] = ["limit": .number(20), "compact": .bool(true)]
      if !reset, let cursor { args["cursor"] = .string(cursor) }
      let response = try await app.client.call("trash.list", .object(args))
      guard response.succeeded else { throw ClientError.message(response.failureMessage ?? "Could not load files.") }
      let available = response.data["items"].array.filter { $0["status"].string == "available" }
      if reset { entries = available; selected.removeAll() } else { entries += available }
      cursor = response.data["next_cursor"].string
    } catch { self.error = error.localizedDescription }
  }

  private func review(_ method: String) async {
    guard !busy, !selected.isEmpty else { return }
    busy = true
    defer { busy = false }
    do {
      let response = try await app.client.call(method, .object(["ids": .array(selected.sorted().map(JSON.string))]))
      guard response.succeeded else { throw ClientError.message(response.failureMessage ?? "Could not review these files.") }
      app.review = try FrozenReview(plan: response.data)
    } catch { self.error = error.localizedDescription }
  }
}
