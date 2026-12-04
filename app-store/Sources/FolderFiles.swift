import Darwin
import Foundation

private func canonicalURL(_ url: URL) throws -> URL {
    guard let path = realpath(url.path, nil) else { throw POSIXError(POSIXErrorCode(rawValue: errno) ?? .EIO) }
    defer { free(path) }
    return URL(fileURLWithFileSystemRepresentation: path, isDirectory: false, relativeTo: nil)
}

struct FolderFile: Identifiable, Sendable {
    let url: URL
    let relativePath: String
    let bytes: Int64
    let device: dev_t
    let inode: ino_t
    let changed: timespec
    var id: URL { url }

    init?(_ url: URL, root: URL) throws {
        var info = stat()
        guard lstat(url.path, &info) == 0 else { throw POSIXError(POSIXErrorCode(rawValue: errno) ?? .EIO) }
        guard info.st_mode & S_IFMT == S_IFREG else { return nil }
        self.url = url
        relativePath = url.pathComponents.dropFirst(root.pathComponents.count).joined(separator: "/")
        bytes = info.st_size
        device = info.st_dev
        inode = info.st_ino
        changed = info.st_ctimespec
    }

    func validate(in folder: URL) throws {
        let root = try canonicalURL(folder)
        let resolved = try canonicalURL(url)
        guard resolved.path == url.path,
              resolved.pathComponents.count > root.pathComponents.count,
              resolved.pathComponents.starts(with: root.pathComponents),
              let current = try FolderFile(resolved, root: root),
              device == current.device, inode == current.inode, bytes == current.bytes,
              changed.tv_sec == current.changed.tv_sec, changed.tv_nsec == current.changed.tv_nsec else {
            throw CocoaError(.fileReadCorruptFile, userInfo: [NSLocalizedDescriptionKey: "The file changed after scanning. Scan again to review it."])
        }
    }

    @discardableResult func moveToTrash(in root: URL) throws -> URL? {
        var coordinationError: NSError?
        var result: Result<URL?, Error>?
        NSFileCoordinator().coordinate(writingItemAt: url, options: .forDeleting, error: &coordinationError) { target in
            result = Result {
                guard target.standardizedFileURL == url.standardizedFileURL else { throw CocoaError(.fileNoSuchFile) }
                try validate(in: root)
                var moved: NSURL?
                try FileManager.default.trashItem(at: target, resultingItemURL: &moved)
                return moved as URL?
            }
        }
        if let coordinationError { throw coordinationError }
        guard let result else { throw CocoaError(.fileWriteUnknown) }
        return try result.get()
    }
}

struct FolderReport: Sendable {
    static let rowLimit = 500
    var files = [FolderFile]()
    var inspected = 0
    var unreadable = 0

    static func scan(_ folder: URL) throws -> FolderReport {
        let root = try canonicalURL(folder)
        var report = FolderReport()
        let keys: [URLResourceKey] = [.isSymbolicLinkKey, .isPackageKey, .isDirectoryKey]
        guard let entries = FileManager.default.enumerator(at: root, includingPropertiesForKeys: keys,
            options: [.skipsHiddenFiles, .skipsPackageDescendants], errorHandler: { _, _ in
                report.unreadable += 1
                return true
            }) else { throw CocoaError(.fileReadNoPermission) }
        // Keep only the largest rows in memory even when scanning a large shared folder.
        func trim() {
            report.files.sort { $0.bytes == $1.bytes ? $0.relativePath < $1.relativePath : $0.bytes > $1.bytes }
            if report.files.count > rowLimit { report.files.removeLast(report.files.count - rowLimit) }
        }
        while let url = entries.nextObject() as? URL {
            try Task.checkCancellation()
            do {
                let values = try url.resourceValues(forKeys: Set(keys))
                if values.isSymbolicLink == true || values.isPackage == true {
                    entries.skipDescendants()
                    continue
                }
                if values.isDirectory == true { continue }
                if let file = try FolderFile(url, root: root) {
                    report.inspected += 1
                    report.files.append(file)
                    if report.files.count == 2 * rowLimit { trim() }
                }
            } catch { report.unreadable += 1 }
        }
        try Task.checkCancellation()
        trim()
        return report
    }
}
