import Foundation

public struct SpaceTile: Identifiable {
  public let id: Int
  public let x: Double, y: Double, width: Double, height: Double
}
public enum SpaceMap {
  /// Balanced binary partition. Zero/invalid weights receive no misleading area.
  public static func layout(_ weights: [Double], width: Double, height: Double) -> [SpaceTile] {
    guard width > 0, height > 0, width.isFinite, height.isFinite else { return [] }
    let indices = weights.indices.filter { weights[$0].isFinite && weights[$0] > 0 }
    func split(_ ids: [Int], _ x: Double, _ y: Double, _ w: Double, _ h: Double) -> [SpaceTile] {
      guard let first = ids.first else { return [] }
      if ids.count == 1 { return [SpaceTile(id: first, x: x, y: y, width: w, height: h)] }
      let total = ids.reduce(0.0) { $0 + weights[$1] }
      guard total.isFinite, total > 0 else { return [] }
      var sum = weights[first]
      var boundary = 1
      while boundary < ids.count - 1
        && abs(sum + weights[ids[boundary]] - total / 2) < abs(sum - total / 2)
      {
        sum += weights[ids[boundary]]
        boundary += 1
      }
      let ratio = sum / total
      let a = Array(ids.prefix(boundary))
      let b = Array(ids.dropFirst(boundary))
      if w >= h {
        return split(a, x, y, w * ratio, h) + split(b, x + w * ratio, y, w * (1 - ratio), h)
      }
      return split(a, x, y, w, h * ratio) + split(b, x, y + h * ratio, w, h * (1 - ratio))
    }
    return split(indices, 0, 0, width, height)
  }
}

/// Indices refer to the original rows. A nil index collects smaller and omitted entries.
public struct SpaceShare: Identifiable {
  public let index: Int?
  public let bytes: Double
  public var id: Int { index ?? -1 }

  public static func breakdown(_ weights: [Double], omittedBytes: Double) -> [SpaceShare] {
    let measured = weights.indices.filter { weights[$0].isFinite && weights[$0] > 0 }
      .sorted { weights[$0] == weights[$1] ? $0 < $1 : weights[$0] > weights[$1] }
    let omitted = omittedBytes.isFinite ? max(0, omittedBytes) : 0
    let total = measured.reduce(omitted) { $0 + weights[$1] }
    guard total.isFinite, total > 0 else { return [] }
    var shares: [SpaceShare] = []
    var remainder = omitted
    for index in measured {
      if shares.count < 7 && (shares.isEmpty || weights[index] / total >= 0.03) {
        shares.append(SpaceShare(index: index, bytes: weights[index]))
      } else {
        remainder += weights[index]
      }
    }
    if remainder > 0 { shares.append(SpaceShare(index: nil, bytes: remainder)) }
    return shares
  }
}
