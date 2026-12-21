import SwiftUI

/// La sélection reste dans le store lors du passage en fenêtre étroite.
/// En largeur régulière, deux colonnes laissent la liste des hôtes accessible
/// même sur un iPad en portrait, où une troisième colonne serait masquée.
struct CompanionSplitView: View {
    @Bindable var store: CompanionStore
    let profile: TrialProfile
    @Environment(\.dynamicTypeSize) private var textSize
    @Environment(\.horizontalSizeClass) private var width
    @State private var visibility: NavigationSplitViewVisibility = .all
    @State private var compactColumn: NavigationSplitViewColumn = .sidebar

    var body: some View {
        if textSize.isAccessibilitySize {
            // Les identifiants et droits ne tiennent plus dans une colonne latérale étroite.
            // Le retour natif retire uniquement le dernier niveau de la sélection courante.
            NavigationStack(path: path) {
                HostListView(store: store, profile: profile)
                    .navigationDestination(for: Route.self) { route in
                        switch route {
                        case .sessions:
                            SessionColumnView(store: store)
                        case .thread:
                            ThreadColumnView(store: store)
                        }
                    }
            }
        } else if width == .regular {
            NavigationSplitView(columnVisibility: $visibility) {
                if store.selection.hostId == nil {
                    HostListView(store: store, profile: profile)
                } else {
                    SessionColumnView(store: store)
                        .toolbar {
                            ToolbarItem(placement: .topBarLeading) {
                                Button {
                                    store.selectHost(nil)
                                } label: {
                                    Label(tr("hosts.title"), systemImage: "chevron.backward")
                                }
                                .accessibilityIdentifier("hosts.back")
                            }
                            ToolbarItem(placement: .topBarTrailing) {
                                TrialMenu(store: store)
                            }
                        }
                }
            } detail: {
                ThreadColumnView(store: store)
            }
            .navigationSplitViewStyle(.balanced)
        } else {
            NavigationSplitView(columnVisibility: $visibility, preferredCompactColumn: $compactColumn) {
                HostListView(store: store, profile: profile)
            } content: {
                SessionColumnView(store: store)
            } detail: {
                ThreadColumnView(store: store)
            }
            .onAppear { compactColumn = Self.column(for: store.selection) }
            .onChange(of: store.selection) { _, selection in
                compactColumn = Self.column(for: selection)
            }
        }
    }

    private enum Route: Hashable {
        case sessions(String)
        case thread(String, String)
    }

    private var path: Binding<[Route]> {
        Binding {
            guard let host = store.selection.hostId else { return [] }
            var current: [Route] = [.sessions(host)]
            if let session = store.selection.sessionId { current.append(.thread(host, session)) }
            return current
        } set: { updated in
            if updated.isEmpty {
                store.selectHost(nil)
            } else if let host = store.selection.hostId, updated == [.sessions(host)] {
                store.selectSession(nil)
            }
        }
    }

    static func column(for selection: Selection) -> NavigationSplitViewColumn {
        if selection.sessionId != nil { return .detail }
        if selection.hostId != nil { return .content }
        return .sidebar
    }
}

// MARK: - Hôtes

struct HostListView: View {
    @Environment(\.dynamicTypeSize) private var textSize
    @Bindable var store: CompanionStore
    let profile: TrialProfile

    var body: some View {
        List(selection: $store.hostSelection) {
            Section {
                TrialBadge(profile: profile, compact: textSize.isAccessibilitySize)
            }
            if let notice = store.notice {
                Section {
                    NoticeBanner(notice: notice) { store.dismissNotice() }
                }
            }
            Section {
                ForEach(store.hosts) { entry in
                    HostRow(entry: entry)
                        .tag(Optional(entry.id))
                }
            } header: {
                Text(tr("hosts.section"))
                    .foregroundStyle(Palette.supportingText)
                    .accessibilityAddTraits(.isHeader)
            } footer: {
                Text(tr("hosts.footer"))
                    .foregroundStyle(Palette.supportingText)
                    .fixedSize(horizontal: false, vertical: true)
            }
            if textSize.isAccessibilitySize {
                Section {
                    TrialDetails(profile: profile)
                }
            }
        }
        .listStyle(.insetGrouped)
        .accessibilityIdentifier("hosts.list")
        .navigationTitle(tr("hosts.title"))
        .toolbarBackground(Palette.background, for: .navigationBar)
        .toolbarBackground(.visible, for: .navigationBar)
        .toolbar {
            ToolbarItem(placement: .topBarTrailing) {
                TrialMenu(store: store)
            }
        }
        .refreshable {
            store.resume()
            await store.settle()
        }
    }
}

struct TrialBadge: View {
    let profile: TrialProfile
    let compact: Bool

