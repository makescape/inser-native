import SwiftUI

/// Colonne du fil : uniquement l'instantané autorisé de la session sélectionnée, en lecture.
/// La relecture du diff et la décision arrivent avec MOB-07 ; aucune action d'écriture ici.
struct ThreadColumnView: View {
    let store: CompanionStore

    var body: some View {
        content
            .navigationTitle(store.thread.value?.title ?? tr("thread.title"))
            .navigationBarTitleDisplayMode(.inline)
    }

    @ViewBuilder
    private var content: some View {
        switch store.thread {
        case .idle:
            StateMessageView(
                symbol: "text.bubble",
                title: store.selection.hostId == nil ? tr("thread.idle.no_host.title") : tr("thread.idle.title"),
                message: store.selection.hostId == nil ? tr("thread.idle.no_host.message") : tr("thread.idle.message"),
                identifier: "thread.idle"
            )
        case .loading:
            LoadingStateView(text: tr("thread.loading"), identifier: "thread.loading")
        case .empty:
            StateMessageView(
                symbol: "text.bubble",
                title: tr("thread.empty.title"),
                message: tr("thread.empty.message"),
                identifier: "thread.empty"
            )
        case .failure(let failure):
            FailureStateView(failure: failure, identifier: "thread.failure") { store.retry() }
        case .content(let thread):
            ThreadContentView(thread: thread)
                .refreshable {
                    store.resume()
                    await store.settle()
                }
        }
    }
}

struct ThreadContentView: View {
    let thread: ThreadContent
    @AccessibilityFocusState private var headerFocused: Bool

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: Spacing.l) {
                ThreadHeader(thread: thread)
                    .accessibilityFocused($headerFocused)
                if !thread.complete {
                    Label {
                        Text(tr("thread.incomplete"))
                            .font(.subheadline)
                            .fixedSize(horizontal: false, vertical: true)
                    } icon: {
                        Image(systemName: "clock.arrow.circlepath")
                    }
                    .foregroundStyle(.secondary)
                    .card()
                    .accessibilityElement(children: .combine)
                    .accessibilityIdentifier("thread.incomplete")
                }
                RequestsSection(thread: thread)
                VStack(alignment: .leading, spacing: Spacing.s) {
                    Text(tr("thread.events.title"))
                        .font(.headline)
                        .accessibilityAddTraits(.isHeader)
                        .accessibilityIdentifier("thread.events.title")
                    ForEach(thread.events) { event in
                        EventRow(event: event)
                    }
                }
            }
            .padding(Spacing.l)
            .frame(maxWidth: Spacing.readable, alignment: .leading)
            .frame(maxWidth: .infinity)
        }
        .background(Palette.background)
        .onAppear { headerFocused = true }
    }
}

/// Avant tout contenu : hôte (libellé et identifiant), projet, session, tour et droits.
struct ThreadHeader: View {
    let thread: ThreadContent

    var body: some View {
        VStack(alignment: .leading, spacing: Spacing.s) {
            Text(thread.host.label)
                .font(.title2.weight(.bold))
                .fixedSize(horizontal: false, vertical: true)
                .accessibilityAddTraits(.isHeader)
            Text(thread.host.id)
                .font(.footnote.monospaced())
                .foregroundStyle(.secondary)
            Divider()
            InfoRow(label: tr("thread.project"), value: trFormat("thread.id_pair", thread.projectLabel, thread.projectId))
            InfoRow(label: tr("thread.session"), value: trFormat("thread.id_pair", thread.title, thread.sessionId))
            InfoRow(label: tr("thread.state"), value: SessionStateText.label(thread.state))
            InfoRow(label: tr("thread.turn"), value: "\(thread.turn)")
            InfoRow(label: tr("thread.access"), value: accessList)
        }
        .card()
        .accessibilityElement(children: .combine)
        .accessibilityIdentifier("thread.header")
    }

    private var accessList: String {
        let names = thread.capabilities.map { $0.localizedName }
        return names.isEmpty ? tr("thread.access.none") : ListFormatter.localizedString(byJoining: names)
    }
}

struct RequestsSection: View {
    let thread: ThreadContent

    var body: some View {
        VStack(alignment: .leading, spacing: Spacing.s) {
            Text(trFormat("thread.requests.title", thread.active.count))
                .font(.headline)
                .accessibilityAddTraits(.isHeader)
            if thread.active.isEmpty {
                Text(tr("thread.requests.none"))
                    .font(.subheadline)
                    .foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
            } else {
                ForEach(thread.active, id: \.requestId) { request in
                    Label {
                        Text(trFormat("thread.request.row", request.requestId, request.revision, request.turn))
                            .font(.subheadline.weight(.semibold))
                            .fixedSize(horizontal: false, vertical: true)
                    } icon: {
                        Image(systemName: "hand.raised.fill")
                            .foregroundStyle(Palette.accent)
                    }
                    .accessibilityElement(children: .combine)
                    .accessibilityIdentifier("thread.request.\(request.requestId)")
                }
                Text(thread.capabilities.contains(.decisionOnce) ? tr("thread.requests.decision_later") : tr("thread.requests.read_only"))
                    .font(.footnote)
                    .foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
            }
        }
        .card()
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("thread.requests")
    }
}

struct EventRow: View {
    let event: Event

    var body: some View {
        Group {
            switch event.kind {
            case "turn.started":
                HStack(spacing: Spacing.s) {
                    line
                    Text(trFormat("thread.event.turn", event.turn ?? 0))
                        .font(.caption.weight(.semibold))
                        .foregroundStyle(.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                    line
                }
                .padding(.vertical, Spacing.xs)
            case "message":
                Text(event.text ?? "")
                    .font(.body)
                    .fixedSize(horizontal: false, vertical: true)
                    .padding(Spacing.m)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .background(Palette.bubble, in: RoundedRectangle(cornerRadius: Metrics.radius, style: .continuous))
            default:
                Label {
                    Text(requestText)
                        .font(.subheadline)
                        .fixedSize(horizontal: false, vertical: true)
                } icon: {
                    Image(systemName: requestSymbol)
                        .foregroundStyle(event.kind == "request.opened" ? Palette.accent : Color.secondary)
                }
                .foregroundStyle(.secondary)
            }
        }
        .accessibilityElement(children: .combine)
        .accessibilityIdentifier("thread.event.\(event.seq)")
    }

    private var line: some View {
        Rectangle()
            .fill(Color(uiColor: .separator))
            .frame(height: 1)
            .accessibilityHidden(true)
    }

    private var requestText: String {
        let id = event.requestId ?? "?"
        switch event.kind {
        case "request.opened": return trFormat("thread.event.request_opened", id, event.revision ?? 0)
        case "request.revised": return trFormat("thread.event.request_revised", id, event.revision ?? 0)
        case "request.resolved": return trFormat("thread.event.request_resolved", id)
        case "request.expired": return trFormat("thread.event.request_expired", id)
        case "request.cancelled": return trFormat("thread.event.request_cancelled", id)
        default: return trFormat("thread.event.other", event.kind)
        }
    }

    private var requestSymbol: String {
        switch event.kind {
        case "request.opened": return "hand.raised"
        case "request.revised": return "pencil"
        case "request.resolved": return "checkmark.circle"
        case "request.expired": return "clock"
        default: return "circle"
        }
    }
}
