import SwiftUI

/// Colonne des sessions de l'hôte sélectionné : chargement, liste vide, contenu, refus et
/// hôte indisponible sont des états distincts.
struct SessionColumnView: View {
    @Bindable var store: CompanionStore

    var body: some View {
        content
            .navigationTitle(title)
            .navigationBarTitleDisplayMode(.inline)
    }

    private var title: String {
        store.selectedHost?.label ?? tr("sessions.title")
    }

    @ViewBuilder
    private var content: some View {
        switch store.sessions {
        case .idle:
            StateMessageView(
                symbol: "server.rack",
                title: tr("sessions.idle.title"),
                message: tr("sessions.idle.message"),
                identifier: "sessions.idle"
            )
        case .loading:
            LoadingStateView(text: tr("sessions.loading"), identifier: "sessions.loading")
        case .empty:
            StateMessageView(
                symbol: "tray",
                title: tr("sessions.empty.title"),
                message: tr("sessions.empty.message"),
                identifier: "sessions.empty"
            )
        case .failure(let failure):
            FailureStateView(failure: failure, identifier: "sessions.failure") { store.retry() }
        case .content(let sessions):
            SessionList(store: store, sessions: sessions)
        }
    }
}

private struct ProjectGroup: Identifiable {
    let id: String
    let label: String
    let sessions: [SessionView]
}

struct SessionList: View {
    @Bindable var store: CompanionStore
    let sessions: [SessionView]

    var body: some View {
        List(selection: $store.sessionSelection) {
            if let host = store.selectedHost {
                Section {
                    HostSummary(info: host)
                }
            }
            ForEach(groups) { group in
                Section {
                    ForEach(group.sessions) { session in
                        SessionRow(session: session)
                            .tag(Optional(session.sessionId))
                    }
                } header: {
                    Text(trFormat("sessions.project_header", group.label, group.id))
                        .accessibilityAddTraits(.isHeader)
                }
            }
        }
        .listStyle(.insetGrouped)
        .refreshable {
            store.resume()
            await store.settle()
        }
        .accessibilityIdentifier("sessions.list")
    }

    /// Regroupement par projet dans l'ordre de l'hôte. Les identifiants ne valent que pour
    /// cet hôte : toutes les sessions ici portent le même `hostId`.
    private var groups: [ProjectGroup] {
        var order: [String] = []
        var byProject: [String: [SessionView]] = [:]
        var labels: [String: String] = [:]
        for session in sessions {
            if byProject[session.projectId] == nil {
                order.append(session.projectId)
                labels[session.projectId] = session.projectLabel
            }
            byProject[session.projectId, default: []].append(session)
        }
        return order.map { id in
            ProjectGroup(id: id, label: labels[id] ?? "", sessions: byProject[id] ?? [])
        }
    }
}

/// En-tête de la colonne : libellé et identifiant stable de l'hôte, et ses droits effectifs.
struct HostSummary: View {
    let info: HostInfo

    var body: some View {
        VStack(alignment: .leading, spacing: Spacing.xs) {
            Text(info.label)
                .font(.headline)
                .fixedSize(horizontal: false, vertical: true)
            Text(info.hello.host.id)
                .font(.caption.monospaced())
                .foregroundStyle(.secondary)
            Text(info.accessSummary)
                .font(.subheadline)
                .foregroundStyle(.secondary)
                .fixedSize(horizontal: false, vertical: true)
        }
        .padding(.vertical, Spacing.xs)
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(trFormat("host.a11y", info.label, info.hello.host.id))
        .accessibilityValue(info.accessSummary)
        .accessibilityAddTraits(.isHeader)
        .accessibilityIdentifier("sessions.header")
    }
}

struct SessionRow: View {
    let session: SessionView

    var body: some View {
        VStack(alignment: .leading, spacing: Spacing.xs) {
            Text(session.title)
                .font(.headline)
                .fixedSize(horizontal: false, vertical: true)
            Text(details)
                .font(.subheadline)
                .foregroundStyle(.secondary)
                .fixedSize(horizontal: false, vertical: true)
            if session.activeRequests > 0 {
                Label {
                    Text(pending)
                        .font(.subheadline.weight(.semibold))
                        .fixedSize(horizontal: false, vertical: true)
                } icon: {
                    Image(systemName: "hand.raised.fill")
                }
                .foregroundStyle(Palette.accent)
            }
        }
        .padding(.vertical, Spacing.xs)
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(session.title)
        .accessibilityValue(session.activeRequests > 0 ? "\(details), \(pending)" : details)
        .accessibilityAddTraits(.isButton)
        .accessibilityIdentifier("session.row.\(session.hostId).\(session.sessionId)")
    }

    private var details: String {
        trFormat("session.details", SessionStateText.label(session.state), session.turn)
    }

    private var pending: String {
        trFormat("session.pending", session.activeRequests)
    }
}
