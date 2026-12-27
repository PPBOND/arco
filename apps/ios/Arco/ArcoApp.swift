import SwiftUI
import AVFoundation
import VisionKit
import ImageIO

/// The whole text of a row that streams. Only that row observes it, so a batch neither copies the
/// list of rows nor draws the others again.
final class LiveText: ObservableObject {
    /// For a row that shows what the snapshot says. Nobody changes it.
    static let idle = LiveText("")
    @Published var text: String
    init(_ text: String) { self.text = text }
}

@MainActor
final class HostModel: ObservableObject {
    @Published var view: View?
    /// The rows that streamed since the last snapshot.
    @Published private(set) var live: [String: LiveText] = [:]
    private var seq: UInt64 = 0
    @Published var busy = false
    private var running: Operation?
    var loadingEarlier: Bool { busy && running == .earlier }
    @Published var drafts: [[String]: String] = [:]
    @Published var notice = ""
    private var current: Controller?
    private var reader: Task<Void, Never>?
    private var resumeTarget: Operation?

    func address(_ v: View) -> [String] { [v.card, v.project, v.thread] }

    func lock(resume: Bool) {
        if resume, let v = view, v.online {
            resumeTarget = .resume(id: v.card, project: v.project, thread: v.thread)
        } else { resumeTarget = nil }
        current?.disconnect()
        current = nil
        reader?.cancel()
        reader = nil
        view = nil
        live = [:]
        busy = false
        notice = ""
    }

    private func append(_ batch: Batch) {
        guard let shown = view, shown.generation == batch.generation, seq + 1 == batch.firstSeq else { return }
        if let row = live[batch.item] {
            row.text += batch.delta
        } else if let row = shown.items.last(where: { $0.id == batch.item }) {
            live[row.id] = LiveText(row.detail + batch.delta)
        } else { return }
        seq = batch.lastSeq
    }

    func unlock() {
        guard current == nil, UIApplication.shared.isProtectedDataAvailable else { return }
        let client = Controller(vault: DeviceVault())
        guard client.revision() == 4 else { client.disconnect(); notice = tr("请更新 Arco。", "Update Arco."); return }
        current = client
        reader = Task { [weak self] in
            while !Task.isCancelled, let batch = await client.nextBatch() {
                guard let self, current === client else { break }
                let first = view == nil
                if let next = batch.snapshot {
                    if let sent = next.confirmed {
                        let scope = [next.card, sent.project, sent.thread]
                        if drafts[scope] == sent.text { drafts.removeValue(forKey: scope) }
                    }
                    view = next
                    live = [:]
                    seq = batch.lastSeq
                    if next.revoked { notice = tr("访问已撤销","Access revoked") }
                    else if next.failure == .revokeUnconfirmed {
                        notice = tr("撤销未确认，请在电脑上移除此设备。","Check revocation on your computer.")
                    } else { notice = next.failure.map { failureText($0) } ?? "" }
                } else { append(batch) }
                if batch.completed { busy = false }
                if first, let target = resumeTarget {
                    resumeTarget = nil
                    act(target)
                }
            }
        }
    }

    func act(_ operation: Operation) {
        guard !busy, let v = view, current?.submit(generation: v.generation, operation: operation) == true
        else { notice = tr("请等当前操作完成。","Wait for the current action."); return }
        running = operation
        busy = true
    }
}

@main
struct ArcoApp: App {
    @Environment(\.scenePhase) private var phase
    @StateObject private var model = HostModel()
    var body: some Scene {
        WindowGroup {
            ZStack {
                if let v = model.view { Workspace(model: model, v: v).id(v.generation) }
                else { Button(tr("解锁 Arco","Unlock Arco")) { model.unlock() } }
                if phase != .active {
                    Color(uiColor: .systemBackground).ignoresSafeArea()
                    Text("Arco").font(.title)
                }
            }
            .onAppear { if phase == .active { model.unlock() } }
            .onChange(of: phase) { _, state in
                if state == .background { model.lock(resume: true) }
                if state == .active { model.unlock() }
            }
        }
    }
}


private func tr(_ zh: String, _ en: String) -> String {
    Locale.preferredLanguages.first?.hasPrefix("zh") == true ? zh : en
}

private func invitationText(_ input: String) -> String {
    let text = input.trimmingCharacters(in: .whitespacesAndNewlines)
    if text.hasPrefix("https://"), let hash = text.firstIndex(of: "#") {
        let fragment = String(text[text.index(after: hash)...])
        if fragment.hasPrefix("ARCO1.") { return fragment }
    }
    return text
}

