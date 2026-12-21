import Foundation

// Types du contrat `inser.mobile/1` côté client Apple. Ils reprennent un à un ceux de
// `crates/inser-core/src/harness/mobile.rs` ; les vecteurs communs sont dans
// `mobile/contract/v1/`, copiés tels quels dans le paquet de l'application.

enum MobileContract {
    /// La seule version servie et acceptée.
    static let version = "inser.mobile/1"
    static let limits = Limits(eventsPerPage: 50, snapshotEvents: 50, diffLines: 200, diffBytes: 16_384)
    /// Clés exactes d'une charge de notification. Tout autre champ fait rejeter l'alerte.
    static let alertKeys: Set<String> = ["contract", "alert"]
}

struct Limits: Codable, Equatable, Sendable {
    let eventsPerPage: Int
    let snapshotEvents: Int
    let diffLines: Int
    let diffBytes: Int
}

enum Capability: String, Codable, CaseIterable, Sendable {
    case sessionsRead = "sessions.read"
    case threadRead = "thread.read"
    case diffRead = "diff.read"
    case decisionOnce = "decision.once"

    /// Ordre stable du contrat, sans doublon.
    static func ordered<S: Sequence>(_ items: S) -> [Capability] where S.Element == Capability {
        let present = Set(items)
        return allCases.filter { present.contains($0) }
    }
}

enum Method: String, CaseIterable, Sendable {
    case hello = "mobile_hello"
    case sessions = "mobile_sessions"
    case snapshot = "mobile_snapshot"
    case events = "mobile_events"
    case request = "mobile_request"
    case alertOpen = "mobile_alert_open"
    case decide = "mobile_decide"
    case receipt = "mobile_receipt"

    /// Capacité effective exigée ; `mobile_hello` n'en demande aucune.
    var needs: Capability? {
        switch self {
        case .hello: return nil
        case .sessions, .alertOpen: return .sessionsRead
        case .snapshot, .events: return .threadRead
        case .request: return .diffRead
        case .decide, .receipt: return .decisionOnce
        }
    }

    /// La seule écriture du contrat.
    var writes: Bool { self == .decide }
}

/// Conduite attendue du client pour chaque code.
enum Handling: String, Sendable {
    case degrade, pair, purge, reread, snapshot, receipt
}

/// Codes d'erreur stables. Un code inconnu (version future) se lit `unknown` : résultat inconnu.
enum ErrorCode: String, Codable, CaseIterable, Sendable {
    case contractIncompatible = "contract_incompatible"
    case capabilityMissing = "capability_missing"
    case notPaired = "not_paired"
    case revoked = "revoked"
    case grantExpired = "grant_expired"
    case notFound = "not_found"
    case requestExpired = "request_expired"
    case requestResolved = "request_resolved"
    case revisionChanged = "revision_changed"
    case diffIncomplete = "diff_incomplete"
    case cursorGap = "cursor_gap"
    case keyConflict = "key_conflict"
    case receiptUnknown = "receipt_unknown"
    case invalidParams = "invalid_params"
    case unknown = "_unknown"

    static var known: [ErrorCode] { allCases.filter { $0 != .unknown } }

    init(from decoder: Decoder) throws {
        let raw = try decoder.singleValueContainer().decode(String.self)
        self = ErrorCode.known.first { $0.rawValue == raw } ?? .unknown
    }

    var handling: Handling {
        switch self {
        case .contractIncompatible, .capabilityMissing, .invalidParams: return .degrade
        case .notPaired, .grantExpired: return .pair
        case .revoked: return .purge
        case .notFound, .requestExpired, .requestResolved, .revisionChanged, .diffIncomplete,
             .keyConflict, .receiptUnknown:
            return .reread
        case .cursorGap: return .snapshot
        case .unknown: return .receipt
        }
    }

    /// Le refus vient de l'association elle-même : aucune autre méthode ne réussira.
    var endsAccess: Bool {
        switch self {
        case .contractIncompatible, .notPaired, .revoked, .grantExpired: return true
        default: return false
        }
    }
}

/// Corps d'erreur : un code et, selon lui, ce qu'il faut pour relire sans deviner.
struct Refusal: Error, Codable, Equatable, Sendable {
    var code: ErrorCode
    var capability: Capability?
    var revision: Int?
    var supported: [String]?
    var resolution: Resolution?

