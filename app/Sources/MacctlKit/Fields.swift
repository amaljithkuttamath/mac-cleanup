import Foundation

public struct InputField: Identifiable, Hashable, Sendable {
  public let id: String
  public let schema: JSON
  public let required: Bool
  public var key: String { id.components(separatedBy: ".").last ?? id }
  public var label: String { displayLabel(key) }
  public var type: String {
    schema["type"].string ?? schema["type"].array.compactMap(\.string).first(where: { $0 != "null" }
    ) ?? "json"
  }
  public var choices: [String] { schema["enum"].array.compactMap(\.string) }
  /// Tuning knobs are secondary; scope, safety choices and required inputs stay visible.
  public var isAdvanced: Bool {
    !required
      && [
        "limit", "max_entries", "max_files", "max_images", "max_depth", "max_bytes",
        "budget_ms", "timeout_ms", "cursor", "threshold", "sample_ms",
      ].contains(key)
  }
  public var isPath: Bool {
    [
      "root", "roots", "path", "source", "keeper", "owner_bundle", "destination", "volume", "home",
      "staging_directory",
    ]
    .contains(key)
  }
}
public enum Fields {
  public static func flatten(_ schema: JSON, only: [String]? = nil) -> [InputField] {
    func resolve(_ node: JSON) -> JSON {
      guard let ref = node["$ref"].string, ref.hasPrefix("#/$defs/") else { return node }
      return schema["$defs"][String(ref.dropFirst(8))]
    }
    func walk(_ node: JSON, prefix: String, keys: [String]?) -> [InputField] {
      let node = resolve(node)
      let required = node["required"].array.compactMap(\.string)
      return (keys ?? node["properties"].object.keys.sorted()).flatMap { key -> [InputField] in
        guard let original = node["properties"].object[key] else { return [] }
        let property = resolve(original)
        let id = prefix + key
        if property["type"].string == "object" && !property["properties"].object.isEmpty {
          return walk(property, prefix: id + ".", keys: nil)
        }
        return [InputField(id: id, schema: property, required: required.contains(key))]
      }
    }
    return walk(schema, prefix: "", keys: only)
  }
  public static func initialValues(_ fields: [InputField], overrides: [String: JSON] = [:])
    -> [String: String]
  {
    var result: [String: String] = [:]
    for field in fields {
      let value = overrides[field.id] ?? field.schema["default"]
      if !value.isNull {
        result[field.id] =
          value.array.isEmpty ? value.text : value.array.map(\.text).joined(separator: "\n")
      }
      if field.type == "boolean" { result[field.id] = value.bool == true ? "true" : "false" }
      if field.id == "schedule.enabled" { result[field.id] = "false" }
    }
    return result
  }
  public static func parameters(
    _ fields: [InputField], values: [String: String], base: [String: JSON] = [:]
  ) throws -> JSON {
    var root = JSON.object(base)
    func set(_ object: inout JSON, path: [String], value: JSON) {
      guard let key = path.first else { return }
      var dictionary = object.object
      if path.count == 1 {
        dictionary[key] = value
      } else {
        var child = dictionary[key] ?? .object([:])
        set(&child, path: Array(path.dropFirst()), value: value)
        dictionary[key] = child
      }
      object = .object(dictionary)
    }
    for field in fields {
      let input = values[field.id, default: ""].trimmingCharacters(in: .whitespacesAndNewlines)
      if input.isEmpty {
        if field.required { throw ClientError.message("Enter \(field.label.lowercased()).") }
        continue
      }
      let value: JSON
      switch field.type {
      case "boolean": value = .bool(input == "true")
      case "integer", "number":
        guard let n = Double(input), n.isFinite, field.type != "integer" || n.rounded() == n,
          n >= (field.schema["minimum"].number ?? -Double.greatestFiniteMagnitude),
          n <= (field.schema["maximum"].number ?? Double.greatestFiniteMagnitude)
        else {
          throw ClientError.message("Enter a valid \(field.label.lowercased()).")
        }
        value = .number(n)
      case "array":
        if field.schema["items"]["type"].string == "string" {
          let parts = input.components(separatedBy: .newlines).map {
            $0.trimmingCharacters(in: .whitespaces)
          }.filter { !$0.isEmpty }
          value = .array(parts.map(JSON.string))
        } else {
          value = try JSON.parse(input)
        }
      case "string": value = .string(input)
      default: value = try JSON.parse(input)
      }
      set(&root, path: field.id.components(separatedBy: "."), value: value)
    }
    return root
  }
}