private func failureText(_ failure: Failure) -> String {
    switch failure {
    case .invalidOffer: return tr("邀请无效或已过期，请重新邀请。", "Try a fresh invitation.")
    case .hostUnavailable, .transportClosed: return tr("连接中断，请检查电脑是否在线。", "Check whether the computer is online.")
    case .untrustedKey: return tr("无法验证电脑，请重新配对。", "Couldn’t verify the computer. Pair again.")
    case .locked: return tr("请先解锁手机。", "Unlock your phone and retry.")
    case .busy: return tr("请稍后再试。", "Try again shortly.")
    case .permissionDenied: return tr("没有访问权限，请在电脑上确认。", "Check access on your computer.")
    case .staleView: return tr("会话已更新，请重新打开。", "Reopen the conversation.")
    case .deliveryUnknown: return tr("发送结果未知，请查看历史。", "Check history before sending again.")
    case .unsupportedVersion: return tr("请更新 Arco。", "Update Arco.")
    case .tooLarge: return tr("内容过大，请在电脑上查看。", "Open this on your computer.")
    case .duplicateHost: return tr("这台电脑已在列表中。", "This computer is already in your list.")
    case .revokeUnconfirmed: return tr("撤销未确认，请在电脑上移除此设备。", "Check revocation on your computer.")
    }
}

// A row names the failure as the controller does.
private func earlierFailure(_ code: String) -> String {
    let failures: [String: Failure] = ["Busy": .busy, "TooLarge": .tooLarge,
                                       "PermissionDenied": .permissionDenied, "StaleView": .staleView]
    return tr("更早的消息没有加载出来：", "Could not load earlier messages: ") + failureText(failures[code] ?? .busy)
}

private func friendly(_ s: String) -> String {
    switch s {
    case "Idle": return tr("空闲", "Idle")
    case "Running", "InProgress": return tr("进行中", "Running")
    case "AwaitingInput": return tr("等待确认", "Needs review")
    case "Error", "Failed": return tr("出错", "Failed")
    case "Completed": return tr("已完成", "Done")
    case "Cancelled": return tr("已取消", "Cancelled")
    case "AllowOnce": return tr("允许一次", "Allow once")
    case "AllowAlways": return tr("始终允许", "Always allow")
    case "RejectOnce": return tr("拒绝", "Deny")
    case "RejectAlways": return tr("始终拒绝", "Always deny")
    default: return s
    }
}

private struct Primary: ButtonStyle {
    func makeBody(configuration: Configuration) -> some SwiftUI.View {
        configuration.label.font(.headline)
            .padding(.horizontal, 26).frame(minHeight: 54)
            .foregroundStyle(Color(uiColor: .systemBackground))
            .background(Color.primary, in: RoundedRectangle(cornerRadius: 17))
            .opacity(configuration.isPressed ? 0.75 : 1)
    }
}

private struct RowLabel: SwiftUI.View {
    let icon: String
    let title: String
    let detail: String
    var body: some SwiftUI.View {
        HStack(spacing: 13) {
            Image(systemName: icon).font(.title3).foregroundStyle(.indigo)
                .frame(width: 44, height: 44)
                .background(.indigo.opacity(0.09), in: RoundedRectangle(cornerRadius: 14))
            VStack(alignment: .leading, spacing: 4) {
                Text(verbatim: title).font(.body.weight(.medium)).lineLimit(2)
                if !detail.isEmpty { Text(verbatim: detail).font(.footnote).foregroundStyle(.secondary).lineLimit(1) }
            }
            Spacer()
            Image(systemName: "chevron.right").font(.caption.weight(.semibold)).foregroundStyle(.tertiary)
        }.padding(.vertical, 9).contentShape(Rectangle())
    }
}

struct Workspace: SwiftUI.View {
    @ObservedObject var model: HostModel
    let v: View
    @State private var scanner = false
    @State private var pasting = false
    @State private var offer = ""
    @State private var files = false
    @State private var path = ""
    @State private var agent = ""
    @State private var composing = false
    @State private var action: Operation?
    @State private var label = ""
    @State private var renaming: Entry?
    @State private var thumbnail: CGImage?

    func confirm(_ title: String, _ op: Operation) { label = title; action = op }
    var reviewing: Bool { !v.preview.isEmpty || !v.image.isEmpty }
    var home: Bool { !v.online && v.origin.isEmpty && v.card.isEmpty }
    var project: String {
        v.projects.first { $0.id == v.project }?.title ??
            v.project.replacingOccurrences(of: "\\", with: "/").split(separator: "/").last.map(String.init) ?? ""
    }
    var title: String {
        if !v.online { return tr("添加设备", "Add device") }
        if reviewing { return tr("文件预览", "Preview") }
        if composing && v.thread.isEmpty { return tr("新会话", "New conversation") }
        if !v.thread.isEmpty { return v.title }
        return v.project.isEmpty ? v.host : project
    }

