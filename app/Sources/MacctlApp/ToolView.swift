import AppKit
import MacctlKit
import SwiftUI

struct ToolView: View {
  @ObservedObject var model: ToolModel
  @EnvironmentObject var app: AppModel
  @State private var showDetails = false
  @State private var advanced = false
  var body: some View {
    GeometryReader { geometry in
      ScrollView {
        VStack(alignment: .leading, spacing: 20) {
          HStack(spacing: 14) {
            ToolGlyph(symbol: model.tool.symbol, color: MacStyle.color(model.tool.group), size: 48)
            PageHeading(title: model.tool.title, subtitle: model.tool.subtitle)
            Spacer()
          }
          VStack(alignment: .leading, spacing: 14) {
            HStack(spacing: 12) {
              if model.tool.operations.count > 1 {
                Picker("Task", selection: $model.operationID) {
                  ForEach(model.tool.operations) { Text($0.title).tag($0.id) }
                }.labelsHidden().frame(maxWidth: 320).disabled(model.busy)
              } else {
                Text(model.operation.title).font(.system(size: 14, weight: .medium))
              }
              Spacer()
              if model.loadingSchema { ProgressView().controlSize(.small) }
              Button(
                model.operation.createsPlan
                  ? "Prepare Review…"
                  : model.operation.confirmation != nil
                    ? "Continue…" : model.response == nil ? "Start inspection" : "Inspect again"
              ) {
                Task { await model.submit() }
              }.buttonStyle(.borderedProminent).controlSize(.large).disabled(
                model.busy || model.loadingSchema)
            }
            let mainFields = model.fields.filter { !$0.isAdvanced }
            let advancedFields = model.fields.filter(\.isAdvanced)
            if !mainFields.isEmpty {
              InputFields(fields: mainFields, values: $model.values).disabled(
                model.busy || model.loadingSchema)
            }
            if !advancedFields.isEmpty {
              DisclosureGroup("Advanced scan options", isExpanded: $advanced) {
                InputFields(fields: advancedFields, values: $model.values).padding(.top, 10)
                  .disabled(model.busy || model.loadingSchema)
              }.font(.system(size: 12)).foregroundStyle(.secondary)
            }
          }.padding(18).background(
            MacStyle.surface, in: RoundedRectangle(cornerRadius: 12))
          if let error = model.error {
            InlineMessage(
              title: "Couldn’t complete this step", message: error,
              symbol: "exclamationmark.circle", color: .orange)
          }
          if let notice = app.resultNotice, model.tool.id == "activity" {
            InlineMessage(
              title: "Operation update", message: notice, symbol: "doc.text", color: .accentColor)
          }
          if model.busy {
            HStack(spacing: 10) {
              ProgressView().controlSize(.small)
              Text(app.activeJob == nil ? "Inspecting…" : app.jobStage).font(.system(size: 13))
              Spacer()
              if app.activeJob != nil {
                Button("Request Stop") { Task { await app.requestStop() } }
              }
            }.padding(.vertical, 4)
          }
          if let response = model.response {
            resultHeader(response)
            if model.hasStagedUpdate {
              Button("Review Verified Update…") { Task { await model.reviewStagedUpdate() } }
                .buttonStyle(.borderedProminent).disabled(model.busy)
            }
            if !model.rows.isEmpty {
              resultTable(height: max(240, geometry.size.height - 420))
            } else if !model.data.isNull {
              ScrollView {
                DetailTree(
                  value: model.tool.filter == "containers" ? model.data["containers"] : model.data
                ).frame(maxWidth: .infinity, alignment: .leading).padding(4)
              }
            } else if !model.busy && model.error == nil {
              ContentUnavailableView(
                "No results in this scope", systemImage: "tray",
                description: Text("Try another folder or adjust the inspection limits."))
            }
          } else if !model.busy {
            Spacer()
            VStack(spacing: 12) {
              Image(systemName: model.tool.symbol).font(.system(size: 38, weight: .ultraLight))
                .foregroundStyle(.tertiary)
              Text("Ready to inspect").font(.system(size: 18, weight: .medium))
              Text(
                "Set the scope above and start an inspection.\nYou’ll review the results before making changes."
              )
              .font(.system(size: 13)).foregroundStyle(.secondary).multilineTextAlignment(.center)
              .lineSpacing(3)
            }.frame(maxWidth: .infinity)
            Spacer()
          }
        }.padding(MacStyle.inset).frame(
          maxWidth: .infinity, minHeight: geometry.size.height, alignment: .topLeading)
      }
    }
    .onChange(of: model.filter) { _, _ in model.selection = [] }
    .onChange(of: model.values["time_range"]) { _, mode in
      if mode != "range" {
        model.values.removeValue(forKey: "start_unix_ms")
        model.values.removeValue(forKey: "end_unix_ms")
      }
    }
    .task(id: model.operationID) { await model.loadSchema() }
    .sheet(item: $model.actionDraft) { draft in ActionSheet(model: model, draft: draft) }
    .sheet(item: $model.pendingConfirmation) { request in
      ConfirmationSheet(model: model, request: request)
    }
  }
  @ViewBuilder func resultHeader(_ response: APIResponse) -> some View {
    VStack(alignment: .leading, spacing: 10) {
      if response.status == "partial" || model.data["coverage"].string == "partial"
        || model.data["scan"]["complete"].bool == false || model.data["truncated"].bool == true
      {
        InlineMessage(
          title: "Limited coverage",
          message:
            "These results cover only the inspected scope and limits. Review errors and coverage details before acting.",
          symbol: "exclamationmark.triangle", color: .orange)
      }
      if !response.warnings.isEmpty {
        ForEach(Array(response.warnings.enumerated()), id: \.offset) { _, warning in
          Text(warning["message"].string ?? warning.text).font(.caption).foregroundStyle(.orange)
        }
      }
      HStack {
        Text(model.rows.isEmpty ? "Observations" : "\(model.rows.count) items shown").font(
          .system(size: 13, weight: .medium))
        if !model.selection.isEmpty {
          Text("· \(model.selection.count) selected").font(.caption).foregroundStyle(.secondary)
        }
        Spacer()
        if !model.rows.isEmpty {
          TextField("Filter results", text: $model.filter).textFieldStyle(.roundedBorder).frame(
            width: 180)
        }
        if !model.tool.actions.isEmpty {
          Menu("Review Action…") {
            ForEach(model.tool.actions, id: \.self) { action in
              Button(Catalog.actionTitle(action)) { Task { await model.prepareAction(action) } }
            }
          }.disabled(model.busy || model.selection.isEmpty)
        }
        Button {
          exportData(model.data)
        } label: {
          Image(systemName: "square.and.arrow.up")
        }.help("Export results as JSON")
      }
    }
  }
  func resultTable(height: CGFloat) -> some View {
    VStack(spacing: 10) {
      Table(model.rows, selection: $model.selection) {
        TableColumn("Item") { row in
          HStack(spacing: 10) {
            if let path = row.path, path.hasSuffix(".app") {
              Image(nsImage: NSWorkspace.shared.icon(forFile: path)).resizable().frame(
                width: 27, height: 27)
            } else {
              Image(systemName: model.tool.symbol).foregroundStyle(.secondary).frame(width: 24)
            }
            VStack(alignment: .leading, spacing: 4) {
              Text(row.title).font(.system(size: 13, weight: .medium)).lineLimit(1)
              if !row.subtitle.isEmpty {
                Text(row.subtitle).font(.system(size: 11)).foregroundStyle(.secondary).lineLimit(1)
                  .truncationMode(.middle)
              }
            }.padding(.vertical, 5)
          }.help(row.subtitle.isEmpty ? row.title : row.subtitle)
        }.width(min: 240, ideal: 400)
        TableColumn("Size / version") { row in
          Text(row.amount).font(.system(size: 12)).lineLimit(1).truncationMode(.middle).help(
            row.amount
          ).monospacedDigit().foregroundStyle(.secondary)
        }.width(min: 85, ideal: 110, max: 150)
        TableColumn("Status") { row in
          Text(row.status.replacingOccurrences(of: "_", with: " ")).font(.system(size: 12))
            .foregroundStyle(.secondary)
        }.width(min: 90, ideal: 120, max: 170)
      }.tableStyle(.inset).frame(height: height)
      HStack {
        Button(showDetails ? "Hide Details" : "Show Details") { showDetails.toggle() }.disabled(
          model.selection.count != 1)
        if let row = model.selectedRows.first, let path = row.path {
          Button("Quick Look", systemImage: "eye") {
            do { try FilePreview.shared.show(path) } catch {
              model.error = error.localizedDescription
            }
          }
          Button("Reveal in Finder", systemImage: "folder") {
            NSWorkspace.shared.activateFileViewerSelecting([URL(fileURLWithPath: path)])
          }
        }
        Spacer()
        if model.nextCursor != nil {
          Button("Next Page") { Task { await model.nextPage() } }.disabled(model.busy)
        }
      }.font(.caption)
      if showDetails, let row = model.selectedRows.first {
        ScrollView {
          DetailTree(value: row.value).frame(maxWidth: .infinity, alignment: .leading).padding(12)
        }.frame(maxHeight: 200).background(
          MacStyle.surface, in: RoundedRectangle(cornerRadius: 9))
      }
      DisclosureGroup("Coverage and technical details") {
        ScrollView {
          DetailTree(
            value: model.data,
            excluding: [
              "items", "candidates", "groups", "methods", "actions", "snapshots", "entries",
              "operations", "jobs", "policies", "schedules",
            ])
        }.frame(maxHeight: 150)
      }.font(.caption).foregroundStyle(.secondary)
    }
  }
}

