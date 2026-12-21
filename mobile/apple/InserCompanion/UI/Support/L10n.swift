import Foundation

/// Libellé du catalogue `Localizable.xcstrings` (anglais source, français traduit).
/// Les clés sont toujours écrites en littéral pour que le test du catalogue les retrouve.
func tr(_ key: String) -> String {
    NSLocalizedString(key, tableName: nil, bundle: .main, value: key, comment: "")
}

/// Libellé avec paramètres (`%@`, `%lld`), formaté dans la langue courante.
func trFormat(_ key: String, _ arguments: CVarArg...) -> String {
    String(format: tr(key), locale: Locale.current, arguments: arguments)
}

extension Capability {
    var localizedName: String {
        switch self {
        case .sessionsRead: return tr("capability.sessions_read")
        case .threadRead: return tr("capability.thread_read")
        case .diffRead: return tr("capability.diff_read")
        case .decisionOnce: return tr("capability.decision_once")
        }
    }
}

extension HostInfo {
    /// Résumé des droits : la décision n'est jamais promise si elle n'est pas effective.
    var accessSummary: String {
        if canDecide { return tr("host.access.decide") }
        if capabilities.contains(.threadRead) { return tr("host.access.read_only") }
        return tr("host.access.list_only")
    }
}

extension TrialProfile {
    var localizedForm: String {
        switch form {
        case "phone": return tr("profile.form.phone")
        case "tablet": return tr("profile.form.tablet")
        default: return tr("profile.form.other")
        }
    }
}

enum SessionStateText {
    static func label(_ state: String) -> String {
        switch state {
        case "waiting": return tr("session.state.waiting")
        case "idle": return tr("session.state.idle")
        case "running": return tr("session.state.running")
        default: return tr("session.state.other")
        }
    }
}

extension Failure {
    var symbol: String {
        switch self {
        case .notPaired: return "link.badge.plus"
        case .grantExpired: return "clock.badge.exclamationmark"
        case .revoked: return "hand.raised.slash"
        case .incompatible: return "arrow.triangle.2.circlepath"
        case .capabilityMissing: return "lock"
        case .notFound: return "questionmark.folder"
        case .unreachable: return "wifi.exclamationmark"
        case .inconsistent, .unknown: return "exclamationmark.triangle"
        case .contractUnavailable: return "doc.badge.ellipsis"
        }
    }

    var title: String {
        switch self {
        case .notPaired: return tr("failure.not_paired.title")
        case .grantExpired: return tr("failure.grant_expired.title")
        case .revoked: return tr("failure.revoked.title")
        case .incompatible: return tr("failure.incompatible.title")
        case .capabilityMissing: return tr("failure.capability_missing.title")
        case .notFound: return tr("failure.not_found.title")
        case .unreachable: return tr("failure.unreachable.title")
        case .inconsistent: return tr("failure.inconsistent.title")
        case .unknown: return tr("failure.unknown.title")
        case .contractUnavailable: return tr("failure.contract_unavailable.title")
        }
    }

    var message: String {
        switch self {
        case .notPaired: return tr("failure.not_paired.message")
        case .grantExpired: return tr("failure.grant_expired.message")
        case .revoked: return tr("failure.revoked.message")
        case .incompatible: return trFormat("failure.incompatible.message", MobileContract.version)
        case .capabilityMissing(let capability):
            if let capability {
                return trFormat("failure.capability_missing.message", capability.localizedName)
            }
            return tr("failure.capability_missing.generic")
        case .notFound: return tr("failure.not_found.message")
        case .unreachable: return tr("failure.unreachable.message")
        case .inconsistent: return tr("failure.inconsistent.message")
        case .unknown: return tr("failure.unknown.message")
        case .contractUnavailable: return tr("failure.contract_unavailable.message")
        }
    }
}

extension Notice {
    var text: String {
        switch self {
        case .selectionDropped(let failure): return trFormat("notice.selection_dropped", failure.title)
        case .sessionDropped: return tr("notice.session_dropped")
        case .purged(let hostId): return trFormat("notice.purged", hostId)
        case .contractUnavailable: return tr("failure.contract_unavailable.message")
        }
    }
}
