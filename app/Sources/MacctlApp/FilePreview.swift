import AppKit
import Darwin
@preconcurrency import QuickLookUI

@MainActor final class FilePreview: NSObject, @preconcurrency QLPreviewPanelDataSource {
  static let shared = FilePreview()
  private var url: URL?
  func show(_ path: String) throws {
    var info = stat()
    guard lstat(path, &info) == 0, (info.st_mode & S_IFMT) == S_IFREG,
      (info.st_flags & UInt32(SF_DATALESS)) == 0, info.st_size <= 64 * 1024 * 1024
    else {
      throw NSError(
        domain: "macctl", code: 1,
        userInfo: [
          NSLocalizedDescriptionKey:
            "Preview requires a local regular file no larger than 64 MiB. Cloud placeholders are not downloaded."
        ])
    }
    url = URL(fileURLWithPath: path)
    guard let panel = QLPreviewPanel.shared() else { return }
    panel.dataSource = self
    panel.reloadData()
    panel.makeKeyAndOrderFront(nil)
  }
  func numberOfPreviewItems(in panel: QLPreviewPanel!) -> Int { url == nil ? 0 : 1 }
  func previewPanel(_ panel: QLPreviewPanel!, previewItemAt index: Int) -> QLPreviewItem! {
    url as NSURL?
  }
}
