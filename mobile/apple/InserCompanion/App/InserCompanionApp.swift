import SwiftUI

@main
@MainActor
struct InserCompanionApp: App {
    @State private var store: CompanionStore

    init() {
        _store = State(initialValue: CompanionStore.live())
    }

    var body: some Scene {
        WindowGroup {
            RootView(store: store)
                .tint(Palette.accent)
        }
    }
}

/// Aiguillage unique : vierge (association) ou essai. Le retour du second plan revalide
/// l'association et la sélection sans recréer l'écran.
struct RootView: View {
    let store: CompanionStore
    @Environment(\.scenePhase) private var scenePhase
    @State private var wentToBackground = false

    var body: some View {
        Group {
            switch store.mode {
            case .blank:
                PairingView(store: store)
            case .trial(let profile):
                CompanionSplitView(store: store, profile: profile)
            }
        }
        .onAppear { store.start() }
        .onChange(of: scenePhase) { _, phase in
            switch phase {
            case .background:
                wentToBackground = true
            case .active:
                if wentToBackground {
                    wentToBackground = false
                    store.resume()
                }
            default:
                break
            }
        }
    }
}