    init(
        _ code: ErrorCode,
        capability: Capability? = nil,
        revision: Int? = nil,
        supported: [String]? = nil,
        resolution: Resolution? = nil
    ) {
        self.code = code
        self.capability = capability
        self.revision = revision
        self.supported = supported
        self.resolution = resolution
    }

    static func incompatible() -> Refusal {
        Refusal(.contractIncompatible, supported: [MobileContract.version])
    }
}

// MARK: - Identités et vues projetées

/// L'hôte est désigné par un identifiant stable ; son libellé peut être homonyme d'un autre.
struct HostRef: Codable, Equatable, Hashable, Sendable {
    let id: String
    let label: String
}

/// Position dans le journal d'une session. Une autre `epoch` invalide le curseur.
struct Cursor: Codable, Equatable, Sendable {
    let epoch: String
    let seq: Int
}

extension Cursor {
    init?(json: JSONValue) {
        guard let epoch = json["epoch"]?.string, let seq = json["seq"]?.int, seq >= 0 else {
            return nil
        }
        self.init(epoch: epoch, seq: seq)
    }
}

struct Event: Codable, Equatable, Sendable, Identifiable {
    var seq: Int
    var kind: String
    var turn: Int?
    var requestId: String?
    var revision: Int?
    var text: String?

    var id: Int { seq }
}

struct ActiveRequest: Codable, Equatable, Sendable {
    let requestId: String
    var revision: Int
    let turn: Int
}

struct SessionView: Codable, Equatable, Sendable, Identifiable {
    let hostId: String
    let projectId: String
    let projectLabel: String
    let sessionId: String
    let title: String
    let state: String
    let turn: Int
    let activeRequests: Int

    var id: String { sessionId }
}

struct Sessions: Codable, Equatable, Sendable {
    let host: HostRef
    let sessions: [SessionView]
}

/// L'état autorisé d'une session à un curseur donné.
struct Snapshot: Codable, Equatable, Sendable {
    let host: HostRef
    let projectId: String
    let sessionId: String
    let cursor: Cursor
    /// Faux si le début du journal n'est plus conservé ou dépasse la borne.
    let complete: Bool
    let events: [Event]
    let activeRequests: [ActiveRequest]
}

struct Page: Codable, Equatable, Sendable {
    let host: HostRef
    let sessionId: String
    let after: Cursor
    let limit: Int
    let events: [Event]
    let next: Cursor
    let more: Bool
}

struct DiffPreview: Codable, Equatable, Sendable {
    let lines: [String]
    let totalLines: Int
    let truncated: Bool
}

enum RequestState: String, Codable, CaseIterable, Sendable {
    case open, expired, resolved
}

enum Decision: String, Codable, CaseIterable, Sendable {
    case allow, deny
}

/// v1 ne connaît que la réponse ponctuelle ; `turn` et `task` restent au poste.
enum DecisionScope: String, Codable, CaseIterable, Sendable {
    case once
}

enum ResolvedBy: String, Codable, Sendable {
    case device, host
}

struct Resolution: Codable, Equatable, Sendable {
    let decision: Decision
    let revision: Int
    let atMs: Int
    let by: ResolvedBy
}

struct RequestView: Codable, Equatable, Sendable {
    let hostId: String
    let projectId: String
    let sessionId: String
    let turn: Int
    let requestId: String
    let revision: Int
    let effect: String
    let summary: String
    let sensitive: Bool
    let state: RequestState
    let expiresAtMs: Int
    let diff: DiffPreview
    let resolution: Resolution?
}

struct RequestReply: Codable, Equatable, Sendable {
    let request: RequestView
}

/// Paramètres de `mobile_decide`. La clé d'idempotence est choisie par l'appareil.
struct DecideCall: Codable, Equatable, Sendable {
    let requestId: String
    let revision: Int
    let decision: Decision
    let scope: DecisionScope
    let key: String
}

extension DecideCall {
    private static let fields: Set<String> = ["requestId", "revision", "decision", "scope", "key"]

