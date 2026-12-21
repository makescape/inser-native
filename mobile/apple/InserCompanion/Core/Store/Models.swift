import Foundation

/// Un appareil synthétique de l'essai : identifiant et compte opaques de `fixtures.json`.
struct TrialProfile: Codable, Equatable, Hashable, Sendable, Identifiable {
    let device: String
    let account: String
    /// `phone` ou `tablet` : forme déclarée de l'appareil, indépendante du simulateur.
    let form: String

    var id: String { device }
}

/// La seule sélection de l'application. Les identifiants de projet et de session ne valent
/// qu'avec leur hôte : ils ne sont jamais lus sans `hostId`.
struct Selection: Codable, Equatable, Sendable {
    var hostId: String?
    var projectId: String?
    var sessionId: String?
}

/// Ce qui survit à une relance : identifiants opaques seulement, jamais le fil ni un libellé.
struct SavedState: Codable, Equatable, Sendable {
    var version = 1
    var device: String
    var account: String
    var selection: Selection
}

protocol StatePersistence: AnyObject {
    func load() -> SavedState?
    func save(_ state: SavedState)
    func clear()
}

final class DefaultsPersistence: StatePersistence {
    static let key = "lab.inser.companion.state.v1"
    private let defaults: UserDefaults

    init(defaults: UserDefaults = .standard) {
        self.defaults = defaults
    }

    func load() -> SavedState? {
        guard let data = defaults.data(forKey: Self.key),
              let state = try? JSONDecoder().decode(SavedState.self, from: data),
              state.version == 1
        else { return nil }
        return state
    }

    func save(_ state: SavedState) {
        if let data = try? JSONEncoder().encode(state) {
            defaults.set(data, forKey: Self.key)
        }
    }

    func clear() {
        defaults.removeObject(forKey: Self.key)
    }
}

final class MemoryPersistence: StatePersistence {
    var state: SavedState?

    init(_ state: SavedState? = nil) {
        self.state = state
    }

    func load() -> SavedState? { state }
    func save(_ state: SavedState) { self.state = state }
    func clear() { state = nil }
}

/// Ce que l'interface sait dire d'un échec. Aucun cas ne transporte de donnée d'un hôte.
enum Failure: Error, Equatable, Sendable {
    case notPaired
    case grantExpired
    case revoked
    case incompatible
    case capabilityMissing(Capability?)
    case notFound
    case unreachable
    /// Réponse d'un autre hôte, d'une autre session ou contradictoire : rien n'est affiché.
    case inconsistent
    case unknown
    case contractUnavailable

    init(code: ErrorCode) {
        switch code {
        case .notPaired: self = .notPaired
        case .grantExpired: self = .grantExpired
        case .revoked: self = .revoked
        case .contractIncompatible, .invalidParams: self = .incompatible
        case .capabilityMissing: self = .capabilityMissing(nil)
        case .notFound: self = .notFound
        case .cursorGap: self = .inconsistent
        default: self = .unknown
        }
    }

    init(refusal: Refusal) {
        if refusal.code == .capabilityMissing {
            self = .capabilityMissing(refusal.capability)
        } else {
            self = Failure(code: refusal.code)
        }
    }

    init(degraded: Degraded) {
        switch degraded {
        case .incompatible: self = .incompatible
        case .capabilityMissing(let capability): self = .capabilityMissing(capability)
        case .refused(let code): self = Failure(code: code)
        case .offline: self = .unreachable
        case .uncertain: self = .unknown
        }
    }

    init(transport error: Error) {
        if let transport = error as? TransportError, transport == .unreachable {
            self = .unreachable
        } else {
            self = .unknown
        }
    }

    /// Un nouvel essai peut aboutir sans changer l'association.
    var isTransient: Bool {
        switch self {
        case .unreachable, .unknown, .inconsistent: return true
        default: return false
        }
    }
}

enum Loadable<Value: Equatable & Sendable>: Equatable, Sendable {
    case idle
    case loading
    case empty
    case content(Value)
    case failure(Failure)

    var value: Value? {
        if case .content(let value) = self { return value }
        return nil
    }

    var failure: Failure? {
        if case .failure(let failure) = self { return failure }
        return nil
    }
}

/// Un hôte autorisé tel que `mobile_hello` le décrit.
struct HostInfo: Equatable, Sendable {
    let hello: Hello
    /// Capacités effectives (offertes ∩ accordées), dans l'ordre du contrat.
    let capabilities: [Capability]

    var label: String { hello.host.label }
    var canDecide: Bool { capabilities.contains(.decisionOnce) }
}

struct HostEntry: Equatable, Sendable, Identifiable {
    let id: String
    var state: Loadable<HostInfo>
}

/// Le fil affiché : uniquement la projection `mobile_snapshot` de la session sélectionnée.
struct ThreadContent: Equatable, Sendable {
    let host: HostRef
    let projectId: String
    let projectLabel: String
    let sessionId: String
    let title: String
    let state: String
    let turn: Int
    let complete: Bool
    let cursor: Cursor
    let events: [Event]
    let active: [ActiveRequest]
    let capabilities: [Capability]
}

enum Notice: Equatable, Sendable {
    /// La sélection restaurée n'est plus autorisée : elle est retirée, sans bascule.
    case selectionDropped(Failure)
    /// La session restaurée n'est plus listée par l'hôte.
    case sessionDropped
    /// Accès révoqué : les données gardées en mémoire pour cet hôte sont effacées.
    case purged(hostId: String)
    /// Les vecteurs `v1/` manquent dans le paquet.
    case contractUnavailable
}