    func hostsList() { model.lock(resume: false); model.unlock() }
    func back() {
        if model.busy || !v.online { hostsList() }
        else if reviewing { model.act(.hidePreview) }
        else if !v.thread.isEmpty { model.act(.project(path: v.project)) }
        else if composing { composing = false }
        else if !v.project.isEmpty { model.act(.projects) }
        else { hostsList() }
    }

    var body: some SwiftUI.View {
        VStack(spacing: 0) {
            header
            if model.busy { ProgressView().controlSize(.small) }
            if !model.notice.isEmpty {
                Text(verbatim: model.notice).font(.callout).foregroundStyle(.red).padding(.horizontal)
            }
            if !v.online { hosts }
            else if reviewing { preview }
            else {
                conversation
                if !v.thread.isEmpty || composing { composer }
            }
        }
        .tint(.indigo)
        .onChange(of: v.thread) { _, _ in composing = false }
        .onChange(of: v.project) { _, _ in composing = false; agent = ""; path = "" }
        .confirmationDialog(label, isPresented: Binding(get: { action != nil }, set: { if !$0 { action = nil } }),
                            titleVisibility: .visible, presenting: action) { op in
            Button(tr("确认", "Confirm")) { model.act(op) }
            Button(tr("取消", "Cancel"), role: .cancel) {}
        } message: { _ in Text(verbatim: [v.host, project].filter { !$0.isEmpty }.joined(separator: " · ")) }
        .sheet(item: $renaming) { host in
            RenameHost(host: host) { model.act(.rename(id: host.id, name: $0)); renaming = nil }
                .presentationDetents([.medium])
        }
        .sheet(isPresented: $scanner) {
            Scanner { raw in
                scanner = false
                if let raw { model.act(.inspect(offer: invitationText(raw))) }
                else { model.notice = tr("无法扫码，请粘贴邀请。","Camera unavailable. Paste the invitation.") }
            }.overlay(alignment: .topTrailing) {
                Button(tr("取消", "Cancel")) { scanner = false }.buttonStyle(.borderedProminent).padding()
            }
        }
        .sheet(isPresented: $pasting, onDismiss: { offer = "" }) {
            VStack(spacing: 20) {
                Text(tr("粘贴邀请","Paste invitation")).font(.title2.bold())
                SecureField(tr("长按粘贴","Touch and hold to paste"), text: $offer)
                    .textFieldStyle(.roundedBorder).autocorrectionDisabled().textInputAutocapitalization(.never)
                    .onChange(of: offer) { _, value in
                        if invitationText(value).hasPrefix("ARCO1.") && value.count > 40 { inspect() }
                    }
                Button(tr("继续", "Continue"), action: inspect).buttonStyle(Primary()).disabled(offer.isEmpty)
            }.padding(24).presentationDetents([.medium]).presentationDragIndicator(.visible)
        }
        .alert(tr("查看文件", "Inspect file"), isPresented: $files) {
            TextField(tr("项目内路径", "Path in project"), text: $path)
                .autocorrectionDisabled().textInputAutocapitalization(.never)
            Button(tr("打开", "Open")) { model.act(.preview(path: path, diff: false)) }.disabled(path.isEmpty)
            Button(tr("差异", "Diff")) { model.act(.preview(path: path, diff: true)) }.disabled(path.isEmpty)
            Button(tr("取消", "Cancel"), role: .cancel) {}
        }
    }

    func inspect() {
        let value = invitationText(offer)
        offer = ""
        pasting = false
        if !value.isEmpty { model.act(.inspect(offer: value)) }
    }