    /// Lecture stricte : champ absent, inconnu ou hors contrat (`scope: "task"`) refusé.
    init?(params: [String: JSONValue]) {
        guard Set(params.keys).isSubset(of: DecideCall.fields),
              let requestId = params["requestId"]?.string,
              let revision = params["revision"]?.int, revision >= 0,
              let decision = params["decision"]?.string.flatMap(Decision.init(rawValue:)),
              let scope = params["scope"]?.string.flatMap(DecisionScope.init(rawValue:)),
              let key = params["key"]?.string
        else { return nil }
        self.init(requestId: requestId, revision: revision, decision: decision, scope: scope, key: key)
    }
}

enum Outcome: String, Codable, Sendable {
    case applied
    case unknown = "_unknown"

    init(from decoder: Decoder) throws {
        let raw = try decoder.singleValueContainer().decode(String.self)
        self = raw == Outcome.applied.rawValue ? .applied : .unknown
    }
}

struct Receipt: Codable, Equatable, Sendable {
    let key: String
    let hostId: String
    let sessionId: String
    let requestId: String
    let revision: Int
    let decision: Decision
    let scope: DecisionScope
    let outcome: Outcome
    let device: String
    let atMs: Int
}

struct ReceiptReply: Codable, Equatable, Sendable {
    let receipt: Receipt
}

/// Réponse de `mobile_alert_open` : de quoi relire la demande, rien d'autre.
struct AlertRef: Codable, Equatable, Sendable {
    let hostId: String
    let sessionId: String
    let requestId: String
}

/// Charge utile d'une notification : opaque, aucun champ supplémentaire n'est accepté.
struct AlertPayload: Equatable, Sendable {
    let contract: String
    let alert: String

    static func decode(_ data: Data) -> AlertPayload? {
        guard let value = try? JSONValue.parse(data),
              let object = value.object,
              Set(object.keys) == MobileContract.alertKeys,
              object["contract"]?.string == MobileContract.version,
              let alert = object["alert"]?.string, !alert.isEmpty
        else { return nil }
        return AlertPayload(contract: MobileContract.version, alert: alert)
    }
}

struct Hello: Codable, Equatable, Sendable {
    let host: HostRef
    let device: String
    let account: String
    let grantVersion: Int
    let projects: [String]
    /// Ce que l'hôte sait servir.
    let offered: [Capability]
    /// Ce que cet appareil peut effectivement faire : offert ∩ accordé.
    let capabilities: [Capability]
    let expiresAtMs: Int
    let limits: Limits
}

// MARK: - Enveloppes

struct SuccessEnvelope<Value: Encodable>: Encodable {
    let contract = MobileContract.version
    let ok: Value
}

struct FailureEnvelope: Encodable {
    let contract = MobileContract.version
    let error: Refusal
}

/// Lecture d'une enveloppe. Une autre version est incompatible ; un contenu illisible, une
/// enveloppe ambiguë ou un code inconnu sont un résultat inconnu, jamais un succès.
enum ContractReply {
    private struct Envelope<Value: Decodable>: Decodable {
        let outcome: Result<Value, Refusal>

        private enum Keys: String, CodingKey { case contract, ok, error }

        init(from decoder: Decoder) throws {
            let container = try decoder.container(keyedBy: Keys.self)
            let contract = try? container.decode(String.self, forKey: .contract)
            guard contract == MobileContract.version else {
                outcome = .failure(Refusal(.contractIncompatible))
                return
            }
            let hasOk = container.contains(.ok)
            let hasError = container.contains(.error)
            if hasOk && hasError {
                outcome = .failure(Refusal(.unknown))
            } else if hasError {
                outcome = .failure((try? container.decode(Refusal.self, forKey: .error)) ?? Refusal(.unknown))
            } else if hasOk, let value = try? container.decode(Value.self, forKey: .ok) {
                outcome = .success(value)
            } else {
                outcome = .failure(Refusal(.unknown))
            }
        }
    }

    static func decode<Value: Decodable>(_ type: Value.Type, from data: Data) -> Result<Value, Refusal> {
        guard let envelope = try? JSONDecoder().decode(Envelope<Value>.self, from: data) else {
            return .failure(Refusal(.unknown))
        }
        return envelope.outcome
    }
}
