import AppKit
import SwiftUI

@MainActor final class FolderCleanup: ObservableObject {
    @Published private(set) var folder: URL?
    @Published private(set) var report: FolderReport?
    @Published var selection = Set<URL>()
    @Published var notice: String?
    @Published private(set) var scanning = false
    @Published private(set) var moving = false
    private var task: Task<FolderReport, Error>?
    private var grant: URL?

    var selected: [FolderFile] { report?.files.filter { selection.contains($0.url) } ?? [] }

    func choose() {
        guard !moving, !scanning else { return }
        let panel = NSOpenPanel()
        panel.canChooseFiles = false
        panel.canChooseDirectories = true
        panel.prompt = "Scan Folder"
        guard panel.runModal() == .OK, let url = panel.url else { return }
        grant?.stopAccessingSecurityScopedResource()
        grant = url.startAccessingSecurityScopedResource() ? url : nil
        folder = url.resolvingSymlinksInPath().standardizedFileURL
        notice = nil
        scan()
    }

    func scan() {
        guard let folder, !moving, !scanning else { return }
        scanning = true
        selection.removeAll()
        report = nil
        let worker = Task.detached(priority: .userInitiated) { try FolderReport.scan(folder) }
        task = worker
        Task {
            defer { scanning = false; task = nil }
            do { report = try await worker.value }
            catch is CancellationError { notice = "Scan stopped." }
            catch { notice = error.localizedDescription }
        }
    }

    func cancel() { task?.cancel() }

    func clean(_ reviewed: [FolderFile]) {
        guard let folder, !moving, !scanning, !reviewed.isEmpty else { return }
        moving = true
        Task {
            let errors = await Task.detached(priority: .userInitiated) {
                var failures = [String]()
                for file in reviewed {
                    do { try file.moveToTrash(in: folder) }
                    catch { failures.append("\(file.relativePath): \(error.localizedDescription)") }
                }
                return failures
            }.value
            let count = reviewed.count - errors.count
            notice = "\(count) \(count == 1 ? "file" : "files") moved to Trash."
            if let first = errors.first { notice = "\(notice ?? "") \(errors.count) skipped. \(first)" }
            moving = false
            scan()
        }
    }
}

@MainActor final class StoreAppDelegate: NSObject, NSApplicationDelegate {
    func applicationShouldTerminateAfterLastWindowClosed(_ sender: NSApplication) -> Bool {
        UserDefaults.standard.object(forKey: "showStatusItem") as? Bool == false
    }
}

@main struct StoreApp: App {
    @NSApplicationDelegateAdaptor(StoreAppDelegate.self) private var delegate
    @StateObject private var model = FolderCleanup()
    @AppStorage("showStatusItem") private var showStatusItem = true
    var body: some Scene {
        Window("Mac Cleanup", id: "main") {
            FolderView(model: model).frame(minWidth: 620, minHeight: 460)
        }.defaultSize(width: 800, height: 580)
        MenuBarExtra(isInserted: $showStatusItem) {
            DiskMenu(model: model)
        } label: {
            Image(systemName: "internaldrive").accessibilityLabel("Mac Cleanup")
        }.menuBarExtraStyle(.window)
        Settings {
            Form {
                Toggle("Show Mac Cleanup in the menu bar", isOn: $showStatusItem)
                Section("Privacy") {
                    Text("The App Store edition inspects files in the folder you choose. Names, sizes, and selections stay on your Mac. The app has no accounts, analytics, advertising, or network connection. Your menu bar preference is stored locally.")
                        .font(.callout).textSelection(.enabled)
                }
            }
                .padding(24).frame(width: 390)
        }
    }
}

private struct DiskMenu: View {
    @ObservedObject var model: FolderCleanup
    @Environment(\.openWindow) var openWindow
    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Label("Available storage", systemImage: "internaldrive").font(.headline)
            TimelineView(.periodic(from: .now, by: 15)) { _ in
                let url = model.folder ?? FileManager.default.homeDirectoryForCurrentUser
                let free = try? url.resourceValues(forKeys: [.volumeAvailableCapacityKey]).volumeAvailableCapacity
                Text(free.map { ByteCountFormatter.string(fromByteCount: Int64($0), countStyle: .file) } ?? "Unavailable")
                    .font(.title).monospacedDigit()
            }
            Divider()
            Button("Open Mac Cleanup") {
                openWindow(id: "main")
                NSApp.activate(ignoringOtherApps: true)
            }
            Button("Quit Mac Cleanup") { NSApp.terminate(nil) }
        }.padding(16).frame(width: 220, alignment: .leading)
    }
}

