import Foundation

public struct FrozenReview: Identifiable, Sendable {
  public let id: String
  public let digest: String
  public let plan: JSON
  public let idempotencyKey: String
  public let irreversible: Bool
  public init(plan: JSON) throws {
    guard let id = plan["id"].string, let digest = plan["digest"].string,
      !id.isEmpty, digest.hasPrefix("sha256:"), !plan["actions"].array.isEmpty
    else {
      throw ClientError.message(
        "The engine did not return an executable plan. No changes were made.")
    }
    self.id = id
    self.digest = digest
    self.plan = plan
    self.idempotencyKey = "macctl-ui-" + UUID().uuidString
    self.irreversible = plan["actions"].array.contains { $0["irreversible"].bool == true }
  }
  public func applyParameters(acceptedIrreversible: Bool) throws -> JSON {
    guard !irreversible || acceptedIrreversible else {
      throw ClientError.message("Permanent changes need explicit confirmation.")
    }
    return .object([
      "plan_id": .string(id), "accept_digest": .string(digest),
      "idempotency_key": .string(idempotencyKey), "allow_irreversible": .bool(acceptedIrreversible),
    ])
  }
}

/// Pins the exact authority shown in the confirmation. A policy edit after review
/// is rejected by the engine rather than silently running a newer version.
public struct FrozenPolicy: Sendable {
  public let authority: JSON
  public let parameters: JSON
  public init(record: JSON, requested: JSON) throws {
    guard let id = record["id"].string, id == requested["id"].string,
      let version = record["version"].number, version >= 1,
      !record["policy"].object.isEmpty
    else {
      throw ClientError.message(
        "The saved policy could not be verified. Inspect it again before running.")
    }
    if let requestedVersion = requested["version"].number, requestedVersion != version {
      throw ClientError.message(
        "This policy has changed. Inspect its latest version and review its scope again.")
    }
    authority = record["policy"]
    parameters = .object(["id": .string(id), "version": .number(version)])
  }
}
