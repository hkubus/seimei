import PhotosUI
import SeimeiKit
import SwiftUI
import UniformTypeIdentifiers

/// Native SwiftUI chat & trajectory view with cards, activity groups, and composer.
struct ChatView: View {
    @Bindable var model: Model
    let lane: String

    @State private var draft = ""
    @State private var selectedPhotos: [PhotosPickerItem] = []
    @State private var attachedImages: [Data] = []
    @State private var attachedFiles: [(name: String, data: Data)] = []
    @State private var pickingFile = false

    private var items: [ChatItem] {
        lane == "t" ? model.trajectoryItems : model.chatItems
    }

    var body: some View {
        VStack(spacing: 0) {
            if !model.online {
                HStack(spacing: 6) {
                    ProgressView().controlSize(.small)
                    Text("Connecting to \(Server.shown(model.server))...")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                }
                .frame(maxWidth: .infinity)
                .padding(.vertical, 6)
                .background(Color(.secondarySystemBackground))
            }

            ScrollViewReader { proxy in
                ScrollView {
                    LazyVStack(alignment: .leading, spacing: 10) {
                        if model.hasOlder {
                            Button {
                                model.loadOlder()
                            } label: {
                                if model.loadingOlder {
                                    ProgressView().controlSize(.small)
                                } else {
                                    Text("Load earlier")
                                        .font(.caption)
                                }
                            }
                            .frame(maxWidth: .infinity)
                            .padding(.vertical, 6)
                        }

                        ForEach(items) { item in
                            ChatRowView(item: item, model: model, lane: lane)
                                .id(item.id)
                        }

                        if lane == "c" {
                            ForEach(model.pendingMessages) { p in
                                HStack {
                                    Spacer(minLength: 48)
                                    VStack(alignment: .trailing, spacing: 4) {
                                        Text(p.text)
                                            .padding(.horizontal, 14)
                                            .padding(.vertical, 10)
                                            .background(model.theme.accent.opacity(p.failed ? 0.4 : 0.85))
                                            .foregroundStyle(.white)
                                            .clipShape(RoundedRectangle(cornerRadius: 16))
                                        if p.failed {
                                            Text("Failed to send")
                                                .font(.caption2)
                                                .foregroundStyle(.red)
                                        }
                                    }
                                }
                            }
                        }

                        if !model.liveText.isEmpty && model.liveLane == lane {
                            MarkdownView(text: model.liveText, live: true, theme: model.theme)
                                .padding(12)
                                .background(Color(.secondarySystemBackground).opacity(0.6))
                                .clipShape(RoundedRectangle(cornerRadius: 14))
                                .id("live-stream")
                        } else if model.dispatcherBusy && lane == "c" {
                            HStack(spacing: 8) {
                                ProgressView().controlSize(.small)
                                Text("Thinking...")
                                    .font(.caption)
                                    .foregroundStyle(.secondary)
                            }
                            .padding(.horizontal, 4)
                            .id("busy-dot")
                        }

                        Color.clear.frame(height: 1).id("bottom")
                    }
                    .padding(.horizontal, 14)
                    .padding(.vertical, 10)
                }
                .onChange(of: items.count) { _, _ in
                    withAnimation(.easeOut(duration: 0.2)) {
                        proxy.scrollTo("bottom", anchor: .bottom)
                    }
                }
                .onChange(of: model.liveText) { _, _ in
                    proxy.scrollTo("bottom", anchor: .bottom)
                }
            }

            if lane == "c" {
                composer
            }
        }
        .fileImporter(isPresented: $pickingFile, allowedContentTypes: [.data, .item]) { result in
            if case .success(let url) = result {
                let accessed = url.startAccessingSecurityScopedResource()
                defer { if accessed { url.stopAccessingSecurityScopedResource() } }
                if let data = try? Data(contentsOf: url) {
                    attachedFiles.append((name: url.lastPathComponent, data: data))
                }
            }
        }
        .onChange(of: selectedPhotos) { _, items in
            Task {
                for item in items {
                    if let data = try? await item.loadTransferable(type: Data.self) {
                        attachedImages.append(data)
                    }
                }
                selectedPhotos = []
            }
        }
    }

