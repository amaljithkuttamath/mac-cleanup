import Foundation

/// The bundled executable speaks the versioned machine protocol. No shell or PATH lookup.
/// Workers launch the actual CLI, so durable jobs remain inspectable after the UI quits.
public struct EngineClient: Sendable {
  public let executable: URL
  public let stateDirectory: URL
  public var offline: Bool
  public init(executable: URL, stateDirectory: URL, offline: Bool = false) {
    self.executable = executable
    self.stateDirectory = stateDirectory
    self.offline = offline
  }
  public func call(_ method: String, _ params: JSON = .object([:])) async throws -> APIResponse {
    try await withCheckedThrowingContinuation { continuation in
      DispatchQueue.global(qos: .userInitiated).async {
        do { continuation.resume(returning: try self.run(method, params)) } catch {
          continuation.resume(throwing: error)
        }
      }
    }
  }
  private func run(_ method: String, _ params: JSON) throws -> APIResponse {
    guard FileManager.default.isExecutableFile(atPath: executable.path) else {
      throw ClientError.message(
        "The bundled maintenance engine is missing. Rebuild Mac Cleanup.app with scripts/build-app.sh.")
    }
    let requestID = UUID().uuidString
    let request: JSON = .object([
      "api_version": .number(1), "request_id": .string(requestID), "method": .string(method),
      "params": params,
    ])
    let bytes = try JSONEncoder().encode(request)
    guard bytes.count <= 1_048_576 else {
      throw ClientError.message("The selected request is too large. Use a smaller selection.")
    }
    let directory = FileManager.default.temporaryDirectory.appendingPathComponent(
      "macctl-ui-" + UUID().uuidString)
    try FileManager.default.createDirectory(
      at: directory, withIntermediateDirectories: false, attributes: [.posixPermissions: 0o700])
    defer { try? FileManager.default.removeItem(at: directory) }
    let input = directory.appendingPathComponent("request.json")
    try bytes.write(to: input, options: .atomic)
    let output = directory.appendingPathComponent("response.json")
    let diagnostic = directory.appendingPathComponent("stderr.txt")
    FileManager.default.createFile(
      atPath: output.path, contents: nil, attributes: [.posixPermissions: 0o600])
    FileManager.default.createFile(
      atPath: diagnostic.path, contents: nil, attributes: [.posixPermissions: 0o600])
    let out = try FileHandle(forWritingTo: output)
    let err = try FileHandle(forWritingTo: diagnostic)
    defer {
      try? out.close()
      try? err.close()
    }
    let process = Process()
    process.executableURL = executable
    process.arguments =
      ["--format", "json", "--no-input", "--state-dir", stateDirectory.path]
      + (offline ? ["--offline"] : []) + ["call", "--request", input.path]
    process.standardInput = FileHandle.nullDevice
    process.standardOutput = out
    process.standardError = err
    try process.run()
    process.waitUntilExit()
    let size =
      (try FileManager.default.attributesOfItem(atPath: output.path)[.size] as? NSNumber)?.intValue
      ?? 0
    guard size <= 64 * 1024 * 1024 else {
      throw ClientError.message(
        "The engine returned too much data. Narrow the scope or reduce the result limit.")
    }
    let data = try Data(contentsOf: output)
    guard let response = try? JSONDecoder().decode(APIResponse.self, from: data) else {
      throw ClientError.message(
        "The engine did not return a valid response (exit \(process.terminationStatus)). No successful outcome has been assumed. Inspect Activity before retrying a change."
      )
    }
    guard response.api_version == 1, response.request_id == requestID else {
      throw ClientError.message("The engine response did not match this request.")
    }
    return response
  }
}