    var body: some View {
        VStack(alignment: .leading, spacing: Spacing.xs) {
            Group {
                if compact {
                    Text(tr("trial.badge"))
                } else {
                    Label(tr("trial.badge"), systemImage: "flask")
                }
            }
            .font(.subheadline.weight(.semibold))
            .foregroundStyle(Palette.accent)
            .fixedSize(horizontal: false, vertical: true)
            if !compact {
                TrialDetails(profile: profile)
            }
        }
        .padding(.vertical, Spacing.xs)
        .accessibilityElement(children: .combine)
        .accessibilityIdentifier("trial.badge")
    }
}

/// En très grands caractères, garder l’indicateur d’essai avant les hôtes et
/// présenter ses détails après la liste pour que la première ligne reste visible.
private struct TrialDetails: View {
    let profile: TrialProfile

    var body: some View {
        VStack(alignment: .leading, spacing: Spacing.xs) {
            Text(trFormat("trial.profile.detail", profile.account, profile.localizedForm))
                .font(.footnote)
                .foregroundStyle(Palette.supportingText)
                .fixedSize(horizontal: false, vertical: true)
            Text(profile.device)
                .font(.footnote.monospaced())
                .foregroundStyle(Palette.supportingText)
            Text(tr("trial.disclaimer"))
                .font(.footnote)
                .foregroundStyle(Palette.supportingText)
                .fixedSize(horizontal: false, vertical: true)
        }
        .accessibilityElement(children: .combine)
    }
}

struct HostRow: View {
    let entry: HostEntry

    var body: some View {
        VStack(alignment: .leading, spacing: Spacing.xs) {
            Text(title)
                .font(.headline)
                .fixedSize(horizontal: false, vertical: true)
            Text(entry.id)
                .font(.caption.monospaced())
                .foregroundStyle(Palette.supportingText)
            HStack(alignment: .firstTextBaseline, spacing: Spacing.xs) {
                Image(systemName: statusSymbol)
                    .foregroundStyle(statusTint)
                    .accessibilityHidden(true)
                Text(status)
                    .font(.subheadline)
                    .foregroundStyle(Palette.supportingText)
                    .fixedSize(horizontal: false, vertical: true)
            }
        }
        .padding(.vertical, Spacing.xs)
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(trFormat("host.a11y", title, entry.id))
        .accessibilityValue(status)
        .accessibilityAddTraits(.isButton)
        .accessibilityIdentifier("host.row.\(entry.id)")
    }

    /// Le libellé n'est connu qu'après un `mobile_hello` accepté ; il peut être homonyme,
    /// l'identifiant stable est donc toujours affiché et lu.
    private var title: String {
        entry.state.value?.label ?? tr("host.unknown_label")
    }

    private var status: String {
        switch entry.state {
        case .idle, .loading: return tr("host.status.loading")
        case .empty: return tr("host.status.loading")
        case .content(let info): return info.accessSummary
        case .failure(let failure): return failure.title
        }
    }

    private var statusSymbol: String {
        switch entry.state {
        case .content(let info): return info.canDecide ? "checkmark.seal" : "eye"
        case .failure(let failure): return failure.symbol
        default: return "ellipsis"
        }
    }

    private var statusTint: Color {
        switch entry.state {
        case .content: return Palette.accent
        default: return .secondary
        }
    }
}

struct TrialMenu: View {
    let store: CompanionStore

    var body: some View {
        Menu {
            Button {
                store.resume()
            } label: {
                Label(tr("action.refresh"), systemImage: "arrow.clockwise")
            }
            .accessibilityIdentifier("trial.menu.refresh")
            Section(tr("trial.conditions")) {
                ForEach(store.hostIds, id: \.self) { hostId in
                    conditionButton(
                        title: trFormat("trial.condition.unreachable", hostId),
                        isOn: store.conditions.unreachable.contains(hostId),
                        identifier: "trial.condition.unreachable.\(hostId)"
                    ) {
                        var next = store.conditions
                        if next.unreachable.contains(hostId) {
                            next.unreachable.remove(hostId)
                        } else {
                            next.unreachable.insert(hostId)
                        }
                        store.setConditions(next)
                    }
                    conditionButton(
                        title: trFormat("trial.condition.empty", hostId),
                        isOn: store.conditions.withoutSessions.contains(hostId),
                        identifier: "trial.condition.empty.\(hostId)"
                    ) {
                        var next = store.conditions
                        if next.withoutSessions.contains(hostId) {
                            next.withoutSessions.remove(hostId)
                        } else {
                            next.withoutSessions.insert(hostId)
                        }
                        store.setConditions(next)
                    }
                }
            }
            Button(role: .destructive) {
                store.leaveTrial()
            } label: {
                Label(tr("trial.leave"), systemImage: "xmark.circle")
            }
            .accessibilityIdentifier("trial.menu.leave")
        } label: {
            Label(tr("trial.menu"), systemImage: "slider.horizontal.3")
        }
        .accessibilityIdentifier("trial.menu")
    }

    private func conditionButton(title: String, isOn: Bool, identifier: String, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            if isOn {
                Label(title, systemImage: "checkmark")
            } else {
                Text(title)
            }
        }
        .accessibilityValue(isOn ? tr("a11y.on") : tr("a11y.off"))
        .accessibilityIdentifier(identifier)
    }
}
