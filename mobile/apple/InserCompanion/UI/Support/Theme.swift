import SwiftUI

/// Couleurs d'Inser (DESIGN.md) : accent Ambre `#f2a14a` sur fond sombre, `#8f5a00` sur fond
/// clair (4,5:1 au moins) ; texte sur accent `#141414` en sombre, blanc en clair.
enum Palette {
    static let accent = Color("AccentColor")
    static let onAccent = Color("OnAccent")
    /// Les niveaux secondaires de SwiftUI s’estompent deux fois dans certains pieds de liste.
    static let supportingText = Color(uiColor: .label).opacity(0.76)
    static let background = Color(uiColor: .systemGroupedBackground)
    static let card = Color(uiColor: .secondarySystemGroupedBackground)
    static let bubble = Color(uiColor: .tertiarySystemGroupedBackground)
}

enum Spacing {
    static let xs: CGFloat = 4
    static let s: CGFloat = 8
    static let m: CGFloat = 12
    static let l: CGFloat = 16
    static let xl: CGFloat = 24
    /// Largeur de lecture confortable sur iPad.
    static let readable: CGFloat = 640
}

enum Metrics {
    /// Rayon des cartes, celui des panneaux Inser (`metrics::PANEL_RADIUS`).
    static let radius: CGFloat = 10
}

struct CardStyle: ViewModifier {
    func body(content: Content) -> some View {
        content
            .padding(Spacing.l)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(Palette.card, in: RoundedRectangle(cornerRadius: Metrics.radius, style: .continuous))
    }
}

extension View {
    func card() -> some View {
        modifier(CardStyle())
    }
}

/// Ligne libellé / valeur qui passe en colonne aux tailles d'accessibilité, sans troncature.
struct InfoRow: View {
    let label: String
    let value: String
    var monospaced = false
    @Environment(\.dynamicTypeSize) private var typeSize

    var body: some View {
        let stacked = typeSize.isAccessibilitySize
        let layout = stacked
            ? AnyLayout(VStackLayout(alignment: .leading, spacing: Spacing.xs))
            : AnyLayout(HStackLayout(alignment: .firstTextBaseline, spacing: Spacing.m))
        layout {
            Text(label)
                .font(.subheadline)
                .foregroundStyle(.secondary)
            if !stacked {
                Spacer(minLength: Spacing.s)
            }
            Text(value)
                .font(monospaced ? .subheadline.monospaced() : .subheadline)
                .multilineTextAlignment(stacked ? .leading : .trailing)
                .fixedSize(horizontal: false, vertical: true)
        }
        .accessibilityElement(children: .combine)
    }
}

/// Bouton principal : fond accent, texte `OnAccent` lisible dans les deux thèmes.
struct PrimaryButtonLabel: View {
    let title: String

    var body: some View {
        Text(title)
            .font(.body.weight(.semibold))
            .multilineTextAlignment(.center)
            .fixedSize(horizontal: false, vertical: true)
            .frame(maxWidth: .infinity)
            .foregroundStyle(Palette.onAccent)
    }
}