    var header: some SwiftUI.View {
        HStack(spacing: 9) {
            if home && !model.busy {
                Image("ArcoMark").resizable().frame(width: 34, height: 34).clipShape(RoundedRectangle(cornerRadius: 10))
                Text("Arco").font(.title2.bold())
                Spacer()
                Label(tr("端到端加密", "End-to-end encrypted"), systemImage: "lock").font(.caption).foregroundStyle(.secondary)
            } else {
                Button(action: back) { Image(systemName: "chevron.left").frame(width: 44, height: 44) }
                    .foregroundStyle(.primary).accessibilityLabel(tr("返回", "Back"))
                VStack(spacing: 3) {
                    Text(verbatim: title).font(.headline).lineLimit(1)
                    if v.online {
                        Text(verbatim: v.project.isEmpty ? tr("已连接", "Connected") : (v.thread.isEmpty ? v.host : v.host + " / " + project))
                            .font(.caption).foregroundStyle(.secondary).lineLimit(1)
                    }
                }.frame(maxWidth: .infinity)
                if v.online {
                    Menu {
                        if !v.project.isEmpty {
                            Button { files = true } label: { Label(tr("文件与差异","Files and changes"), systemImage: "doc.text") }
                                .disabled(model.busy)
                        }
                        Button(action: hostsList) { Label(tr("切换电脑", "Switch computer"), systemImage: "desktopcomputer") }
                        Button(role: .destructive) {
                            confirm(tr("撤销此设备的访问权限？", "Revoke this device?"), .revoke)
                        } label: { Label(tr("撤销访问权限", "Revoke access"), systemImage: "lock.slash") }
                            .disabled(model.busy)
                    } label: { Image(systemName: "ellipsis").frame(width: 44, height: 44) }
                    .foregroundStyle(.primary).accessibilityLabel(tr("更多", "More"))
                } else { Color.clear.frame(width: 44, height: 44) }
            }
        }.frame(minHeight: 64).padding(.horizontal, home ? 22 : 10)
    }

    var hosts: some SwiftUI.View {
        ScrollView {
            VStack(alignment: .leading, spacing: 14) {
                if home {
                    if !v.hosts.isEmpty {
                        Text(tr("我的电脑", "My computers")).font(.title.bold()).padding(.top)
                        ForEach(v.hosts, id: \.id) { host in
                            computer(host)
                        }
                        Divider().padding(.vertical, 8)
                    }
                    invitation
                } else {
                    verification
                }
            }.padding(.horizontal, 22).padding(.bottom, 30)
        }.disabled(model.busy)
    }

    func computer(_ host: Entry) -> some SwiftUI.View {
        let locked = host.title == "Locked" && host.detail == "Forget and pair again"
        let detail = locked ? tr("请移除后重新配对", "Forget and pair again") :
            host.detail.hasPrefix("Pending") ? tr("等待配对 · 点击重试", "Pending · Retry") :
            (host.detail.components(separatedBy: " · ").first ?? "").replacingOccurrences(of: "https://", with: "")
        return HStack {
            Button { model.act(.select(id: host.id)) } label: {
                RowLabel(icon: "desktopcomputer", title: locked ? tr("无法解锁","Locked") : host.title, detail: detail)
            }.buttonStyle(.plain).disabled(locked)
            Menu {
                if !locked { Button(tr("重命名", "Rename")) { renaming = host } }
                Button(tr("从手机移除", "Forget locally"), role: .destructive) {
                    confirm(tr("移除 " + host.title + "？电脑上的授权会保留。", "Forget " + host.title + "? Access remains active on the computer."), .forget(id: host.id))
                }
            } label: { Image(systemName: "ellipsis").frame(width: 44, height: 44) }
            .accessibilityLabel(tr("更多", "More"))
        }
    }

    var invitation: some SwiftUI.View {
        let first = v.hosts.isEmpty
        return VStack(spacing: 17) {
            if first { illustration("qrcode.viewfinder") }
            Text(first ? tr("连接你的电脑", "Connect your computer") : tr("添加设备", "Add device"))
                .font(first ? .title.bold() : .title2.bold())
            Text(tr("在 Windows 版 Arco 中打开「设置 → 远程访问 → 添加设备」，然后扫描二维码。",
                    "In Arco for Windows, open Settings → Remote access → Add device, then scan the QR code."))
                .font(.callout).foregroundStyle(.secondary).lineSpacing(4).padding(.horizontal, 12)
            Button {
                Task {
                    if await AVCaptureDevice.requestAccess(for: .video),
                       DataScannerViewController.isSupported, DataScannerViewController.isAvailable { scanner = true }
                    else { model.notice = tr("无法扫码，请粘贴邀请。", "Camera unavailable. Paste the invitation.") }
                }
            } label: { Label(tr("扫一扫","Scan QR code"), systemImage: "qrcode.viewfinder") }
                .buttonStyle(Primary()).padding(.top, 8)
            Button { pasting = true } label: {
                Label(tr("粘贴邀请","Paste invitation"), systemImage: "doc.on.clipboard").font(.callout.weight(.medium))
            }.frame(minHeight: 44)
        }.multilineTextAlignment(.center).frame(maxWidth: .infinity).padding(.top, first ? 78 : 12)
    }

