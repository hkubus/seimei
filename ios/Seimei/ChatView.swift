import PhotosUI
import SeimeiKit
import SwiftUI
import UniformTypeIdentifiers

/// Native chat & trajectory feed matching Android's `ChatUi.kt` styling with a floating Liquid Glass composer pill.
struct ChatView: View {
    @Bindable var model: Model
    let lane: String
    @Environment(\.tokens) private var t

    @State private var draft = ""
    @State private var selectedPhotos: [PhotosPickerItem] = []
    @State private var attachedImages: [Data] = []
    @State private var attachedFiles: [(name: String, data: Data)] = []
    @State private var pickingFile = false

    private var items: [ChatItem] {
        lane == "t" ? model.trajectoryItems : model.chatItems
    }

    var body: some View {
        ScrollViewReader { proxy in
            ScrollView {
                LazyVStack(alignment: .leading, spacing: 12) {
                    if model.hasOlder {
                        Button {
                            model.loadOlder()
                        } label: {
                            if model.loadingOlder {
                                ProgressView().controlSize(.small).tint(t.primary)
                            } else {
                                Text("Load earlier")
                                    .font(.system(size: 13, weight: .medium))
                                    .foregroundStyle(t.primary)
                            }
                        }
                        .frame(maxWidth: .infinity)
                        .padding(.vertical, 8)
                    }

                    ForEach(items) { item in
                        ChatRowView(item: item, model: model, lane: lane)
                            .id(item.id)
                    }

                    if lane == "c" {
                        ForEach(model.pendingMessages) { p in
                            HStack {
                                Spacer(minLength: 52)
                                VStack(alignment: .trailing, spacing: 4) {
                                    Text(p.text)
                                        .font(.system(size: 16))
                                        .padding(.horizontal, 16)
                                        .padding(.vertical, 11)
                                        .background(
                                            p.failed ? t.errorContainer : t.primaryContainer.opacity(0.75),
                                            in: userBubbleShape
                                        )
                                        .foregroundStyle(p.failed ? t.onErrorContainer : t.onPrimaryContainer)
                                    if p.failed {
                                        Text("Failed to send")
                                            .font(.caption2)
                                            .foregroundStyle(t.error)
                                    }
                                }
                            }
                        }
                    }

                    if !model.liveText.isEmpty && model.liveLane == lane {
                        MarkdownView(text: model.liveText, live: true)
                            .id("live-stream")
                    } else if model.dispatcherBusy && lane == "c" && model.waitingApprovals == 0 {
                        HStack(spacing: 8) {
                            ProgressView().controlSize(.small).tint(t.primary)
                            Text("Working...")
                                .font(.system(size: 13))
                                .foregroundStyle(t.text3)
                        }
                        .padding(.vertical, 4)
                        .id("busy-dot")
                    }

                    Color.clear.frame(height: 8).id("bottom")
                }
                .padding(.horizontal, 16)
                .padding(.vertical, 12)
            }
            .background(t.surface)
            .onChange(of: items.count) { _, _ in
                withAnimation(.easeOut(duration: 0.2)) {
                    proxy.scrollTo("bottom", anchor: .bottom)
                }
            }
            .onChange(of: model.liveText) { _, _ in
                proxy.scrollTo("bottom", anchor: .bottom)
            }
            .edgeBar(.bottom, fallback: t.surface) {
                if lane == "c" {
                    composer
                }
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

    private var userBubbleShape: UnevenRoundedRectangle {
        UnevenRoundedRectangle(
            topLeadingRadius: 20, bottomLeadingRadius: 20,
            bottomTrailingRadius: 6, topTrailingRadius: 20
        )
    }

    /// Floating Liquid Glass composer pill matching Android's pill composer geometry.
    private var composer: some View {
        VStack(spacing: 8) {
            if let reply = model.replyTo {
                HStack(spacing: 8) {
                    Image(systemName: "arrowshape.turn.up.left")
                        .font(.caption)
                        .foregroundStyle(t.primary)
                    Text(anchorText(reply.text))
                        .font(.caption)
                        .lineLimit(1)
                        .foregroundStyle(t.text2)
                    Spacer()
                    Button {
                        model.replyTo = nil
                    } label: {
                        Image(systemName: "xmark.circle.fill")
                            .foregroundStyle(t.text3)
                    }
                    .buttonStyle(.plain)
                }
                .padding(.horizontal, 14)
                .padding(.vertical, 8)
                .glassSurface(in: Capsule(), tint: t.container)
                .padding(.horizontal, 14)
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
                                        .clipShape(RoundedRectangle(cornerRadius: 10))
                                }
                                Button {
                                    attachedImages.remove(at: idx)
                                } label: {
                                    Image(systemName: "xmark.circle.fill")
                                        .font(.caption)
                                        .foregroundStyle(t.text, t.surfaceLowest)
                                }
                            }
                        }
                        ForEach(Array(attachedFiles.enumerated()), id: \.offset) { idx, file in
                            HStack(spacing: 5) {
                                Image(systemName: "doc").foregroundStyle(t.primary)
                                Text(file.name).foregroundStyle(t.text).lineLimit(1)
                                Button {
                                    attachedFiles.remove(at: idx)
                                } label: {
                                    Image(systemName: "xmark").foregroundStyle(t.text3)
                                }
                            }
                            .font(.caption)
                            .padding(.horizontal, 10)
                            .padding(.vertical, 6)
                            .background(t.containerHigh, in: Capsule())
                        }
                    }
                    .padding(.horizontal, 16)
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
                    Image(systemName: "plus")
                        .font(.system(size: 17, weight: .semibold))
                        .foregroundStyle(t.text2)
                        .frame(width: 40, height: 40)
                        .glassSurface(in: Circle(), tint: t.containerHigh, interactive: true)
                }

                TextField("Message \(model.brand)", text: $draft, axis: .vertical)
                    .lineLimit(1...6)
                    .font(.system(size: 16))
                    .foregroundStyle(t.text)
                    .padding(.horizontal, 16)
                    .padding(.vertical, 10)
                    .glassSurface(in: RoundedRectangle(cornerRadius: 24), tint: t.containerHigh)

                if model.dispatcherBusy && draft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                    Button {
                        model.interrupt()
                    } label: {
                        Image(systemName: "stop.fill")
                            .font(.system(size: 15, weight: .bold))
                            .foregroundStyle(t.onErrorContainer)
                            .frame(width: 40, height: 40)
                            .background(t.errorContainer, in: Circle())
                    }
                    .buttonStyle(.plain)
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
                        Image(systemName: "arrow.up")
                            .font(.system(size: 16, weight: .bold))
                            .foregroundStyle(canSend ? t.onPrimary : t.text3)
                            .frame(width: 40, height: 40)
                            .background(canSend ? t.primary : t.containerHigh, in: Circle())
                    }
                    .buttonStyle(.plain)
                    .disabled(!canSend)
                }
            }
            .glassGroup(spacing: 8)
            .padding(.horizontal, 12)
            .padding(.top, 4)
            .padding(.bottom, 8)
        }
    }

    private var canSend: Bool {
        !draft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
            || !attachedImages.isEmpty
            || !attachedFiles.isEmpty
    }
}