struct InputFields: View {
  let fields: [InputField]
  @Binding var values: [String: String]
  var body: some View {
    VStack(alignment: .leading, spacing: 11) {
      ForEach(fields) { field in
        if !["start_unix_ms", "end_unix_ms"].contains(field.key) || values["time_range"] == "range"
        {
          fieldView(field)
        }
      }
    }
  }
  func binding(_ field: InputField) -> Binding<String> {
    Binding(get: { values[field.id, default: ""] }, set: { values[field.id] = $0 })
  }
  @ViewBuilder func fieldView(_ field: InputField) -> some View {
    if ["start_unix_ms", "end_unix_ms"].contains(field.key) {
      DatePicker(
        field.key == "start_unix_ms" ? "From (inclusive)" : "Until (exclusive)",
        selection: Binding(
          get: {
            Date(
              timeIntervalSince1970: (Double(values[field.id] ?? "") ?? Date().timeIntervalSince1970
                * 1000) / 1000)
          },
          set: { values[field.id] = String(Int64($0.timeIntervalSince1970 * 1000)) }
        ), displayedComponents: [.date, .hourAndMinute]
      ).font(.system(size: 12))
        .onAppear {
          if values[field.id] == nil {
            let offset: TimeInterval = field.key == "start_unix_ms" ? -86400 : 0
            values[field.id] = String(
              Int64(Date().addingTimeInterval(offset).timeIntervalSince1970 * 1000))
          }
        }
    } else if field.type == "boolean" {
      Toggle(
        field.label,
        isOn: Binding(
          get: { values[field.id] == "true" }, set: { values[field.id] = $0 ? "true" : "false" })
      ).font(.system(size: 12))
    } else if field.type == "array", !field.schema["items"]["enum"].array.isEmpty {
      VStack(alignment: .leading, spacing: 8) {
        Text(field.label).font(.system(size: 12, weight: .medium))
        LazyVGrid(
          columns: [GridItem(.adaptive(minimum: 155), alignment: .leading)], alignment: .leading,
          spacing: 10
        ) {
          ForEach(field.schema["items"]["enum"].array.compactMap(\.string), id: \.self) { option in
            Toggle(
              displayLabel(option),
              isOn: Binding(
                get: {
                  values[field.id, default: ""].components(separatedBy: "\n").contains(option)
                },
                set: { enabled in
                  var list = values[field.id, default: ""].components(separatedBy: "\n").filter {
                    !$0.isEmpty && $0 != option
                  }
                  if enabled { list.append(option) }
                  values[field.id] = list.joined(separator: "\n")
                })
            ).font(.caption)
          }
        }
      }
    } else {
      HStack(alignment: .center, spacing: 12) {
        Text(field.label + (field.required ? " *" : "")).font(.system(size: 12)).foregroundStyle(
          .secondary
        ).frame(width: 142, alignment: .leading)
        if !field.choices.isEmpty {
          Picker(field.label, selection: binding(field)) {
            Text("Choose…").tag("")
            ForEach(field.choices, id: \.self) { Text(displayLabel($0)).tag($0) }
          }.labelsHidden().frame(maxWidth: 260)
        } else {
          TextField(
            field.type == "array" ? "One item per line" : field.required ? "Required" : "Default",
            text: binding(field), axis: field.type == "array" ? .vertical : .horizontal
          )
          .textFieldStyle(.roundedBorder).lineLimit(1...4).font(.system(size: 12))
          .accessibilityLabel(field.label)
        }
        if field.isPath {
          Button("Choose…") { choosePath(field) }.controlSize(.small)
        }
      }
    }
  }
  func choosePath(_ field: InputField) {
    let panel = NSOpenPanel()
    panel.canChooseDirectories = true
    panel.canChooseFiles = !["root", "roots", "volume", "home", "staging_directory"].contains(
      field.key)
    panel.allowsMultipleSelection = field.type == "array"
    panel.treatsFilePackagesAsDirectories = false
    if panel.runModal() == .OK { values[field.id] = panel.urls.map(\.path).joined(separator: "\n") }
  }
}