    func illustration(_ name: String) -> some SwiftUI.View {
        Image(systemName: name).font(.system(size: 43, weight: .medium))
            .foregroundStyle(.indigo).frame(width: 82, height: 82)
            .background(.indigo.opacity(0.09), in: RoundedRectangle(cornerRadius: 25)).padding(.bottom, 7)
    }

    var verification: some SwiftUI.View {
        let verifying = !v.fingerprint.isEmpty
        return VStack(spacing: 18) {
            illustration("checkmark.shield")
            Text(verifying ? tr("在电脑上确认", "Confirm on your computer") :
                v.card.isEmpty ? tr("连接这台电脑？", "Connect to this computer?") : v.host).font(.title2.bold())
            Text(verbatim: v.origin.replacingOccurrences(of: "https://", with: "")).foregroundStyle(.secondary)
            if verifying {
                Text(tr("核对两端的数字和字母，完全一致再允许。", "Only approve if both screens show the same code."))
                Text(verbatim: v.fingerprint).font(.system(.title3, design: .monospaced).bold())
                    .foregroundStyle(.indigo).minimumScaleFactor(0.8)
            } else if v.card.isEmpty {
                Button(tr("连接", "Connect")) { model.act(.pair) }.buttonStyle(Primary())
            }
            if !v.card.isEmpty && !model.busy {
                Button(tr("重新连接", "Retry")) { model.act(.select(id: v.card)) }.buttonStyle(Primary())
            }
        }.frame(maxWidth: .infinity).padding(.top, 72).multilineTextAlignment(.center)
    }

    var preview: some SwiftUI.View {
        ScrollView {
            if let image = thumbnail {
                Image(decorative: image, scale: 1).resizable().scaledToFit()
            }
            Text(verbatim: v.preview).font(.system(.body, design: .monospaced)).textSelection(.enabled)
        }.padding().task(id: v.image) {
            thumbnail = nil
            let bytes = v.image
            guard !bytes.isEmpty else { return }
            let image = await Task.detached(priority: .userInitiated) { () -> CGImage? in
                guard let source = CGImageSourceCreateWithData(bytes as CFData, nil),
                      let info = CGImageSourceCopyPropertiesAtIndex(source, 0, nil) as? [CFString: Any],
                      let w = info[kCGImagePropertyPixelWidth] as? Int, (1...32768).contains(w),
                      let h = info[kCGImagePropertyPixelHeight] as? Int, (1...32768).contains(h) else { return nil }
                return CGImageSourceCreateThumbnailAtIndex(source, 0, [
                    kCGImageSourceCreateThumbnailFromImageAlways: true,
                    kCGImageSourceShouldCacheImmediately: true,
                    kCGImageSourceThumbnailMaxPixelSize: 1400
                ] as CFDictionary)
            }.value
            if !Task.isCancelled { thumbnail = image }
        }
    }


    var loadingText: String { tr("正在加载更早的消息…", "Loading earlier messages…") }

