import SwiftUI

struct PickerView: View {
    var count = 0
    var send: ((Pane) async throws -> String)?
    var close: (() -> Void)?
    @State private var panes: [Pane] = []
    @State private var loading = true
    @State private var failure: String?
    @State private var query = ""
    @State private var active: Pane?
    @State private var receipt: String?

    @State private var paired = Bridge.shared.paired
    @State private var code = ""

    private var cleanCode: String { code.uppercased().filter { $0.isHexDigit } }

    private func pair() async {
        loading = true
        failure = nil
        do {
            try await Bridge.shared.pair(code: cleanCode)
            code = ""
            paired = true
            await refresh()
        } catch {
            failure = error.localizedDescription
            loading = false
        }
    }

    private func refresh() async {
        failure = nil
        loading = true
        defer { loading = false }
        guard paired else { return }
        do { panes = try await Bridge.shared.panes() }
        catch { failure = error.localizedDescription; paired = Bridge.shared.paired }
    }

    private func select(_ pane: Pane) {
        guard let send, active == nil else { return }
        active = pane
        Task {
            do {
                receipt = try await send(pane)
                try? await Task.sleep(for: .seconds(1.6))
                close?()
            } catch {
                active = nil
                failure = error.localizedDescription
            }
        }
    }

    var body: some View {
        NavigationStack {
            Group {
                if !paired {
                    Form {
                        Section("Pair this device") {
                            Text("Run rexdrop-pair on your Mac. Enter the single-use code while connected to your home network or Tailscale.")
                            TextField("Pairing code", text: $code)
                                .font(.body.monospaced()).autocorrectionDisabled()
                                .textInputAutocapitalization(.characters)
                            Button("Pair and load sessions") { Task { await pair() } }
                                .disabled(cleanCode.count != 16 || loading)
                            if let failure { Text(failure).foregroundStyle(.red) }
                        }
                    }
                } else if let active {
                    VStack(spacing: 16) {
                        if receipt == nil { ProgressView().controlSize(.large) }
                        else { Image(systemName: "checkmark.circle.fill").font(.largeTitle).foregroundStyle(.mint) }
                        Text(receipt ?? "Sending…").font(.headline)
                        Text(active.host + " · " + active.name).foregroundStyle(.secondary)
                    }.multilineTextAlignment(.center).padding()
                } else if loading && panes.isEmpty {
                    ProgressView("Finding sessions…")
                } else if let failure {
                    ContentUnavailableView {
                        Label("Couldn’t connect or send", systemImage: "network.slash")
                    } description: {
                        Text("\(failure)\nConnect to home Wi-Fi or Tailscale and try again.")
                    } actions: {
                        Button("Reload sessions") { Task { await refresh() } }.buttonStyle(.borderedProminent)
                    }
                } else {
                    List {
                        if send == nil {
                            Section {
                                Label("Connected to your relay", systemImage: "checkmark.circle.fill")
                                    .foregroundStyle(.green)
                                Text("In Photos or Files, tap Share, choose Rex, then tap a session. Add Rex to Favorites in More → Edit.")
                            }
                        }
                        Section(send == nil ? "Live Codex panes" : "Send \(count) item\(count == 1 ? "" : "s") to") {
                            if panes.isEmpty { Text("No active Codex sessions. Pull down to refresh.").foregroundStyle(.secondary) }
                            ForEach(panes.filter { query.isEmpty || $0.name.localizedCaseInsensitiveContains(query) || $0.host.localizedCaseInsensitiveContains(query) }) { pane in
                                Button { select(pane) } label: {
                                    HStack(spacing: 12) {
                                        Image(systemName: "terminal.fill").foregroundStyle(.indigo)
                                        VStack(alignment: .leading, spacing: 3) {
                                            Text(pane.name).font(.body.weight(.medium)).foregroundStyle(.primary)
                                            Text(pane.host + " · " + pane.state.capitalized).font(.caption).foregroundStyle(.secondary)
                                        }
                                        Spacer()
                                        if send != nil { Image(systemName: "arrow.up.circle.fill").font(.title2).foregroundStyle(.indigo) }
                                    }.padding(.vertical, 4).contentShape(Rectangle())
                                }.buttonStyle(.plain).disabled(send == nil)
                            }
                        }
                        Section { Text("Files wait for an empty prompt. You decide when to submit.").font(.footnote).foregroundStyle(.secondary) }
                    }
                    .searchable(text: $query, prompt: "Find a session")
                    .refreshable { await refresh() }
                }
            }
            .navigationTitle(send == nil ? "RexDrop" : "Send to Rex")
            .toolbar {
                if let close, active == nil {
                    ToolbarItem(placement: .cancellationAction) { Button("Cancel", action: close) }
                }
            }
        }.tint(.indigo).task { await refresh() }
    }
}