    private var composer: some View {
        VStack(spacing: 6) {
            Divider()
            if let reply = model.replyTo {
                HStack(spacing: 8) {
                    Image(systemName: "arrowshape.turn.up.left")
                        .font(.caption)
                        .foregroundStyle(model.theme.accent)
                    Text(anchorText(reply.text))
                        .font(.caption)
                        .lineLimit(1)
                        .foregroundStyle(.secondary)
                    Spacer()
                    Button {
                        model.replyTo = nil
                    } label: {
                        Image(systemName: "xmark.circle.fill")
                            .foregroundStyle(.secondary)
                    }
                    .buttonStyle(.plain)
                }
                .padding(.horizontal, 14)
                .padding(.top, 4)
            }

            if !attachedImages.isEmpty || !attachedFiles.isEmpty {
                ScrollView(.horizontal, showsIndicators: false) {
                    HStack(spacing: 8) {
                        ForEach(Array(attachedImages.enumerated()), id: \.offset) { idx, data in
                            ZStack(alignment: .topTrailing) {
                                if let ui = UIImage(data: data) {
                                    Image(uiImage: ui)
                                        .resizable()
                                        .scaledToFill()
                                        .frame(width: 52, height: 52)
                                        .clipShape(RoundedRectangle(cornerRadius: 8))
                                }
                                Button {
                                    attachedImages.remove(at: idx)
                                } label: {
                                    Image(systemName: "xmark.circle.fill")
                                        .font(.caption)
                                        .foregroundStyle(.white, .black.opacity(0.7))
                                }
                            }
                        }
                        ForEach(Array(attachedFiles.enumerated()), id: \.offset) { idx, file in
                            HStack(spacing: 4) {
                                Image(systemName: "doc")
                                Text(file.name).lineLimit(1)
                                Button {
                                    attachedFiles.remove(at: idx)
                                } label: {
                                    Image(systemName: "xmark")
                                }
                            }
                            .font(.caption)
                            .padding(.horizontal, 8)
                            .padding(.vertical, 5)
                            .background(Color(.secondarySystemBackground))
                            .clipShape(Capsule())
                        }
                    }
                    .padding(.horizontal, 14)
                }
            }

            HStack(alignment: .bottom, spacing: 8) {
                Menu {
                    PhotosPicker(selection: $selectedPhotos, maxSelectionCount: 4, matching: .images) {
                        Label("Photo", systemImage: "photo")
                    }
                    Button {
                        pickingFile = true
                    } label: {
                        Label("File", systemImage: "doc")
                    }
                } label: {
                    Image(systemName: "plus.circle.fill")
                        .font(.title2)
                        .foregroundStyle(.secondary)
                }

                TextField("Message seimei", text: $draft, axis: .vertical)
                    .lineLimit(1...6)
                    .padding(.horizontal, 12)
                    .padding(.vertical, 8)
                    .background(Color(.secondarySystemBackground))
                    .clipShape(RoundedRectangle(cornerRadius: 18))

                if model.dispatcherBusy && draft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                    Button {
                        model.interrupt()
                    } label: {
                        Image(systemName: "stop.circle.fill")
                            .font(.title2)
                            .foregroundStyle(.red)
                    }
                } else {
                    Button {
                        let text = draft
                        let imgs = attachedImages
                        let files = attachedFiles
                        draft = ""
                        attachedImages = []
                        attachedFiles = []
                        model.sendMessage(text: text, images: imgs, files: files)
                    } label: {
                        Image(systemName: "arrow.up.circle.fill")
                            .font(.title2)
                            .foregroundStyle(canSend ? model.theme.accent : .secondary)
                    }
                    .disabled(!canSend)
                }
            }
            .padding(.horizontal, 12)
            .padding(.vertical, 8)
        }
        .background(Color(.systemBackground))
    }

    private var canSend: Bool {
        !draft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
            || !attachedImages.isEmpty
            || !attachedFiles.isEmpty
    }
}

/// Renders one `ChatItem` row: message bubble, approval/secret card, worker card, activity group, image, or note.
struct ChatRowView: View {
    let item: ChatItem
    @Bindable var model: Model
    let lane: String

    @State private var expanded = false
    @State private var secretInput = ""
    @State private var denyNote = ""

