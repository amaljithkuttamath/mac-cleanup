import Foundation

public enum ImageSelection {
  public static func validate(_ rows: [ResultRow]) throws {
    let groups = Set(rows.compactMap { $0.value["duplicate_group"].string })
    guard groups.count <= 1 else {
      throw ClientError.message(
        "Review one image group at a time so its retained image is protected. Clear the selection and choose images from a single group."
      )
    }
  }
}
