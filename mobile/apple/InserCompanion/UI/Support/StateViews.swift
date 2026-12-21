import SwiftUI

/// État plein écran (vide, refus, indisponible). Le titre reçoit le focus VoiceOver à
/// l'apparition : l'utilisateur entend d'abord ce qui a changé.
struct StateMessageView: View {
    let symbol: String
    let title: String
    let message: String
    let identifier: String
    var actionTitle: String?
    var action: (() -> Void)?
    @AccessibilityFocusState private var titleFocused: Bool

    var body: some View {
        ScrollView {
            VStack(spacing: Spacing.m) {
                Image(systemName: symbol)
                    .font(.largeTitle)
                    .foregroundStyle(.secondary)
                    .accessibilityHidden(true)
                Text(title)
                    .font(.title3.weight(.semibold))
                    .multilineTextAlignment(.center)
                    .fixedSize(horizontal: false, vertical: true)
                    .accessibilityAddTraits(.isHeader)
                    .accessibilityFocused($titleFocused)
                    .accessibilityIdentifier("\(identifier).title")
                Text(message)
                    .font(.body)
                    .foregroundStyle(.secondary)
                    .multilineTextAlignment(.center)
                    .fixedSize(horizontal: false, vertical: true)
                    .accessibilityIdentifier("\(identifier).message")
                if let actionTitle, let action {
                    Button(action: action) {
                        Text(actionTitle)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                    .buttonStyle(.bordered)
                    .padding(.top, Spacing.s)
                    .accessibilityIdentifier("\(identifier).action")
                }
            }
            .frame(maxWidth: 480)
            .padding(Spacing.xl)
            .frame(maxWidth: .infinity)
        }
        .background(Palette.background)
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier(identifier)
        .onAppear { titleFocused = true }
    }
}

struct LoadingStateView: View {
    let text: String
    let identifier: String

    var body: some View {
        VStack(spacing: Spacing.m) {
            ProgressView()
                .accessibilityHidden(true)
            Text(text)
                .font(.body)
                .foregroundStyle(.secondary)
                .multilineTextAlignment(.center)
                .fixedSize(horizontal: false, vertical: true)
        }
        .padding(Spacing.xl)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(Palette.background)
        .accessibilityElement(children: .combine)
        .accessibilityIdentifier(identifier)
    }
}

struct FailureStateView: View {
    let failure: Failure
    let identifier: String
    let retry: () -> Void

    var body: some View {
        StateMessageView(
            symbol: failure.symbol,
            title: failure.title,
            message: failure.message,
            identifier: identifier,
            actionTitle: failure.isTransient ? tr("action.retry") : nil,
            action: failure.isTransient ? retry : nil
        )
    }
}

/// Avis non bloquant (sélection retirée, purge après révocation).
struct NoticeBanner: View {
    let notice: Notice
    let dismiss: () -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: Spacing.s) {
            Label {
                Text(notice.text)
                    .font(.subheadline)
                    .fixedSize(horizontal: false, vertical: true)
            } icon: {
                Image(systemName: "info.circle")
                    .foregroundStyle(Palette.accent)
            }
            .accessibilityElement(children: .combine)
            .accessibilityIdentifier("notice.text")
            Button(tr("action.dismiss"), action: dismiss)
                .font(.subheadline.weight(.semibold))
                .accessibilityIdentifier("notice.dismiss")
        }
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("notice")
    }
}