struct InlineMessage: View {
  let title: String, message: String, symbol: String, color: Color
  var body: some View {
    HStack(alignment: .top, spacing: 10) {
      Image(systemName: symbol).foregroundStyle(color)
      VStack(alignment: .leading, spacing: 4) {
        Text(title).font(.system(size: 12, weight: .semibold))
        Text(message).font(.system(size: 12)).foregroundStyle(.secondary).textSelection(.enabled)
          .fixedSize(horizontal: false, vertical: true)
      }
      Spacer(minLength: 0)
    }.padding(12).background(color.opacity(0.06), in: RoundedRectangle(cornerRadius: 8))
  }
}

struct DetailTree: View {
  let value: JSON
  var excluding: [String] = []
  var body: some View {
    VStack(alignment: .leading, spacing: 9) {
      if case .object(let object) = value {
        ForEach(object.keys.sorted().filter { !excluding.contains($0) }, id: \.self) { key in
          detail(key, object[key] ?? .null)
        }
      } else if case .array(let values) = value {
        if values.isEmpty { Text("No items returned.").font(.caption).foregroundStyle(.secondary) }
        ForEach(Array(values.enumerated()), id: \.offset) { index, item in
          detail("Item \(index+1)", item)
        }
      } else {
        Text(value.text).font(.system(size: 12)).textSelection(.enabled)
      }
    }
  }
  @ViewBuilder func detail(_ key: String, _ item: JSON) -> some View {
    if !item["display"].isNull {
      LabeledContent(displayLabel(key)) {
        Text(item["display"].text).textSelection(.enabled).lineLimit(3).truncationMode(.middle)
      }.font(.system(size: 12))
    } else if case .object = item {
      DisclosureGroup(displayLabel(key)) {
        AnyView(DetailTree(value: item).padding(.leading, 10).padding(.top, 5))
      }.font(.system(size: 12))
    } else if case .array = item {
      DisclosureGroup("\(displayLabel(key)) · \(item.array.count)") {
        AnyView(DetailTree(value: item).padding(.leading, 10).padding(.top, 5))
      }.font(.system(size: 12))
    } else {
      LabeledContent(displayLabel(key)) {
        Text(item.text).foregroundStyle(.secondary).textSelection(.enabled).fixedSize(
          horizontal: false, vertical: true)
      }.font(.system(size: 12))
    }
  }
}
@MainActor func exportData(_ data: JSON) {
  let panel = NSSavePanel()
  panel.nameFieldStringValue = "macctl-results.json"
  panel.canCreateDirectories = true
  if panel.runModal() == .OK, let url = panel.url {
    do { try data.pretty.write(to: url, atomically: true, encoding: .utf8) } catch {
      let alert = NSAlert(error: error)
      alert.runModal()
    }
  }
}