    var conversation: some SwiftUI.View {
        ScrollViewReader { proxy in
            ScrollView {
                LazyVStack(alignment: .leading, spacing: 14) {
                    ForEach(v.attempts, id: \.id) { a in
                        VStack(alignment: .leading) {
                            Text(tr("发送结果待确认，请先查看历史。", "Check history before sending again.")).font(.callout)
                            HStack {
                                if ["threads.start", "threads.send"].contains(a.title) {
                                    Button(tr("查回执", "Check receipt")) { model.act(.recover(id: a.id)) }
                                }
                                Button(tr("丢弃", "Discard"), role: .destructive) {
                                    confirm(tr("丢弃恢复记录？", "Discard recovery record?"), .discard(id: a.id))
                                }
                            }
                        }.padding().background(.quaternary, in: RoundedRectangle(cornerRadius: 16))
                    }
                    if v.project.isEmpty { projects }
                    else if v.thread.isEmpty { threads }
                    else {
                        if v.older && v.items.first?.title != "EarlierFailed" {
                            Button(model.loadingEarlier ? loadingText : tr("更早的消息", "Earlier messages")) { model.act(.earlier) }
                        }
                        ForEach(v.items, id: \.id) { row in
                            if row.title == "EarlierFailed" {
                                HStack {
                                    Text(verbatim: model.loadingEarlier ? loadingText : earlierFailure(row.detail)).foregroundStyle(.secondary)
                                    Spacer()
                                    Button(tr("重试", "Retry")) { model.act(.earlier) }
                                }.font(.callout)
                            } else { MessageRow(entry: row, live: model.live[row.id] ?? LiveText.idle) }
                        }
                        ForEach(v.queue, id: \.id) { q in
                            HStack {
                                Text(verbatim: tr("排队中", "Queued") + " · " + q.detail).foregroundStyle(.secondary)
                                Spacer()
                                Button(tr("取消", "Cancel")) { model.act(.cancelQueued(id: q.id)) }
                            }.font(.callout)
                        }
                        ForEach(v.approvals, id: \.id) { approval in
                            Decision(host: v.host + " · " + project, request: approval, confirm: confirm)
                        }
                        Color.clear.frame(height: 1).id("latest")
                    }
                }.padding(.horizontal, 20).padding(.vertical, 12)
            }
            // Earlier messages go in above the first one, which stays where the reader is.
            .onChange(of: v.items.first { $0.title != "EarlierFailed" }?.id) { old, _ in
                if let old, model.view?.items.contains(where: { $0.id == old }) == true {
                    proxy.scrollTo(old, anchor: .top)
                }
            }
            .id(v.thread + "/" + v.project)
            .scrollDismissesKeyboard(.interactively)
            .disabled(model.busy)
            .task(id: v.thread) {
                if !v.thread.isEmpty {
                    await Task.yield()
                    proxy.scrollTo("latest", anchor: .bottom)
                }
            }
            if !v.thread.isEmpty {
                Button { withAnimation { proxy.scrollTo("latest", anchor: .bottom) } } label: {
                    Label(v.approvals.isEmpty ? tr("最新消息", "Latest") :
                        tr("待确认", "Needs review") + " · " + String(v.approvals.count), systemImage: "arrow.down")
                }.font(.footnote).frame(minHeight: 34)
            }
        }
    }

    @ViewBuilder var projects: some SwiftUI.View {
        Text(tr("项目", "Projects")).font(.title.bold())
        if v.projects.isEmpty { Text(tr("电脑上暂无可用项目", "No projects available")).foregroundStyle(.secondary) }
        ForEach(v.projects, id: \.id) { p in
            Button { model.act(.project(path: p.id)) } label: {
                RowLabel(icon: "folder", title: p.title, detail: p.detail + tr(" 个会话", " conversations"))
            }.buttonStyle(.plain)
        }
    }

    @ViewBuilder var threads: some SwiftUI.View {
        if composing {
            Text(tr("选择助手", "Choose an agent")).font(.title2.bold())
            if v.agents.isEmpty { Text(tr("请先在电脑上安装助手。","Install an agent on your computer first.")) }
            ForEach(v.agents, id: \.id) { a in
                Button { agent = a.id } label: {
                    HStack {
                        Text(verbatim: a.title)
                        Spacer()
                        Image(systemName: agent == a.id ? "checkmark.circle.fill" : "circle")
                    }.frame(minHeight: 44).contentShape(Rectangle())
                }
            }
        } else {
            HStack {
                Text(tr("最近会话", "Conversations")).font(.title2.bold())
                Spacer()
                Button {
                    composing = true
                    if v.agents.count == 1 { agent = v.agents[0].id }
                } label: { Label(tr("新会话", "New chat"), systemImage: "plus").font(.callout.weight(.medium)) }
            }
            if v.threads.isEmpty { Text(tr("还没有会话","No conversations yet")).foregroundStyle(.secondary) }
            ForEach(v.threads, id: \.id) { thread in
                Button { model.act(.open(id: thread.id)) } label: {
                    RowLabel(icon: "bubble.left", title: thread.title.isEmpty ? tr("未命名会话", "Untitled") : thread.title,
                             detail: thread.detail.components(separatedBy: " · ").map(friendly).joined(separator: " · "))
                }.buttonStyle(.plain)
            }
            if v.moreThreads { Button(tr("加载更多","More")) { model.act(.moreThreads) } }
        }
    }

