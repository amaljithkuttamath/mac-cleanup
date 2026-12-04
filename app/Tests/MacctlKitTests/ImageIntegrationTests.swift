import CoreGraphics
import ImageIO
import UniformTypeIdentifiers
import XCTest

@testable import MacctlKit

final class ImageIntegrationTests: XCTestCase {
  func testVisionFindsDifferentEncodingsOfTheSameImage() async throws {
    guard let binary = ProcessInfo.processInfo.environment["MACCTL_TEST_ENGINE"] else {
      throw XCTSkip("Set MACCTL_TEST_ENGINE")
    }
    let directory = FileManager.default.temporaryDirectory.appendingPathComponent(
      "macctl-vision-" + UUID().uuidString
    ).resolvingSymlinksInPath()
    try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
    defer { try? FileManager.default.removeItem(at: directory) }
    let context = CGContext(
      data: nil, width: 256, height: 256, bitsPerComponent: 8, bytesPerRow: 1024,
      space: CGColorSpaceCreateDeviceRGB(), bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)!
    context.setFillColor(CGColor(red: 0.1, green: 0.2, blue: 0.6, alpha: 1))
    context.fill(CGRect(x: 0, y: 0, width: 256, height: 256))
    context.setFillColor(CGColor(red: 0.9, green: 0.7, blue: 0.2, alpha: 1))
    context.fillEllipse(in: CGRect(x: 30, y: 50, width: 180, height: 170))
    context.setFillColor(CGColor(red: 1, green: 1, blue: 1, alpha: 1))
    context.fill(CGRect(x: 70, y: 20, width: 30, height: 200))
    let image = context.makeImage()!
    let png = directory.appendingPathComponent("original.png")
    let jpeg = directory.appendingPathComponent("compressed.jpg")
    for (url, type) in [(png, UTType.png.identifier), (jpeg, UTType.jpeg.identifier)] {
      let destination = CGImageDestinationCreateWithURL(url as CFURL, type as CFString, 1, nil)!
      CGImageDestinationAddImage(
        destination, image, [kCGImageDestinationLossyCompressionQuality: 0.8] as CFDictionary)
      XCTAssertTrue(CGImageDestinationFinalize(destination))
    }
    XCTAssertNotEqual(try Data(contentsOf: png), try Data(contentsOf: jpeg))
    context.setFillColor(CGColor(red: 0.8, green: 0.1, blue: 0.1, alpha: 1))
    context.fill(CGRect(x: 0, y: 0, width: 256, height: 256))
    for x in 0..<16 {
      for y in 0..<16 {
        let shade = Double((x * 73 + y * 109 + x * y * 23) % 251) / 250
        context.setFillColor(
          CGColor(red: shade, green: 1 - shade, blue: Double((x + y) % 3) / 2, alpha: 1))
        context.fill(CGRect(x: x * 16, y: y * 16, width: 16, height: 16))
      }
    }
    let other = directory.appendingPathComponent("different.png")
    let output = CGImageDestinationCreateWithURL(
      other as CFURL, UTType.png.identifier as CFString, 1, nil)!
    CGImageDestinationAddImage(output, context.makeImage()!, nil)
    XCTAssertTrue(CGImageDestinationFinalize(output))
    let engine = EngineClient(
      executable: URL(fileURLWithPath: binary),
      stateDirectory: directory.appendingPathComponent("state"))
    let result = try await engine.call(
      "images.similar",
      .object(["roots": .array([.string(directory.path)]), "threshold": .number(0.4)]))
    XCTAssertTrue(result.succeeded, result.failureMessage ?? "")
    XCTAssertEqual(result.data["images_compared"].number, 3, result.data.pretty)
    XCTAssertEqual(result.data["group_count"].number, 1, result.data.pretty)
    XCTAssertEqual(result.data["groups"].array.first?["members"].array.count, 2)
    let plan = try await engine.call(
      "plan.create",
      .object([
        "action": .string("images.trash"), "target": .string(jpeg.path),
        "options": .object(["keeper": .string(png.path)]),
      ]))
    XCTAssertTrue(plan.succeeded, plan.failureMessage ?? "")
    let forbidden = try await engine.call(
      "plan.create",
      .object([
        "actions": .array([
          .object([
            "action": .string("images.trash"), "target": .string(jpeg.path),
            "options": .object(["keeper": .string(png.path)]),
          ]),
          .object(["action": .string("files.trash"), "target": .string(png.path)]),
        ])
      ]))
    XCTAssertFalse(forbidden.succeeded, "A retained image cannot also be removed")
    try Data("changed".utf8).write(to: png)
    let validation = try await engine.call("plan.validate", .object(["id": plan.data["id"]]))
    XCTAssertFalse(validation.succeeded, "Changed keeper invalidates the plan")
    XCTAssertTrue(FileManager.default.fileExists(atPath: jpeg.path))
  }
}
