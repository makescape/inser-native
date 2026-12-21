import Foundation

/// Arguments de lancement reconnus (domaine `NSArgumentDomain`, jamais enregistrés) :
///
/// - `-InserCompanionReset YES` : efface l'état enregistré avant le démarrage (démarrage vierge).
/// - `-InserCompanionUnreachable host-b` : hôtes injoignables dans l'essai (liste à virgules).
/// - `-InserCompanionWithoutSessions host-a` : hôtes sans session dans l'essai.
/// - `-InserCompanionLatencyMs 1500 -InserCompanionLatencyHosts host-a` : réponse tardive.
///
/// Aucun ne charge le double : l'essai ne s'ouvre que sur action de l'utilisateur ou reprise
/// d'un essai déjà ouvert.
extension CompanionStore {
    static func live(defaults: UserDefaults = .standard, bundle: Bundle = .main) -> CompanionStore {
        let persistence = DefaultsPersistence(defaults: defaults)
        if defaults.bool(forKey: "InserCompanionReset") {
            persistence.clear()
        }
        var conditions = TrialConditions()
        conditions.unreachable = Set(list(defaults.string(forKey: "InserCompanionUnreachable")))
        conditions.withoutSessions = Set(list(defaults.string(forKey: "InserCompanionWithoutSessions")))
        let latency = defaults.integer(forKey: "InserCompanionLatencyMs")
        if latency > 0 {
            for host in list(defaults.string(forKey: "InserCompanionLatencyHosts")) {
                conditions.latencyMs[host] = latency
            }
        }
        return CompanionStore(persistence: persistence, conditions: conditions) { conditions in
            guard let directory = ContractResources.directory(in: bundle) else {
                throw ContractResources.Missing()
            }
            return try TrialBackend.synthetic(directory: directory, conditions: conditions)
        }
    }

    private static func list(_ raw: String?) -> [String] {
        (raw ?? "")
            .split(separator: ",")
            .map { $0.trimmingCharacters(in: .whitespaces) }
            .filter { !$0.isEmpty }
    }
}