    var composer: some SwiftUI.View {
        let key = model.address(v)
        let text = model.drafts[key] ?? ""
        let noText = text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
        return VStack(spacing: 8) {
            TextField(tr("发消息，或描述一个任务…", "Send a message or describe a task…"),
                      text: Binding(get: { model.drafts[key] ?? "" }, set: { model.drafts[key] = $0 }), axis: .vertical)
                .lineLimit(1...5).padding(.horizontal, 9).padding(.top, 6)
            HStack(spacing: 10) {
                Button { files = true } label: { Image(systemName: "doc.text").frame(width: 40, height: 40) }
                    .accessibilityLabel(tr("查看文件", "View file")).foregroundStyle(.secondary)
                Text(verbatim: v.thread.isEmpty ? (v.agents.first { $0.id == agent }?.title ?? "") : v.host)
                    .font(.footnote).foregroundStyle(.secondary).lineLimit(1)
                Spacer()
                if v.steer && !noText {
                    Button(tr("补充", "Steer")) { model.act(.send(text: text, steer: true)) }
                }
                if !v.turn.isEmpty {
                    Button(tr("停止", "Stop"), role: .destructive) {
                        confirm(tr("停止当前任务？", "Stop this turn?"), .interrupt(turn: v.turn))
                    }
                }
                Button {
                    model.act(v.thread.isEmpty ? .start(agent: agent, text: text) : .send(text: text, steer: false))
                } label: {
                    Image(systemName: "arrow.up.circle.fill").font(.system(size: 38)).frame(width: 44, height: 44)
                }.accessibilityLabel(tr("发送", "Send")).disabled(noText || (v.thread.isEmpty && agent.isEmpty))
            }.disabled(model.busy)
        }
        .padding(10).background(Color(uiColor: .systemBackground), in: RoundedRectangle(cornerRadius: 21))
        .overlay(RoundedRectangle(cornerRadius: 21).stroke(.quaternary))
        .shadow(color: Color.black.opacity(0.06), radius: 10, y: 2)
        .padding(.horizontal, 13).padding(.bottom, 7)
    }
}

extension Entry: Identifiable {}

private struct MessageRow: SwiftUI.View {
    let entry: Entry
    // Always there, so that a row stays the same view, folded or not, when it begins to stream.
    @ObservedObject var live: LiveText
    private var row: Entry {
        guard live !== LiveText.idle else { return entry }
        var row = entry
        row.detail = live.text
        return row
    }

    // Who said it comes first, and is empty for the user.
    private func quoteText(_ quote: String) -> String {
        let parts = quote.split(separator: "\u{1f}", maxSplits: 1, omittingEmptySubsequences: false).map(String.init)
        let who = parts[0].isEmpty ? tr("你", "You") : parts[0]
        return who + tr("：", ": ") + (parts.count > 1 ? parts[1] : "")
    }

    // The agent comes first and then its model, if that is known.
    private func takeoverText(_ detail: String) -> String {
        var parts = detail.components(separatedBy: " · ")
        parts[0] += tr(" 已接手", " took over")
        return parts.joined(separator: " · ")
    }

    var body: some SwiftUI.View {
        switch row.title {
        case "You":
            HStack {
                Spacer(minLength: 36)
                Text(verbatim: row.detail).textSelection(.enabled).padding(.vertical, 11).padding(.horizontal, 15)
                    .background(Color(uiColor: .secondarySystemBackground), in: RoundedRectangle(cornerRadius: 18))
            }
        case "Agent", "Plan":
            Text(verbatim: row.detail).textSelection(.enabled).lineSpacing(5).padding(.vertical, 5)
        case "Reasoning":
            DisclosureGroup(tr("思考过程", "Reasoning")) { Text(verbatim: row.detail) }
                .foregroundStyle(.secondary).font(.callout)
        case "Quoted":
            DisclosureGroup(tr("已带上之前的对话", "Includes the earlier conversation")) {
                VStack(alignment: .leading, spacing: 6) {
                    ForEach(Array(row.detail.components(separatedBy: "\u{1e}").enumerated()), id: \.offset) { _, quote in
                        Text(verbatim: quoteText(quote)).textSelection(.enabled)
                            .frame(maxWidth: .infinity, alignment: .leading)
                    }
                }
            }.foregroundStyle(.secondary).font(.callout)
        case "Takeover":
            HStack(spacing: 10) {
                VStack { Divider() }
                Text(verbatim: takeoverText(row.detail)).multilineTextAlignment(.center).layoutPriority(1)
                VStack { Divider() }
            }.foregroundStyle(.secondary).font(.footnote).padding(.vertical, 10)
        case "EmptyPart":
            Text(tr("这一段没有消息", "No messages in this part")).foregroundStyle(.secondary).font(.callout)
        case "GonePart":
            Text(tr("这一段的记录已经不在了", "The record of this part is gone")).foregroundStyle(.secondary).font(.callout)
        case "Turn":
            if row.detail != "EndTurn" { Text(verbatim: friendly(row.detail)).foregroundStyle(.secondary).font(.footnote) }
        default:
            Text(verbatim: row.detail.components(separatedBy: " · ").map(friendly).joined(separator: " · "))
                .foregroundStyle(.secondary).font(.callout)
        }
    }
}

