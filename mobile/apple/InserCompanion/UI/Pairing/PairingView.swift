import SwiftUI

/// Démarrage vierge : aucun hôte associé, aucune donnée. L'association réelle relève de MOB-02 ;
/// l'essai synthétique ne s'ouvre que sur action délibérée et reste identifié comme tel.
struct PairingView: View {
    let store: CompanionStore
    @State private var showsProfiles = false
    @AccessibilityFocusState private var titleFocused: Bool

    var body: some View {
        NavigationStack {
            ScrollView {
                VStack(alignment: .leading, spacing: Spacing.xl) {
                    header
                    if let notice = store.notice {
                        NoticeBanner(notice: notice) { store.dismissNotice() }
                            .card()
                    }
                    pairingCard
                    trialCard
                }
                .padding(Spacing.l)
                .frame(maxWidth: Spacing.readable)
                .frame(maxWidth: .infinity)
            }
            .background(Palette.background)
            .navigationTitle(tr("app.name"))
            .navigationBarTitleDisplayMode(.inline)
        }
        .onAppear { titleFocused = true }
    }

    private var header: some View {
        VStack(alignment: .leading, spacing: Spacing.s) {
            Text(tr("pairing.title"))
                .font(.largeTitle.weight(.bold))
                .fixedSize(horizontal: false, vertical: true)
                .accessibilityAddTraits(.isHeader)
                .accessibilityFocused($titleFocused)
                .accessibilityIdentifier("pairing.title")
            Text(tr("pairing.subtitle"))
                .font(.body)
                .foregroundStyle(.secondary)
                .fixedSize(horizontal: false, vertical: true)
        }
    }

    private var pairingCard: some View {
        VStack(alignment: .leading, spacing: Spacing.m) {
            Label {
                Text(tr("pairing.state.unpaired"))
                    .font(.headline)
                    .fixedSize(horizontal: false, vertical: true)
            } icon: {
                Image(systemName: "link.badge.plus")
                    .foregroundStyle(Palette.accent)
            }
            Text(tr("pairing.how"))
                .font(.subheadline)
                .fixedSize(horizontal: false, vertical: true)
            Label {
                Text(tr("pairing.unavailable"))
                    .font(.footnote)
                    .fixedSize(horizontal: false, vertical: true)
            } icon: {
                Image(systemName: "clock")
            }
            .foregroundStyle(.secondary)
        }
        .card()
        .accessibilityElement(children: .combine)
        .accessibilityIdentifier("pairing.state")
    }

    private var trialCard: some View {
        VStack(alignment: .leading, spacing: Spacing.m) {
            Label {
                Text(tr("trial.title"))
                    .font(.headline)
                    .fixedSize(horizontal: false, vertical: true)
            } icon: {
                Image(systemName: "flask")
                    .foregroundStyle(Palette.accent)
            }
            .accessibilityAddTraits(.isHeader)
            Text(tr("trial.explanation"))
                .font(.subheadline)
                .foregroundStyle(.secondary)
                .fixedSize(horizontal: false, vertical: true)
            if showsProfiles {
                profileList
            } else {
                Button {
                    store.prepareTrial()
                    showsProfiles = true
                } label: {
                    PrimaryButtonLabel(title: tr("trial.open"))
                }
                .buttonStyle(.borderedProminent)
                .controlSize(.large)
                .accessibilityIdentifier("pairing.trial.open")
            }
        }
        .card()
    }

    @ViewBuilder
    private var profileList: some View {
        switch store.profiles {
        case .content(let profiles):
            VStack(alignment: .leading, spacing: Spacing.s) {
                Text(tr("trial.choose_device"))
                    .font(.subheadline.weight(.semibold))
                    .accessibilityAddTraits(.isHeader)
                ForEach(profiles) { profile in
                    ProfileButton(profile: profile) { store.openTrial(profile) }
                }
            }
        case .failure(let failure):
            Text(failure.message)
                .font(.subheadline)
                .foregroundStyle(.secondary)
                .fixedSize(horizontal: false, vertical: true)
                .accessibilityIdentifier("pairing.trial.failure")
        case .idle, .loading, .empty:
            ProgressView()
        }
    }
}

private struct ProfileButton: View {
    let profile: TrialProfile
    let action: () -> Void

    var body: some View {
        Button(action: action) {
            VStack(alignment: .leading, spacing: Spacing.xs) {
                Text(profile.device)
                    .font(.body.monospaced().weight(.semibold))
                Text(trFormat("trial.profile.detail", profile.account, profile.localizedForm))
                    .font(.footnote)
                    .foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(.vertical, Spacing.xs)
        }
        .buttonStyle(.bordered)
        .accessibilityElement(children: .combine)
        .accessibilityLabel(trFormat("trial.profile.a11y", profile.device, profile.account, profile.localizedForm))
        .accessibilityAddTraits(.isButton)
        .accessibilityIdentifier("pairing.profile.\(profile.device)")
    }
}
