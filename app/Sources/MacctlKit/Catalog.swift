import Foundation

public struct ToolOperation: Identifiable, Hashable, Sendable {
  public let id: String
  public let title: String
  public let fields: [String]
  public let defaults: [String: JSON]
  public let confirmation: String?
  public init(
    _ id: String, _ title: String, _ fields: [String] = [], defaults: [String: JSON] = [:],
    confirmation: String? = nil
  ) {
    self.id = id
    self.title = title
    self.fields = fields
    self.defaults = defaults
    self.confirmation = confirmation
  }
  public var createsPlan: Bool { id.hasSuffix("-plan") || id == "plan.create" }
  public var background: Bool {
    [
      "care.inspect", "scan", "storage.usage", "duplicates.scan", "security.scan",
      "diagnostics.collect",
      "updates.check", "performance.sample", "policies.run",
    ].contains(id)
  }
}
public struct Tool: Identifiable, Hashable, Sendable {
  public let id: String, title: String, subtitle: String, symbol: String, group: String
  public let operations: [ToolOperation]
  public let actions: [String]
  public let filter: String?
  public init(
    _ id: String, _ title: String, _ subtitle: String, _ symbol: String, _ group: String,
    _ operations: [ToolOperation], actions: [String] = [], filter: String? = nil
  ) {
    self.id = id
    self.title = title
    self.subtitle = subtitle
    self.symbol = symbol
    self.group = group
    self.operations = operations
    self.actions = actions
    self.filter = filter
  }
}
public enum Catalog {
  public static let groups = [
    "Cleanup", "Storage", "Applications", "Performance & privacy", "Recovery & automation",
    "Access & diagnostics",
  ]
  public static let groupSymbols = [
    "sparkles", "internaldrive", "square.grid.2x2", "waveform.path.ecg", "clock.arrow.circlepath",
    "slider.horizontal.3",
  ]
  public static let tools: [Tool] = [
    Tool(
      "disk-health", "Disk health", "Inspect device-reported SMART status and physical disks.",
      "internaldrive", groups[1],
      [
        .init(
          "disk.health", "Inspect disk health", ["path", "limit"], defaults: ["limit": .number(16)])
      ]),
    Tool(
      "integrations", "Integration setup",
      "Check scanner dependencies and save public app registration details.",
      "puzzlepiece.extension", groups[5],
      [
        .init("integrations.status", "Check setup"),
        .init(
          "integrations.configure", "Save public app registration",
          ["provider", "public_client_id", "redirect_uri"]),
      ]),
    Tool(
      "screen-cleaning", "Screen cleaning", "A dark display and protected input while you clean.",
      "display", groups[3], []),
    Tool(
      "browser-care", "Browser resources", "See browser processes and review resource use.",
      "globe", groups[3], [.init("browser.resources", "Inspect browsers", ["limit"])],
      actions: ["processes.terminate"]),
    Tool(
      "similar-images", "Similar images",
      "Compare local images visually. Keep the version you prefer.", "photo.on.rectangle",
      groups[1],
      [
        .init(
          "images.similar", "Compare images", ["roots", "max_images", "max_entries", "threshold"])
      ], actions: ["images.trash"]),
    Tool(
      "care", "Guided care", "Check cleanup, performance, security settings and updates together.",
      "checkmark.shield", groups[0],
      [.init("care.inspect", "Run guided check", ["modules", "roots", "budget_ms", "max_entries"])]),
    Tool(
      "ai", "AI models & caches", "Review local models separately from disposable caches.", "brain",
      groups[0],
      [
        .init(
          "cleanup.specialized", "Inspect AI data", defaults: ["sections": .array([.string("ai")])])
      ], actions: ["files.trash"]),
    Tool(
      "mail", "Mail downloads", "Review downloaded attachment copies, preserving messages.",
      "envelope", groups[0],
      [
        .init(
          "cleanup.specialized", "Inspect attachment downloads",
          defaults: ["sections": .array([.string("mail")])])
      ], actions: ["files.trash"]),
    Tool(
      "backups", "Device backups", "Inspect local iOS backups before choosing what to keep.",
      "iphone", groups[0],
      [
        .init(
          "cleanup.specialized", "Inspect backups",
          defaults: ["sections": .array([.string("backups")])])
      ], actions: ["files.trash"]),
    Tool(
      "projects", "Project artifacts",
      "Find dependency folders and build outputs in chosen projects.", "hammer", groups[0],
      [.init("developer.projects", "Find project artifacts", ["roots", "max_entries", "limit"])],
      actions: ["files.trash"]),
    Tool(
      "toolchain", "More developer caches", "Homebrew, Go, Swift, Gradle, IDEs and package stores.",
      "terminal", groups[0],
      [
        .init(
          "cleanup.specialized", "Inspect developer locations",
          defaults: ["sections": .array([.string("developer")])])
      ], actions: ["files.trash"]),
    Tool(
      "orphans", "Possible app leftovers", "Review unmatched app data; ownership is not assumed.",
      "square.dashed", groups[2],
      [.init("apps.orphans", "Find possible leftovers", ["roots", "limit", "max_entries"])],
      actions: ["files.trash"]),
    Tool(
      "volume-trash", "All volume Trash", "Review accessible Trash on this Mac and mounted drives.",
      "trash", groups[4], [.init("trash.volumes", "Inspect Trash bins", ["limit"])],
      actions: ["trash.purge"]),
    Tool(
      "monitors", "Live monitors", "CPU, memory, battery, network and connected devices.",
      "waveform.path.ecg", groups[3],
      [.init("performance.monitors", "Sample monitors", ["interval_ms", "include_details"])]),
    Tool(
      "cleanup", "Cleanup", "Scan caches, logs, Mail downloads, backups and Trash.", "sparkles", groups[0],
      [.init("cleanup.inspect", "Scan for cleanup")], actions: ["cleanup.trash", "cleanup.purge"]),
    Tool(
      "developer", "Developer caches", "Rebuildable data from your development tools.", "terminal",
      groups[0],
      [
        .init("developer.inventory", "Inspect developer data"),
        .init(
          "scan", "Scan developer caches", ["budget_ms", "max_entries"],
          defaults: ["modules": .array([.string("developer")])]),
      ], actions: ["developer.clean"]),
    Tool(
      "xcode", "Xcode build data", "Inspect DerivedData and active writers.", "hammer", groups[0],
      [.init("developer.inventory", "Inspect Xcode")], actions: ["developer.clean"], filter: "xcode"
    ),
    Tool(
      "archives", "Archives & simulators", "Keep builds and user data distinct.", "archivebox",
      groups[0], [.init("developer.inventory", "Inspect archives & simulators")],
      actions: ["files.trash"], filter: "archives|devices"),
    Tool(
      "containers", "Containers", "Images and containers, with provider limits.", "shippingbox",
      groups[0], [.init("developer.inventory", "Inspect containers")], filter: "containers"),
    Tool(
      "storage", "Disk usage", "See where your space goes.", "internaldrive", groups[1],
      [
        .init(
          "scan", "Inspect a folder", ["root", "budget_ms", "max_entries"],
          defaults: ["modules": .array([.string("storage")])]),
        .init("storage.volumes", "Inspect volumes"),
      ], actions: ["files.trash"]),
    Tool(
      "large", "Large & old files", "Find files worth taking another look at.",
      "doc.text.magnifyingglass", groups[1],
      [
        .init(
          "storage.large", "Find large files", ["roots", "min_bytes", "limit"],
          defaults: ["min_bytes": .number(100_000_000)]),
        .init("storage.old", "Find older files", ["roots", "older_than_days", "limit"]),
      ], actions: ["files.trash"]),
    Tool(
      "duplicates", "Duplicates", "Compare exact copies. Keep the one you want.",
      "square.on.square", groups[1],
      [
        .init(
          "duplicates.scan", "Compare a folder", ["roots", "max_bytes", "max_entries", "limit"]),
        .init("duplicates.groups", "Open saved comparison", ["id"]),
      ], actions: ["duplicates.trash"]),
    Tool(
      "cloud", "Cloud downloads", "Review local copies of supported iCloud files.", "icloud",
      groups[1], [.init("storage.cloud", "Inspect local downloads", ["path", "limit"])],
      actions: ["cloud.evict"]),
    Tool(
      "snapshots", "APFS snapshots", "Inspect snapshots and protection status.",
      "square.3.layers.3d", groups[1],
      [.init("storage.snapshots", "Inspect snapshots", ["volume", "limit"])],
      actions: ["snapshots.delete"]),
    Tool(
      "apps", "Installed apps", "See what’s installed. Remove only what you choose.",
      "square.grid.2x2", groups[2],
      [
        .init("apps.list", "Find applications", ["limit"]),
        .init("apps.inspect", "Inspect an app", ["path"]),
      ], actions: ["apps.uninstall"]),
    Tool(
      "reset", "Reset an app", "Review cache, preferences, and app data.", "arrow.counterclockwise",
      groups[2],
      [
        .init("apps.list", "Find applications", ["limit"]),
        .init("apps.inspect", "Inspect components", ["path"]),
      ], actions: ["apps.reset"]),
    Tool(
      "leftovers", "App leftovers", "Inspect associations before removing data.",
      "shippingbox.and.arrow.backward", groups[2],
      [.init("apps.leftovers", "Inspect app associations", ["id"])],
      actions: ["apps.remove-leftovers"]),
    Tool(
      "updates", "App updates",
      "Check app feeds, download a verified update, then review installation.",
      "arrow.down.app", groups[2],
      [
        .init("updates.available", "Check an app’s update feed", ["path", "online"]),
        .init(
          "updates.stage", "Download and verify update", ["path", "staging_directory", "online"],
          confirmation:
            "Contact this app’s update server and download a supported ZIP into the staging folder. Installation requires a separate review."
        ),
        .init("updates.check", "Check cached package updates"),
        .init("apps.list", "Find installed apps", ["limit"]),
      ], actions: ["apps.update"]),
    Tool(
      "startup", "Startup items", "Manage supported user LaunchAgents.", "power", groups[2],
      [
        .init("startup.list", "Inspect startup items"),
        .init("startup.inventory", "Modern background items (requires administrator session)"),
        .init("startup.inspect", "Inspect an item", ["path"]),
      ], actions: ["startup.enable", "startup.disable", "startup.remove"]),
    Tool(
      "processes", "Processes", "Understand resource use and quit deliberately.",
      "waveform.path.ecg", groups[3],
      [
        .init("processes.list", "Inspect processes", ["limit"]),
        .init("performance.sample", "Sample performance"),
        .init("processes.inspect", "Inspect a process", ["pid"]),
      ], actions: ["processes.terminate"]),
    Tool(
      "maintenance", "Maintenance", "Supported system maintenance, with review.",
      "wrench.and.screwdriver", groups[3],
      [
        .init("maintenance.tasks", "Available tasks"),
        .init("maintenance.checks", "Inspect maintenance"),
      ], actions: ["maintenance.run"]),
    Tool(
      "privacy", "Browser privacy",
      "Inspect local browser data. Date ranges count visits; clearing supports whole stores only.",
      "hand.raised", groups[3],
      [
        .init(
          "privacy.inventory", "Inspect browser data",
          [
            "browser", "profile", "data_type", "time_range", "start_unix_ms", "end_unix_ms",
            "max_bytes",
          ])
      ],
      actions: ["privacy.clear"]),
    Tool(
      "protection", "System protection", "See the security settings your Mac reports.",
      "checkmark.shield", groups[3],
      [
        .init("security.posture", "Check system protection"),
        .init("system.health", "Inspect system observations"),
      ]),
    Tool(
      "malware", "Malware scan", "Scan a chosen folder with installed ClamAV.", "viewfinder",
      groups[3],
      [
        .init("security.scan", "Scan a folder", ["roots", "max_entries", "max_bytes"]),
        .init("security.findings", "Open saved findings", ["id"]),
        .init("security.definitions", "Check scanner and definitions"),
      ], actions: ["security.quarantine"]),
    Tool(
      "activity", "Activity & recovery", "Every change, its receipt, and recovery options.",
      "clock.arrow.circlepath", groups[4],
      [
        .init("operations.list", "Recent operations", ["limit"]),
        .init("operations.inspect", "Inspect operation", ["id"]),
        .init("operations.undo-plan", "Review restore", ["id"]),
        .init("operations.retry-plan", "Review unfinished items", ["id"]),
        .init(
          "operations.reconcile", "Reconcile operation", ["id"],
          confirmation: "Recheck receipts and update this operation’s recovery state."),
      ]),
    Tool(
      "trash", "Trash & restore", "Review selected restores or permanent removal.", "trash",
      groups[4],
      [
        .init("trash.list", "Inspect Trash", ["limit"]),
        .init("trash.inspect", "Inspect item", ["id"]),
        .init("trash.restore-plan", "Review restore", ["ids"]),
        .init("trash.purge-plan", "Review permanent deletion", ["ids"]),
      ]),
    Tool(
      "policies", "Cleanup policies", "Give automation specific, bounded authority.",
      "slider.horizontal.3", groups[4],
      [
        .init("policies.list", "Saved policies"),
        .init("policies.inspect", "Inspect policy", ["id"]),
        .init(
          "policies.create", "Create policy", ["policy"],
          confirmation:
            "Save these exact limits as cleanup authority. Saving alone does not run cleanup."),
        .init(
          "policies.update", "Update policy", ["id", "version", "policy"],
          confirmation: "Replace this policy version with the reviewed limits."),
        .init(
          "policies.run", "Run policy", ["id", "version"],
          confirmation:
            "Run this saved policy now. It may change files within the authority you granted. Inspect its current limits before continuing."
        ),
        .init(
          "policies.delete", "Delete policy", ["id", "version"],
          confirmation: "Remove this policy record and revoke its authority."),
      ]),
    Tool(
      "schedules", "Schedules", "Choose when your saved policies run.", "calendar", groups[4],
      [
        .init("schedules.list", "Saved schedules"),
        .init("schedules.inspect", "Inspect schedule", ["id"]),
        .init(
          "schedules.create", "Create schedule", ["schedule"],
          confirmation:
            "Save this schedule. An enabled background helper may run enabled schedules."),
        .init(
          "schedules.update", "Update schedule", ["id", "version", "schedule"],
          confirmation: "Save the reviewed schedule changes."),
        .init(
          "schedules.enable", "Enable schedule", ["id", "version"],
          confirmation: "Allow this schedule to run its saved policy when the helper is active."),
        .init(
          "schedules.disable", "Pause schedule", ["id", "version"],
          confirmation: "Pause future runs of this schedule."),
        .init(
          "schedules.delete", "Delete schedule", ["id", "version"],
          confirmation: "Remove this schedule record."),
        .init(
          "schedules.install", "Enable background helper", ["interval_seconds"],
          confirmation:
            "Install Mac Cleanup’s user LaunchAgent. Enabled schedules can then run automatically. Keep this app at its current location."
        ),
        .init(
          "schedules.uninstall", "Remove background helper",
          confirmation: "Remove Mac Cleanup’s scheduled background helper. Existing records remain."),
      ]),
    Tool(
      "jobs", "Background jobs", "Follow durable work and request a safe stop.",
      "list.bullet.rectangle", groups[4],
      [
        .init("jobs.list", "Recent jobs"), .init("jobs.inspect", "Inspect job", ["id"]),
        .init("jobs.events", "Job events", ["id", "after", "limit"]),
        .init(
          "jobs.cancel", "Request stop", ["id"],
          confirmation:
            "Request a stop at the next safe boundary. The current native action may finish first."),
      ]),
    Tool(
      "permissions", "Permissions", "See which locations can be inspected.", "lock.open", groups[5],
      [.init("system.permissions", "Check folder access", ["roots"])]),
    Tool(
      "diagnostics", "Diagnostics", "Collect selected, redacted observations locally.",
      "stethoscope", groups[5],
      [
        .init("diagnostics.collect", "Collect diagnostics", ["sections"]),
        .init("diagnostics.inspect", "Open saved diagnostics", ["id"]),
      ]),
    Tool(
      "history", "Scan history", "Revisit inspections and prune selected records.", "clock",
      groups[5],
      [
        .init("scans.list", "Recent scans", ["limit"]),
        .init("scans.inspect", "Inspect scan", ["id"]),
        .init("candidates.list", "Scan results", ["scan_id", "limit", "cursor"]),
        .init(
          "history.prune", "Prune selected scans", ["scan_ids"],
          confirmation:
            "Permanently remove these inspection records. This does not delete the scanned files or operation receipts."
        ),
      ]),
    Tool(
      "api", "Agent API", "Discover the same engine available to agents.", "curlybraces", groups[5],
      [
        .init("capabilities", "Engine capabilities"), .init("schema", "Method schema", ["method"]),
        .init("version", "Engine version"),
      ]),
    Tool(
      "settings", "Settings", "Appearance, menu bar, and offline operation.", "gearshape",
      groups[5], []),
  ]
  public static func tool(_ id: String) -> Tool? { tools.first { $0.id == id } }
  public static func actionTitle(_ kind: String) -> String {
    [
      "cleanup.trash": "Move to Trash", "cleanup.purge": "Remove permanently", "developer.clean": "Clean developer cache",
      "apps.uninstall": "Uninstall app", "apps.reset": "Reset app data",
      "apps.remove-leftovers": "Remove selected leftovers", "apps.update": "Install staged update",
      "duplicates.trash": "Trash duplicate", "startup.enable": "Enable startup item",
      "startup.disable": "Disable startup item", "startup.remove": "Remove startup item",
      "processes.terminate": "Quit process", "privacy.clear": "Clear browser data",
      "security.quarantine": "Quarantine file", "maintenance.run": "Run maintenance",
      "cloud.evict": "Remove local download", "snapshots.delete": "Delete snapshot permanently",
      "files.trash": "Move to Trash",
    ][kind] ?? displayLabel(kind)
  }
}