struct RenameHost: SwiftUI.View {
    let host: Entry
    let save: (String) -> Void
    @State private var name = ""
    @Environment(\.dismiss) var dismiss
    var body: some SwiftUI.View {
        NavigationStack {
            Form {
                TextField(tr("电脑名称","Computer name"), text: $name)
            }.onAppear { name = host.title }
            .navigationTitle(tr("重命名电脑", "Rename computer")).navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) { Button(tr("取消","Cancel")) { dismiss() } }
                ToolbarItem(placement: .confirmationAction) {
                    Button(tr("保存", "Save")) { save(name.trimmingCharacters(in: .whitespacesAndNewlines)) }
                        .disabled(name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || name.count > 64)
                }
            }
        }
    }
}

struct Decision: SwiftUI.View {
    let host: String
    let request: Approval
    let confirm: (String, Operation) -> Void
    @State private var answers: [String: [String]] = [:]
    var body: some SwiftUI.View {
        VStack(alignment: .leading, spacing: 12) {
            Label((request.suggested ? tr("从正文识别 · 可选回复", "Suggested replies") : tr("等待确认", "Needs review")) + " · " + host, systemImage: request.suggested ? "text.bubble" : "checkmark.shield")
                .font(.footnote).foregroundStyle(.indigo)
            if !request.suggested { Text(verbatim: request.title).font(.headline) }
            if !request.detail.isEmpty { Text(verbatim: request.detail).font(.callout).textSelection(.enabled) }
            ForEach(request.permissions, id: \.id) { p in
                let kind = friendly(p.detail)
                let standard = ["Always allow", "Allow once", "Deny", "Reject", kind].contains(p.title)
                Button(standard ? kind : p.title + " · " + kind) {
                    confirm(p.title + " · " + kind, .respond(action: request.id, option: p.id, answers: [:]))
                }.tint(p.detail.hasPrefix("Reject") ? Color.red : Color.indigo)
            }
            ForEach(request.questions, id: \.id) { q in
                Text(verbatim: q.text)
                ForEach(q.choices, id: \.id) { c in
                    let current = answers[q.id] ?? []
                    Button((current.contains(c.id) ? "✓ " : "") + c.title + " " + c.detail) {
                        answers[q.id] = !q.multiple ? [c.id] :
                            current.contains(c.id) ? current.filter { $0 != c.id } : current + [c.id]
                    }
                }
                if q.freeText {
                    TextField(tr("回答","Answer"), text: Binding(get: { answers[q.id]?.first ?? "" }, set: { answers[q.id] = [$0] }))
                        .textFieldStyle(.roundedBorder)
                }
            }
            if !request.questions.isEmpty {
                Button(request.suggested ? tr("发送回复","Send reply") : tr("提交回答","Submit answers")) {
                    confirm(request.suggested ? tr("发送回复？","Send reply?") : tr("提交回答？","Submit answers?"), .respond(action: request.id, option: nil, answers: answers))
                }.disabled(request.suggested && (answers["reply"]?.first ?? "").trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                if request.suggested {
                    Button(tr("忽略","Dismiss")) {
                        confirm(tr("忽略建议？","Dismiss suggestions?"), .dismissReply(action: request.id))
                    }
                }
            }
        }.buttonStyle(.bordered).frame(maxWidth: .infinity, alignment: .leading)
            .padding(16).overlay(RoundedRectangle(cornerRadius: 18).stroke(.quaternary))
    }
}

struct Scanner: UIViewControllerRepresentable {
    let done: (String?) -> Void
    class Coordinator: NSObject, DataScannerViewControllerDelegate {
        var done: ((String?) -> Void)?
        init(_ done: @escaping (String?) -> Void) { self.done = done }
        func dataScanner(_ dataScanner: DataScannerViewController, didAdd addedItems: [RecognizedItem],
                         allItems: [RecognizedItem]) {
            if case .barcode(let item) = addedItems.first, let raw = item.payloadStringValue {
                dataScanner.stopScanning()
                done?(raw)
                done = nil
            }
        }
    }
    func makeCoordinator() -> Coordinator { Coordinator(done) }
    func makeUIViewController(context: Context) -> DataScannerViewController {
        let scanner = DataScannerViewController(recognizedDataTypes: [.barcode(symbologies: [.qr])])
        scanner.delegate = context.coordinator
        DispatchQueue.main.async {
            do { try scanner.startScanning() } catch { done(nil) }
        }
        return scanner
    }
    func updateUIViewController(_ scanner: DataScannerViewController, context: Context) {}
}