    var body: some View {
        switch item {
        case .day(_, let t):
            Text(dayLabel(t))
                .font(.caption.weight(.medium))
                .foregroundStyle(.secondary)
                .frame(maxWidth: .infinity)
                .padding(.vertical, 6)

        case .msg(_, let role, let text, _, let t, let files, let anchor, _, _, let threadName, let sender, _, let voiced):
            if role == "user" {
                HStack {
                    Spacer(minLength: 48)
                    VStack(alignment: .trailing, spacing: 4) {
                        if let anchor {
                            Text(anchor.text)
                                .font(.caption2)
                                .foregroundStyle(.secondary)
                                .lineLimit(1)
                        }
                        HStack(spacing: 4) {
                            if voiced { Image(systemName: "waveform").font(.caption2) }
                            Text(text).textSelection(.enabled)
                        }
                        .padding(.horizontal, 14)
                        .padding(.vertical, 10)
                        .background(model.theme.accent)
                        .foregroundStyle(.white)
                        .clipShape(RoundedRectangle(cornerRadius: 16))
                        if !files.isEmpty {
                            HStack(spacing: 6) {
                                ForEach(files, id: \.id) { f in
                                    Label(f.name, systemImage: "doc")
                                        .font(.caption2)
                                        .foregroundStyle(.secondary)
                                }
                            }
                        }
                        if t > 0 {
                            Text(shortClock(t))
                                .font(.caption2)
                                .foregroundStyle(.tertiary)
                        }
                    }
                }
            } else {
                VStack(alignment: .leading, spacing: 4) {
                    if !sender.isEmpty || !threadName.isEmpty {
                        Text(sender.isEmpty ? threadName : sender)
                            .font(.caption.weight(.medium))
                            .foregroundStyle(.secondary)
                    }
                    if let anchor {
                        Text("Re: \(anchor.text)")
                            .font(.caption2)
                            .foregroundStyle(.secondary)
                            .lineLimit(1)
                    }
                    MarkdownView(text: text, theme: model.theme)
                    HStack(spacing: 10) {
                        if voiced { Image(systemName: "waveform").font(.caption2).foregroundStyle(.secondary) }
                        if t > 0 {
                            Text(shortClock(t))
                                .font(.caption2)
                                .foregroundStyle(.tertiary)
                        }
                    }
                }
                .padding(.vertical, 2)
                .contextMenu {
                    Button {
                        UIPasteboard.general.string = text
                    } label: {
                        Label("Copy", systemImage: "doc.on.doc")
                    }
                    if let q = item.quote(lane: lane) {
                        Button {
                            model.replyTo = q
                        } label: {
                            Label("Reply", systemImage: "arrowshape.turn.up.left")
                        }
                    }
                }
            }

        case .fold(_, let text, _):
            Button {
                model.destination = .trajectory
            } label: {
                HStack(spacing: 6) {
                    Image(systemName: "chevron.right.circle")
                        .font(.caption)
                    Text(text)
                        .font(.caption)
                        .lineLimit(1)
                }
                .foregroundStyle(.secondary)
                .padding(.vertical, 4)
            }
            .buttonStyle(.plain)

        case .trig(_, let text):
            Text(text)
                .font(.caption2.weight(.medium))
                .foregroundStyle(.secondary)
                .padding(.top, 6)

        case .note(_, let text, let level, let count, _):
            HStack(spacing: 6) {
                if level == "error" {
                    Image(systemName: "exclamationmark.triangle.fill").foregroundStyle(.red)
                } else if level == "warn" {
                    Image(systemName: "exclamationmark.circle.fill").foregroundStyle(.orange)
                }
                Text(count > 1 ? "\(text) (\u{00D7}\(count))" : text)
                    .font(.caption)
                    .foregroundStyle(level == "error" ? .red : .secondary)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(.vertical, 2)

        case .activity(_, let steps):
            DisclosureGroup(isExpanded: $expanded) {
                VStack(alignment: .leading, spacing: 6) {
                    ForEach(Array(steps.enumerated()), id: \.offset) { _, step in
                        switch step {
                        case .thought(let txt):
                            Text(txt)
                                .font(.caption)
                                .foregroundStyle(.secondary)
                        case .tool(let call):
                            VStack(alignment: .leading, spacing: 2) {
                                HStack(spacing: 6) {
                                    if call.running {
                                        ProgressView().controlSize(.mini)
                                    } else {
                                        Image(systemName: call.error ? "xmark.circle.fill" : "checkmark.circle.fill")
                                            .font(.caption2)
                                            .foregroundStyle(call.error ? .red : .green)
                                    }
                                    Text(call.summary.isEmpty ? call.name : call.summary)
                                        .font(.caption.weight(.medium))
                                        .lineLimit(2)
                                }
                                if !call.command.isEmpty {
                                    Text(call.command)
                                        .font(.caption2.monospaced())
                                        .foregroundStyle(.secondary)
                                        .lineLimit(3)
                                }
                            }
                        }
                    }
                }
                .padding(.top, 4)
            } label: {
                let calls = steps.compactMap { step -> ToolCall? in
                    if case .tool(let c) = step { return c }
                    return nil
                }
                let running = calls.contains(where: \.running)
                HStack(spacing: 6) {
                    if running { ProgressView().controlSize(.mini) }
                    Text(activityLabel(calls: calls, totalSteps: steps.count))
                        .font(.caption)
                        .foregroundStyle(.secondary)
                }
            }
            .padding(10)
            .background(Color(.secondarySystemBackground).opacity(0.6))
            .clipShape(RoundedRectangle(cornerRadius: 10))

        case .worker(_, let event, let name, let wid, let text, let modelName, _, _, let settled):
            Button {
                model.activeWorkerId = wid
                model.destination = .agents
            } label: {
                VStack(alignment: .leading, spacing: 6) {
                    HStack {
                        Image(systemName: workerIcon(event))
                            .foregroundStyle(workerColor(event))
                        Text(name)
                            .font(.subheadline.weight(.semibold))
                        Spacer()
                        Text(settled ?? event)
                            .font(.caption2.weight(.medium))
                            .padding(.horizontal, 6)
                            .padding(.vertical, 2)
                            .background(Color(.tertiarySystemBackground))
                            .clipShape(Capsule())
                    }
                    if !text.isEmpty {
                        Text(text)
                            .font(.footnote)
                            .foregroundStyle(.secondary)
                            .lineLimit(4)
                    }
                    if !modelName.isEmpty {
                        Text(modelName)
                            .font(.caption2)
                            .foregroundStyle(.tertiary)
                    }
                }
                .padding(12)
                .frame(maxWidth: .infinity, alignment: .leading)
                .background(Color(.secondarySystemBackground))
                .clipShape(RoundedRectangle(cornerRadius: 12))
            }
            .buttonStyle(.plain)

        case .approval(_, let aid, let who, _, let target, let detail, _, let outcome, let options, _, _, let done, let secret):
            approvalCard(
                aid: aid, who: who, target: target, detail: detail,
                outcome: outcome, options: options, done: done, secret: secret
            )

        case .shown(_, let file, let caption, _, _, let from, _):
            VStack(alignment: .leading, spacing: 6) {
                if !from.isEmpty {
                    Text(from).font(.caption).foregroundStyle(.secondary)
                }
                ServerImageView(path: "api/files/" + Api.escape(file), api: model.api)
                    .clipShape(RoundedRectangle(cornerRadius: 12))
                if !caption.isEmpty {
                    Text(caption).font(.caption).foregroundStyle(.secondary)
                }
            }

        case .sent(_, let file, let caption, _, let from, _):
            VStack(alignment: .leading, spacing: 4) {
                if !from.isEmpty {
                    Text(from).font(.caption).foregroundStyle(.secondary)
                }
                HStack(spacing: 10) {
                    Image(systemName: "doc.fill")
                        .foregroundStyle(model.theme.accent)
                    VStack(alignment: .leading, spacing: 2) {
                        Text(file.name).font(.subheadline.weight(.medium))
                        Text(file.sizeText).font(.caption2).foregroundStyle(.secondary)
                    }
                    Spacer()
                }
                .padding(10)
                .background(Color(.secondarySystemBackground))
                .clipShape(RoundedRectangle(cornerRadius: 10))
                if !caption.isEmpty {
                    Text(caption).font(.caption).foregroundStyle(.secondary)
                }
            }
        }
    }

    @ViewBuilder
    private func approvalCard(
        aid: String, who: String, target: String, detail: String,
        outcome: String?, options: [ApprovalOption], done: ApprovalDone?, secret: SecretRequest?
    ) -> some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack(spacing: 6) {
                Image(systemName: secret != nil ? "key.fill" : "hand.raised.fill")
                    .foregroundStyle(outcome == nil ? .orange : .secondary)
                Text("\(who.isEmpty ? "seimei" : who) wants to \(target)")
                    .font(.subheadline.weight(.semibold))
            }

            if let secret {
                VStack(alignment: .leading, spacing: 4) {
                    Text(secret.label).font(.footnote.weight(.medium))
                    if !secret.reason.isEmpty {
                        Text(secret.reason).font(.caption).foregroundStyle(.secondary)
                    }
                    Text("Saved on the server; never shown in chat, logs, or export.")
                        .font(.caption2)
                        .foregroundStyle(.secondary)
                }
            } else if !detail.isEmpty {
                ScrollView(.horizontal, showsIndicators: false) {
                    Text(detail)
                        .font(.caption.monospaced())
                        .textSelection(.enabled)
                }
                .padding(8)
                .frame(maxWidth: .infinity, alignment: .leading)
                .background(Color(.tertiarySystemBackground))
                .clipShape(RoundedRectangle(cornerRadius: 8))
            }

            if let outcome {
                HStack(spacing: 6) {
                    Image(systemName: outcome == "approved" ? "checkmark.circle.fill" : "xmark.circle.fill")
                        .foregroundStyle(outcome == "approved" ? .green : .secondary)
                    Text(done.flatMap { $0.chosen.isEmpty ? nil : $0.chosen } ?? outcome.capitalized)
                        .font(.caption.weight(.medium))
                        .foregroundStyle(.secondary)
                }
            } else if let secret {
                VStack(spacing: 8) {
                    if secret.multiline {
                        TextEditor(text: $secretInput)
                            .font(.footnote.monospaced())
                            .frame(minHeight: 72)
                            .padding(6)
                            .background(Color(.tertiarySystemBackground))
                            .clipShape(RoundedRectangle(cornerRadius: 8))
                            .autocorrectionDisabled()
                            .textInputAutocapitalization(.never)
                    } else {
                        SecureField("Secret value", text: $secretInput)
                            .textContentType(.oneTimeCode)
                            .autocorrectionDisabled()
                            .textInputAutocapitalization(.never)
                            .padding(10)
                            .background(Color(.tertiarySystemBackground))
                            .clipShape(RoundedRectangle(cornerRadius: 8))
                    }
                    HStack {
                        Button("Cancel", role: .destructive) {
                            secretInput = ""
                            model.decideApproval(aid: aid, approve: false)
                        }
                        .buttonStyle(.bordered)
                        Spacer()
                        Button("Send secret") {
                            let val = secretInput
                            secretInput = ""
                            model.submitSecret(aid: aid, value: val)
                        }
                        .buttonStyle(.borderedProminent)
                        .disabled(secretInput.isEmpty)
                    }
                }
            } else if !options.isEmpty {
                VStack(spacing: 6) {
                    ForEach(options) { opt in
                        Button {
                            model.decideApproval(aid: aid, approve: opt.kind != "deny", option: opt.id)
                        } label: {
                            Text(opt.label)
                                .frame(maxWidth: .infinity)
                        }
                        .buttonStyle(.bordered)
                        .tint(opt.kind == "deny" ? .red : model.theme.accent)
                    }
                }
            } else {
                HStack(spacing: 10) {
                    Button("Deny", role: .destructive) {
                        model.decideApproval(aid: aid, approve: false, note: denyNote)
                    }
                    .buttonStyle(.bordered)
                    .frame(maxWidth: .infinity)

                    Button("Allow") {
                        model.decideApproval(aid: aid, approve: true)
                    }
                    .buttonStyle(.borderedProminent)
                    .tint(model.theme.accent)
                    .frame(maxWidth: .infinity)
                }
            }
        }
        .padding(12)
        .background(Color(.secondarySystemBackground))
        .overlay(
            RoundedRectangle(cornerRadius: 12)
                .stroke(outcome == nil ? Color.orange.opacity(0.6) : Color.clear, lineWidth: 1)
        )
        .clipShape(RoundedRectangle(cornerRadius: 12))
    }

    private func activityLabel(calls: [ToolCall], totalSteps: Int) -> String {
        if let first = calls.first {
            return toolPhrase(first.name, count: calls.count)
        }
        return totalSteps == 1 ? "Thought" : "\(totalSteps) steps"
    }

    private func workerIcon(_ event: String) -> String {
        switch event {
        case "done": return "checkmark.circle.fill"
        case "failed": return "xmark.octagon.fill"
        case "asking": return "questionmark.circle.fill"
        default: return "sparkles"
        }
    }

    private func workerColor(_ event: String) -> Color {
        switch event {
        case "done": return .green
        case "failed": return .red
        case "asking": return .orange
        default: return model.theme.accent
        }
    }
}

/// Loads an authenticated image from the server (`api/files/...`).
struct ServerImageView: View {
    let path: String
    let api: Api
    @State private var image: UIImage?

    var body: some View {
        Group {
            if let image {
                Image(uiImage: image)
                    .resizable()
                    .scaledToFit()
            } else {
                ProgressView()
                    .frame(maxWidth: .infinity, minHeight: 120)
                    .background(Color(.secondarySystemBackground))
            }
        }
        .task(id: path) {
            if let (data, _) = try? await api.bytes(path) {
                image = UIImage(data: data)
            }
        }
    }
}
