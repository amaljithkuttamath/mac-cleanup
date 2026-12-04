import AppKit
import MacctlKit
import SwiftUI

struct ActionSheet: View {
  @ObservedObject var model: ToolModel
  let draft: ActionDraft
  @State private var values: [String: String]
  @Environment(\.dismiss) private var dismiss
  init(model: ToolModel, draft: ActionDraft) {
    self.model = model
    self.draft = draft
    _values = State(initialValue: draft.values)
  }
  var body: some View {
    VStack(alignment: .leading, spacing: 20) {
      Label(Catalog.actionTitle(draft.kind), systemImage: "checklist").font(
        .system(size: 23, weight: .semibold))
      Text(
        "Choose the exact scope. The next step prepares a review; it does not change your files."
      ).font(.system(size: 13)).foregroundStyle(.secondary)
      ScrollView {
        VStack(alignment: .leading, spacing: 14) {
          if draft.targets.count > 1 {
            Text("\(draft.targets.count) selected targets").font(.headline)
            ForEach(draft.targets, id: \.self) { Text($0).font(.caption).textSelection(.enabled) }
          }
          InputFields(
            fields: draft.fields.filter { !(draft.targets.count > 1 && $0.id == "target") },
            values: $values)
          if draft.targets.isEmpty
            && ![
              "processes.terminate", "snapshots.delete", "privacy.clear", "maintenance.run",
              "apps.remove-leftovers",
            ].contains(draft.kind)
          {
            Button("Choose target…") {
              let panel = NSOpenPanel()
              panel.canChooseFiles = true
              panel.canChooseDirectories = true
              if panel.runModal() == .OK { values["target"] = panel.url?.path }
            }
          }
          if draft.kind == "privacy.clear" {
            InlineMessage(
              title: "Browser data",
              message:
                "Clearing is all-time for the selected store. Cookies can sign you out, and browser sync may restore data. Quit the browser before preparing this review.",
              symbol: "hand.raised", color: .orange)
          }
          if draft.kind == "apps.reset" {
            Text(
              "Preferences and app data may contain personal work. Select only the components you intend to reset."
            ).font(.caption).foregroundStyle(.secondary)
          }
          if draft.kind == "images.trash" {
            Text(
              "Visually similar images may differ in quality or content. Preview them first. Choose the independent image to keep; it cannot be included in the removal selection."
            ).font(.caption).foregroundStyle(.secondary)
          }
          if draft.kind == "duplicates.trash" {
            Text(
              "Choose the independent copy to keep. The engine verifies both copies again before it creates a plan."
            ).font(.caption).foregroundStyle(.secondary)
          }
          if let error = model.error {
            InlineMessage(
              title: "Review not ready", message: error, symbol: "exclamationmark.circle",
              color: .orange)
          }
        }.padding(2)
      }.frame(maxHeight: 430)
      Divider()
      HStack {
        Button("Cancel") { dismiss() }.keyboardShortcut(.cancelAction).disabled(model.busy)
        Spacer()
        if model.busy { ProgressView().controlSize(.small) }
        Button("Prepare Review") { Task { await model.createPlan(draft, values: values) } }
          .buttonStyle(.borderedProminent).disabled(model.busy)
      }
    }.padding(28).frame(width: 590).interactiveDismissDisabled(model.busy)
  }
}
struct ReviewSheet: View {
  let review: FrozenReview
  @EnvironmentObject var app: AppModel
  @Environment(\.dismiss) private var dismiss
  @State private var irreversible = false
  var body: some View {
    VStack(alignment: .leading, spacing: 20) {
      Image(systemName: review.irreversible ? "exclamationmark.triangle" : "checklist").font(
        .system(size: 28, weight: .light)
      ).foregroundStyle(review.irreversible ? Color.orange : Color.accentColor)
      Text("Review before you change anything.").font(
        .system(size: 25, weight: .semibold, design: .rounded))
      Text("This selection is frozen. If it changes or expires, you’ll need a new review.").font(
        .system(size: 13)
      ).foregroundStyle(.secondary)
      ScrollView {
        VStack(alignment: .leading, spacing: 16) {
          ForEach(Array(review.plan["actions"].array.enumerated()), id: \.offset) { _, action in
            VStack(alignment: .leading, spacing: 7) {
              HStack {
                Text(Catalog.actionTitle(action["kind"].text)).font(
                  .system(size: 14, weight: .medium))
                Spacer()
                if let size = action["estimated_bytes"].number {
                  Text(ByteCountFormatter.string(fromByteCount: Int64(size), countStyle: .file))
                    .font(.caption).foregroundStyle(.secondary)
                }
              }
              let path =
                action["params"]["path"]["display"].string ?? action["params"]["path"].string
                ?? action["params"]["uuid"].string ?? action["params"]["pid"].number.map {
                  "Process \(Int($0))"
                } ?? "See exact scope below"
              Text(path).font(.system(size: 12)).foregroundStyle(.secondary).textSelection(.enabled)
              DisclosureGroup("Exact scope and prerequisites") {
                DetailTree(value: action).padding(.top, 8)
              }.font(.caption)
            }.padding(.vertical, 5)
            Divider()
          }
        }
      }.frame(maxHeight: 330)
      Text(
        "Moving items to Trash does not release disk space until they are permanently removed. Restore depends on the recorded receipts and destination availability."
      ).font(.system(size: 12)).foregroundStyle(.secondary)
      if review.irreversible {
        Toggle("I understand the selected permanent changes cannot be undone.", isOn: $irreversible)
          .font(.system(size: 12)).disabled(app.applying)
      }
      HStack {
        Text("Expires \(review.plan["expires_at"].text)").font(.caption).foregroundStyle(.tertiary)
        Spacer()
      }
      if app.applying {
        HStack {
          ProgressView().controlSize(.small)
          Text(app.jobStage.isEmpty ? "Validating the exact selection…" : app.jobStage).font(
            .caption)
          Spacer()
          if app.activeJob != nil { Button("Request Stop") { Task { await app.requestStop() } } }
        }
      }
      Divider()
      HStack {
        Button("Cancel") { dismiss() }.keyboardShortcut(.cancelAction).disabled(app.applying)
        Spacer()
        Button(review.irreversible ? "Confirm Permanent Changes" : "Confirm Changes") {
          Task { await app.apply(review, irreversible: irreversible) }
        }
        .buttonStyle(.borderedProminent).tint(review.irreversible ? .red : .accentColor)
        .disabled(app.applying || review.irreversible && !irreversible)
      }
    }.padding(30).frame(width: 650).interactiveDismissDisabled(app.applying)
  }
}
struct ConfirmationSheet: View {
  @ObservedObject var model: ToolModel
  let request: ConfirmedRequest
  @Environment(\.dismiss) private var dismiss
  @State private var checked = false
  var body: some View {
    VStack(alignment: .leading, spacing: 20) {
      Text(request.operation.title).font(.system(size: 24, weight: .semibold))
      Text(request.message).font(.system(size: 13)).foregroundStyle(.secondary)
      ScrollView {
        VStack(alignment: .leading, spacing: 14) {
          if let authority = request.authority {
            Text(authority["name"].text).font(.headline)
            Text("Permitted folders").font(.system(size: 12, weight: .medium))
            ForEach(authority["roots"].array, id: \.self) {
              Text($0.text).font(.system(size: 12)).textSelection(.enabled)
            }
            LabeledContent("Permitted actions", value: authority["action_kinds"].text).font(
              .system(size: 12))
            LabeledContent("Categories", value: authority["categories"].text).font(
              .system(size: 12))
            LabeledContent("Risk levels", value: authority["allowed_risks"].text).font(
              .system(size: 12))
            LabeledContent("Maximum items", value: authority["max_items"].text).font(
              .system(size: 12))
            LabeledContent(
              "Maximum size",
              value: ByteCountFormatter.string(
                fromByteCount: Int64(authority["max_bytes"].number ?? 0), countStyle: .file)
            ).font(.system(size: 12))
            LabeledContent(
              "Permanent changes allowed",
              value: authority["allow_irreversible"].bool == true ? "Yes" : "No"
            ).font(.system(size: 12))
            Divider()
          }
          DetailTree(value: request.params)
        }.padding(2)
      }.frame(maxHeight: 350)
      Toggle("I’ve reviewed the exact settings and scope above.", isOn: $checked).font(
        .system(size: 12))
      Divider()
      HStack {
        Button("Cancel") { dismiss() }.keyboardShortcut(.cancelAction)
        Spacer()
        Button("Confirm") {
          model.pendingConfirmation = nil
          Task { await model.execute(request.operation, params: request.params) }
        }.buttonStyle(.borderedProminent).disabled(!checked || model.busy)
      }
    }.padding(28).frame(width: 570)
  }
}
