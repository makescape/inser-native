import Foundation

/// Un appel du contrat. La version voyage hors des paramètres.
struct ContractCall: Equatable, Sendable {
    var host: String
    var device: String
    var account: String
    var contract: String = MobileContract.version
    var method: String
    var params: [String: JSONValue] = [:]
}

enum TransportError: Error, Equatable, Sendable {
    /// L'hôte ne répond pas : aucune réponse, donc aucun état nouveau.
    case unreachable
    /// Ce client ne transmet aucune écriture (MOB-03) : la décision arrive avec MOB-07.
    case writeBlocked
}

/// Ce qui porte les enveloppes jusqu'à un hôte. Aucun transport réseau n'existe encore :
/// aucun hôte réel n'expose `inser.mobile/1` (voir `mobile/contract/README.md`).
protocol MobileTransport: Sendable {
    func send(_ call: ContractCall) async throws -> Data
}

/// Refuse toute écriture et toute méthode inconnue avant qu'elle ne parte.
struct ReadOnlyTransport: MobileTransport {
    let inner: any MobileTransport

    func send(_ call: ContractCall) async throws -> Data {
        guard let method = Method(rawValue: call.method), !method.writes else {
            throw TransportError.writeBlocked
        }
        return try await inner.send(call)
    }
}

/// Emplacement des vecteurs `v1/` copiés dans le paquet à la construction (référence de dossier
/// `../contract/v1` du projet Xcode, jamais une copie éditée à la main).
enum ContractResources {
    struct Missing: Error {}

    static let files = ["contract.json", "fixtures.json", "cases.json", "timeline.json"]

    static func directory(in bundle: Bundle) -> URL? {
        guard let url = bundle.resourceURL?.appendingPathComponent("v1", isDirectory: true),
              FileManager.default.fileExists(atPath: url.appendingPathComponent("fixtures.json").path)
        else { return nil }
        return url
    }
}

/// Le double de l'essai et ce qu'il faut pour l'interroger. Construit seulement sur action
/// délibérée de l'utilisateur (ou reprise d'un essai déjà ouvert).
struct TrialBackend: Sendable {
    let profiles: [TrialProfile]
    let hostIds: [String]
    /// Horloge synthétique du contrat (`nowMs` de `fixtures.json`), jamais l'heure du téléphone.
    let nowMs: Int
    let transport: any MobileTransport
    let applyConditions: @Sendable (TrialConditions) async -> Void

    static func synthetic(directory: URL, conditions: TrialConditions) throws -> TrialBackend {
        let double = try SyntheticHostDouble.load(from: directory, conditions: conditions)
        return TrialBackend(
            profiles: double.profiles,
            hostIds: double.hostIds,
            nowMs: double.nowMs,
            transport: ReadOnlyTransport(inner: double),
            applyConditions: { conditions in await double.setConditions(conditions) }
        )
    }
}

typealias TrialConditions = SyntheticHostDouble.Conditions