private struct FolderView: View {
    @ObservedObject var model: FolderCleanup
    @State private var reviewing = false
    @State private var reviewed = [FolderFile]()
    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            if let folder = model.folder {
                HStack {
                    Label(folder.lastPathComponent, systemImage: "folder").font(.title2.bold())
                    Spacer()
                    Button("Choose Folder…", action: model.choose).disabled(model.scanning || model.moving)
                }
                if let notice = model.notice { Text(notice).font(.callout).textSelection(.enabled) }
                if model.scanning {
                    Spacer()
                    HStack { Spacer(); ProgressView("Finding the largest files…"); Spacer() }
                    HStack { Spacer(); Button("Stop Scan", action: model.cancel); Spacer() }
                    Spacer()
                } else if let report = model.report {
                    Text("Largest files · Showing \(report.files.count) of \(report.inspected)")
                        .font(.headline).foregroundStyle(.secondary)
                    if report.unreadable > 0 { Text("\(report.unreadable) items couldn’t be read.").font(.caption) }
                    Table(report.files, selection: $model.selection) {
                        TableColumn("File") { file in
                            VStack(alignment: .leading) {
                                Text(file.url.lastPathComponent).lineLimit(1)
                                if file.relativePath != file.url.lastPathComponent {
                                    Text(file.relativePath).font(.caption).foregroundStyle(.secondary).lineLimit(1).truncationMode(.middle)
                                }
                            }.help(file.relativePath)
                        }
                        TableColumn("File size") { file in
                            HStack(spacing: 10) {
                                let largest = max(1, report.files.first?.bytes ?? 1)
                                GeometryReader { proxy in
                                    Capsule().fill(.quaternary)
                                        .overlay(alignment: .leading) {
                                            Capsule().fill(.teal).frame(width: proxy.size.width * Double(file.bytes) / Double(largest))
                                        }
                                }.frame(width: 76, height: 5).accessibilityHidden(true)
                                Spacer()
                                Text(file.bytes.formatted(.byteCount(style: .file))).monospacedDigit()
                            }
                        }.width(170)
                    }.disabled(model.moving)
                    HStack {
                        Button("Rescan") { model.notice = nil; model.scan() }.disabled(model.moving)
                        Spacer()
                        if !model.selection.isEmpty {
                            let bytes = model.selected.reduce(Int64(0)) { total, file in
                                let sum = total.addingReportingOverflow(file.bytes)
                                return sum.overflow ? Int64.max : sum.partialValue
                            }
                            Text("\(model.selection.count) selected · \(bytes.formatted(.byteCount(style: .file)))")
                                .font(.callout).foregroundStyle(.secondary)
                        }
                        Button(model.moving ? "Moving to Trash…" : "Review Selection…") {
                            reviewed = model.selected
                            reviewing = true
                        }.buttonStyle(.borderedProminent).disabled(model.selection.isEmpty || model.moving)
                    }
                } else { Button("Scan Again", action: model.scan); Spacer() }
            } else {
                ContentUnavailableView {
                    Label("Find space in a folder", systemImage: "folder.badge.magnifyingglass")
                } description: {
                    Text("See the largest files and choose what to move to Trash. Hidden files and app packages are skipped.")
                } actions: {
                    Button("Choose Folder…", action: model.choose).buttonStyle(.borderedProminent).controlSize(.large)
                }
            }
        }.padding(22)
        .sheet(isPresented: $reviewing) {
            VStack(alignment: .leading, spacing: 14) {
                Text("Move \(reviewed.count) selected \(reviewed.count == 1 ? "file" : "files") to Trash?").font(.title2.bold())
                Text("Space is released when you empty Trash in Finder. Until then, you can put files back from Trash.")
                List(reviewed) { file in Text(file.relativePath).lineLimit(2) }
                HStack {
                    Spacer()
                    Button("Cancel") { reviewing = false }.keyboardShortcut(.cancelAction)
                    Button("Move to Trash") { reviewing = false; model.clean(reviewed) }.buttonStyle(.borderedProminent)
                }
            }.padding(20).frame(width: 480, height: 320)
        }
    }
}