/// Renders one `ChatItem` row using Android's exact `Tokens` colors, corners, and card layout.
struct ChatRowView: View {
    let item: ChatItem
    @Bindable var model: Model
    let lane: String
    @Environment(\.tokens) private var t

    @State private var expanded = false
    @State private var secretInput = ""

    private var userBubbleShape: UnevenRoundedRectangle {
        UnevenRoundedRectangle(
            topLeadingRadius: 20, bottomLeadingRadius: 20,
            bottomTrailingRadius: 6, topTrailingRadius: 20
        )
    }

    var body: some View {
        switch item {
        case .day(_, let ts):
            Text(dayLabel(ts))
                .font(.system(size: 12, weight: .medium))
                .foregroundStyle(t.text3)
                .frame(maxWidth: .infinity)
                .padding(.vertical, 8)

        case .msg(_, let role, let text, _, let ts, let files, let anchor, _, _, let threadName, let sender, _, let voiced):
            if role == "user" {
                HStack {
                    Spacer(minLength: 52)
                    VStack(alignment: .trailing, spacing: 4) {
                        if let anchor {
                            Text(anchor.text)
                                .font(.caption2)
                                .foregroundStyle(t.text3)
                                .lineLimit(1)
                        }
                        HStack(spacing: 5) {
                            if voiced { Image(systemName: "waveform").font(.caption2) }
                            Text(text).font(.system(size: 16)).textSelection(.enabled)
                        }
                        .padding(.horizontal, 16)
                        .padding(.vertical, 11)
                        .background(t.primaryContainer, in: userBubbleShape)
                        .foregroundStyle(t.onPrimaryContainer)
                        if !files.isEmpty {
                            HStack(spacing: 6) {
                                ForEach(files, id: \.id) { f in
                                    Label(f.name, systemImage: "doc")
                                        .font(.caption2)
                                        .foregroundStyle(t.text3)
                                }
                            }
                        }
                        if ts > 0 {
                            Text(shortClock(ts))
                                .font(.caption2)
                                .foregroundStyle(t.text3)
                        }
                    }
                }
            } else {
                VStack(alignment: .leading, spacing: 5) {
                    if !sender.isEmpty || !threadName.isEmpty {
                        Text(sender.isEmpty ? threadName : sender)
                            .font(.caption.weight(.semibold))
                            .foregroundStyle(t.primary)
                    }
                    if let anchor {
                        Text("Re: \(anchor.text)")
                            .font(.caption2)
                            .foregroundStyle(t.text3)
                            .lineLimit(1)
                    }
                    MarkdownView(text: text)
                    HStack(spacing: 10) {
                        if voiced { Image(systemName: "waveform").font(.caption2).foregroundStyle(t.text3) }
                        if ts > 0 {
                            Text(shortClock(ts))
                                .font(.caption2)
                                .foregroundStyle(t.text3)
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
                    Image(systemName: "chevron.right")
                        .font(.caption2.weight(.semibold))
                    Text(text)
                        .font(.system(size: 13))
                        .lineLimit(1)
                }
                .foregroundStyle(t.text3)
                .padding(.vertical, 4)
            }
            .buttonStyle(.plain)

        case .trig(_, let text):
            Text(text)
                .font(.caption.weight(.medium))
                .foregroundStyle(t.text3)
                .padding(.top, 6)

        case .note(_, let text, let level, let count, _):
            HStack(spacing: 6) {
                if level == "error" {
                    Image(systemName: "exclamationmark.triangle.fill").foregroundStyle(t.error)
                } else if level == "warn" {
                    Image(systemName: "exclamationmark.circle.fill").foregroundStyle(t.warn)
                }
                Text(count > 1 ? "\(text) (\u{00D7}\(count))" : text)
                    .font(.system(size: 13))
                    .foregroundStyle(level == "error" ? t.error : t.text3)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(.vertical, 2)

        case .activity(_, let steps):
            let calls = steps.compactMap { step -> ToolCall? in
                if case .tool(let c) = step { return c }
                return nil
            }
            let failed = calls.filter(\.error).count
            let running = calls.contains(where: \.running)
            VStack(alignment: .leading, spacing: 8) {
                Button {
                    withAnimation(.easeInOut(duration: 0.2)) { expanded.toggle() }
                } label: {
                    HStack(spacing: 8) {
                        if running {
                            ProgressView().controlSize(.small).tint(t.primary)
                        } else {
                            Image(systemName: calls.isEmpty ? "brain" : toolIcon(calls[0].name))
                                .font(.system(size: 14))
                                .foregroundStyle(failed > 0 ? t.error : t.text2)
                        }
                        Text(activityLabel(calls: calls, totalSteps: steps.count) + (failed > 0 ? " \u{00B7} \(failed) failed" : ""))
                            .font(.system(size: 14))
                            .foregroundStyle(failed > 0 ? t.error : t.text2)
                            .lineLimit(1)
                        Spacer()
                        Image(systemName: expanded ? "chevron.up" : "chevron.down")
                            .font(.caption.weight(.semibold))
                            .foregroundStyle(t.text3)
                    }
                    .padding(.horizontal, 12)
                    .frame(minHeight: 48)
                    .background(
                        failed > 0 ? t.errorContainer.opacity(0.6) : t.container,
                        in: RoundedRectangle(cornerRadius: 12)
                    )
                }
                .buttonStyle(.plain)

                if expanded {
                    VStack(alignment: .leading, spacing: 8) {
                        ForEach(Array(steps.enumerated()), id: \.offset) { _, step in
                            switch step {
                            case .thought(let txt):
                                Text(txt)
                                    .font(.system(size: 13))
                                    .foregroundStyle(t.text2)
                            case .tool(let call):
                                VStack(alignment: .leading, spacing: 3) {
                                    HStack(spacing: 6) {
                                        if call.running {
                                            ProgressView().controlSize(.mini).tint(t.primary)
                                        } else {
                                            Image(systemName: call.error ? "xmark.circle.fill" : "checkmark.circle.fill")
                                                .font(.caption2)
                                                .foregroundStyle(call.error ? t.error : t.ok)
                                        }
                                        Text(call.summary.isEmpty ? call.name : call.summary)
                                            .font(.system(size: 13, weight: .medium))
                                            .foregroundStyle(t.text)
                                            .lineLimit(2)
                                    }
                                    if !call.command.isEmpty {
                                        Text(call.command)
                                            .font(.system(size: 12, design: .monospaced))
                                            .foregroundStyle(t.text3)
                                            .lineLimit(3)
                                    }
                                }
                            }
                        }
                    }
                    .padding(12)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .background(t.surfaceLow, in: RoundedRectangle(cornerRadius: 12))
                }
            }

        case .worker(_, let event, let name, let wid, let text, let modelName, _, _, let settled):
            Button {
                model.activeWorkerId = wid
                model.destination = .agents
            } label: {
                VStack(alignment: .leading, spacing: 6) {
                    HStack(spacing: 8) {
                        Image(systemName: workerIcon(event))
                            .foregroundStyle(workerColor(event))
                        Text(name)
                            .font(.system(size: 15, weight: .semibold))
                            .foregroundStyle(t.text)
                        Spacer()
                        Text(settled ?? event)
                            .font(.caption2.weight(.semibold))
                            .foregroundStyle(t.text2)
                            .padding(.horizontal, 8)
                            .padding(.vertical, 3)
                            .background(t.containerHigh, in: Capsule())
                    }
                    if !text.isEmpty {
                        Text(text)
                            .font(.system(size: 14))
                            .foregroundStyle(t.text2)
                            .lineLimit(4)
                    }
                    if !modelName.isEmpty {
                        Text(modelName)
                            .font(.caption2)
                            .foregroundStyle(t.text3)
                    }
                }
                .padding(14)
                .frame(maxWidth: .infinity, alignment: .leading)
                .background(t.container, in: RoundedRectangle(cornerRadius: 16))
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
                    Text(from).font(.caption).foregroundStyle(t.text3)
                }
                ServerImageView(path: "api/files/" + Api.escape(file), api: model.api)
                    .clipShape(RoundedRectangle(cornerRadius: 16))
                if !caption.isEmpty {
                    Text(caption).font(.caption).foregroundStyle(t.text3)
                }
            }

        case .sent(_, let file, let caption, _, let from, _):
            VStack(alignment: .leading, spacing: 4) {
                if !from.isEmpty {
                    Text(from).font(.caption).foregroundStyle(t.text3)
                }
                HStack(spacing: 10) {
                    Image(systemName: "doc.fill").foregroundStyle(t.primary)
                    VStack(alignment: .leading, spacing: 2) {
                        Text(file.name).font(.subheadline.weight(.medium)).foregroundStyle(t.text)
                        Text(file.sizeText).font(.caption2).foregroundStyle(t.text3)
                    }
                    Spacer()
                }
                .padding(12)
                .background(t.container, in: RoundedRectangle(cornerRadius: 14))
                if !caption.isEmpty {
                    Text(caption).font(.caption).foregroundStyle(t.text3)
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
            HStack(spacing: 8) {
                Image(systemName: secret != nil ? "key.fill" : "hand.raised.fill")
                    .font(.system(size: 14))
                    .foregroundStyle(outcome == nil ? t.onWarnContainer : t.text3)
                    .padding(6)
                    .background(outcome == nil ? t.warnContainer : t.containerHigh, in: Circle())
                Text("\(who.isEmpty || who == "seimei" ? model.brand : who) wants to \(target)")
                    .font(.system(size: 15, weight: .semibold))
                    .foregroundStyle(t.text)
            }

            if let secret {
                VStack(alignment: .leading, spacing: 4) {
                    Text(secret.label).font(.system(size: 14, weight: .medium)).foregroundStyle(t.text)
                    if !secret.reason.isEmpty {
                        Text(secret.reason).font(.caption).foregroundStyle(t.text2)
                    }
                    Text("Saved on the server; never shown in chat, logs, or export.")
                        .font(.caption2)
                        .foregroundStyle(t.text3)
                }
            } else if !detail.isEmpty {
                ScrollView(.horizontal, showsIndicators: false) {
                    Text(detail)
                        .font(.system(size: 13, design: .monospaced))
                        .foregroundStyle(t.text)
                        .textSelection(.enabled)
                }
                .padding(10)
                .frame(maxWidth: .infinity, alignment: .leading)
                .background(t.surfaceLowest, in: RoundedRectangle(cornerRadius: 10))
            }

            if let outcome {
                HStack(spacing: 6) {
                    Image(systemName: outcome == "approved" ? "checkmark.circle.fill" : "xmark.circle.fill")
                        .foregroundStyle(outcome == "approved" ? t.ok : t.text3)
                    Text(done.flatMap { $0.chosen.isEmpty ? nil : $0.chosen } ?? outcome.capitalized)
                        .font(.caption.weight(.medium))
                        .foregroundStyle(t.text2)
                }
            } else if let secret {
                VStack(spacing: 8) {
                    if secret.multiline {
                        TextEditor(text: $secretInput)
                            .font(.system(size: 13, design: .monospaced))
                            .scrollContentBackground(.hidden)
                            .foregroundStyle(t.text)
                            .frame(minHeight: 72)
                            .padding(8)
                            .background(t.surfaceLowest, in: RoundedRectangle(cornerRadius: 10))
                            .autocorrectionDisabled()
                            .textInputAutocapitalization(.never)
                    } else {
                        SecureField("Secret value", text: $secretInput)
                            .textContentType(.oneTimeCode)
                            .foregroundStyle(t.text)
                            .autocorrectionDisabled()
                            .textInputAutocapitalization(.never)
                            .padding(10)
                            .background(t.surfaceLowest, in: RoundedRectangle(cornerRadius: 10))
                    }
                    HStack(spacing: 10) {
                        Button("Cancel") {
                            secretInput = ""
                            model.decideApproval(aid: aid, approve: false)
                        }
                        .glassButton(prominent: false)
                        .tint(t.error)

                        Spacer()

                        Button("Send secret") {
                            let val = secretInput
                            secretInput = ""
                            model.submitSecret(aid: aid, value: val)
                        }
                        .glassButton(prominent: true)
                        .tint(t.primary)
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
                                .font(.system(size: 14, weight: .medium))
                                .foregroundStyle(opt.kind == "deny" ? t.onErrorContainer : t.onTonal)
                                .frame(maxWidth: .infinity)
                                .padding(.vertical, 10)
                                .background(opt.kind == "deny" ? t.errorContainer : t.tonal, in: Capsule())
                        }
                        .buttonStyle(.plain)
                    }
                }
            } else {
                HStack(spacing: 10) {
                    Button {
                        model.decideApproval(aid: aid, approve: false)
                    } label: {
                        Text("Deny")
                            .font(.system(size: 14, weight: .semibold))
                            .foregroundStyle(t.onErrorContainer)
                            .frame(maxWidth: .infinity)
                            .padding(.vertical, 10)
                            .background(t.errorContainer, in: Capsule())
                    }
                    .buttonStyle(.plain)

                    Button {
                        model.decideApproval(aid: aid, approve: true)
                    } label: {
                        Text("Allow")
                            .font(.system(size: 14, weight: .semibold))
                            .foregroundStyle(t.onPrimary)
                            .frame(maxWidth: .infinity)
                            .padding(.vertical, 10)
                            .background(t.primary, in: Capsule())
                    }
                    .buttonStyle(.plain)
                }
            }
        }
        .padding(14)
        .background(t.container, in: RoundedRectangle(cornerRadius: 16))
        .overlay(
            RoundedRectangle(cornerRadius: 16)
                .stroke(outcome == nil ? t.warn.opacity(0.45) : Color.clear, lineWidth: 1)
        )
    }

    private func toolIcon(_ name: String) -> String {
        switch name {
        case "Bash": return "terminal"
        case "Read": return "doc.text"
        case "Edit", "Write", "MultiEdit", "NotebookEdit": return "pencil"
        case "Grep", "Glob": return "magnifyingglass"
        default: return name.hasPrefix("Web") ? "globe" : "wrench"
        }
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
        case "done": return t.ok
        case "failed": return t.error
        case "asking": return t.warn
        default: return t.primary
        }
    }
}

/// Loads an authenticated image from the server (`api/files/...`).
struct ServerImageView: View {
    let path: String
    let api: Api
    @Environment(\.tokens) private var t
    @State private var image: UIImage?

    var body: some View {
        Group {
            if let image {
                Image(uiImage: image)
                    .resizable()
                    .scaledToFit()
            } else {
                ProgressView()
                    .tint(t.primary)
                    .frame(maxWidth: .infinity, minHeight: 140)
                    .background(t.container)
            }
        }
        .task(id: path) {
            if let (data, _) = try? await api.bytes(path) {
                image = UIImage(data: data)
            }
        }
    }
}
