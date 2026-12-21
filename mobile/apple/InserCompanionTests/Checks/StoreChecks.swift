import Foundation
#if canImport(InserCompanion)
@testable import InserCompanion
#endif

/// Démarrage, navigation, restauration et refus sur le store, avec le double du contrat.
@MainActor
enum StoreChecks {
    struct Harness {
        let store: CompanionStore
        let persistence: MemoryPersistence
        let double: SyntheticHostDouble
    }

    static let phoneOnB = SavedState(
        device: "dev-phone",
        account: "acct-alpha",
        selection: Selection(hostId: "host-b", projectId: "proj-1", sessionId: "ses-1")
    )

    static func harness(
        _ saved: SavedState? = nil,
        conditions: TrialConditions = TrialConditions(),
        persistence: MemoryPersistence? = nil
    ) async throws -> Harness {
        let persistence = persistence ?? MemoryPersistence(saved)
        let double = try ContractFixtures.double(conditions)
        let profiles = await double.profiles
        let hostIds = await double.hostIds
        let nowMs = await double.nowMs
        let backend = TrialBackend(
            profiles: profiles,
            hostIds: hostIds,
            nowMs: nowMs,
            transport: ReadOnlyTransport(inner: double),
            applyConditions: { next in await double.setConditions(next) }
        )
        let store = CompanionStore(persistence: persistence, conditions: conditions) { _ in backend }
        return Harness(store: store, persistence: persistence, double: double)
    }

    static func profile(_ store: CompanionStore, _ device: String) throws -> TrialProfile {
        store.prepareTrial()
        guard let profile = store.profiles.value?.first(where: { $0.device == device }) else {
            throw CheckFailure(description: "appareil \(device) absent de l'essai")
        }
        return profile
    }

    /// Ouvre l'essai du téléphone puis sélectionne le fil `ses-1` de B.
    static func openPhoneOnB(_ harness: Harness) async throws {
        harness.store.openTrial(try profile(harness.store, "dev-phone"))
        await harness.store.settle()
        harness.store.selectHost("host-b")
        await harness.store.settle()
        harness.store.selectSession("ses-1")
        await harness.store.settle()
    }

    static func pause(milliseconds: UInt64) async {
        try? await Task.sleep(nanoseconds: milliseconds * 1_000_000)
    }

    static func noPrivateData(_ store: CompanionStore, label: String) throws {
        let text = describe(store.hosts) + describe(store.sessions) + describe(store.thread)
            + describe(store.selection) + describe(store.notice as Any)
        for word in Forbidden.reserved {
            try expect(!text.contains(word), "\(label) : donnée réservée visible « \(word) »")
        }
    }

    // MARK: MOB-03.1 · démarrage vierge

    static func blankStartLoadsNothing() async throws {
        let h = try await harness()
        h.store.start()
        await h.store.settle()
        try expect(h.store.mode == .blank, "démarrage vierge attendu : \(h.store.mode)")
        try expect(h.store.backendOpenings == 0, "le double s'ouvre sans action délibérée")
        try expect(h.store.hosts.isEmpty, "hôtes chargés au démarrage")
        try expect(h.store.sessions == .idle && h.store.thread == .idle, "données chargées au démarrage")
        try expect(h.persistence.state == nil, "état enregistré sans action")
        try expect(h.store.notice == nil, "avis inattendu")
    }

    static func missingContractIsExplicit() async throws {
        let store = CompanionStore(persistence: MemoryPersistence()) { _ in throw ContractResources.Missing() }
        store.prepareTrial()
        try expect(store.profiles == .failure(.contractUnavailable), "profils : \(store.profiles)")
        try expect(store.mode == .blank && store.notice == .contractUnavailable, "état explicite")
    }

    static func homonymousHostsById() async throws {
        let h = try await harness()
        h.store.openTrial(try profile(h.store, "dev-phone"))
        await h.store.settle()
        try expect(h.store.hosts.map { $0.id } == ["host-a", "host-b"], "hôtes : \(h.store.hosts.map { $0.id })")
        let labels = h.store.hosts.compactMap { $0.state.value?.label }
        try expect(labels == ["Atelier", "Atelier"], "libellés homonymes : \(labels)")
        try expect(h.store.hosts[0].state.value?.capabilities == [.sessionsRead, .threadRead], "A : lecture seule")
        try expect(h.store.hosts[1].state.value?.canDecide == true, "B : décision effective")
        try expect(h.store.selection == Selection(), "aucune sélection imposée")
        try expect(h.store.sessions == .idle && h.store.thread == .idle, "aucun fil ouvert d'office")
        try noPrivateData(h.store, label: "liste des hôtes")
    }

    // MOB-01.1 côté client : le fil de B ne contient que B.
    static func selectingBShowsOnlyB() async throws {
        let h = try await harness()
        h.store.openTrial(try profile(h.store, "dev-phone"))
        await h.store.settle()
        h.store.selectHost("host-b")
        await h.store.settle()
        let sessions = h.store.sessions.value ?? []
        try expect(sessions.map { $0.sessionId } == ["ses-1", "ses-2"], "sessions de B : \(sessions.map { $0.sessionId })")
        try expect(sessions.allSatisfy { $0.hostId == "host-b" }, "sessions d'un autre hôte")
        h.store.selectSession("ses-1")
        await h.store.settle()
        guard let thread = h.store.thread.value else {
            throw CheckFailure(description: "fil absent : \(h.store.thread)")
        }
        try expect(thread.host.id == "host-b" && thread.sessionId == "ses-1" && thread.projectId == "proj-1", "fil de B")
        try expect(thread.events.compactMap { $0.text } == [Forbidden.hostB], "textes : \(thread.events.compactMap { $0.text })")
        try expect(thread.active == [ActiveRequest(requestId: "req-1", revision: 2, turn: 2)], "une seule demande active : \(thread.active)")
        try expect(h.store.selection == phoneOnB.selection, "sélection : \(h.store.selection)")
        try noPrivateData(h.store, label: "fil de B")
        let writes = await h.double.writes(host: "host-b")
        try expect(writes == 0, "aucune écriture : \(writes)")
    }

    static func persistedStateHoldsIdsOnly() async throws {
        let h = try await harness()
        try await openPhoneOnB(h)
        guard let saved = h.persistence.state else { throw CheckFailure(description: "rien d'enregistré") }
        try expect(saved == phoneOnB, "état enregistré : \(saved)")
        let encoded = String(decoding: try JSONEncoder().encode(saved), as: UTF8.self)
        for word in ["témoin", "cerise", "Fil", "demo", "Atelier", "notes"] {
            try expect(!encoded.contains(word), "fil ou libellé en clair dans l'état : \(word)")
        }
    }

    // MARK: MOB-03.2 · reprise

    static func relaunchRestoresSelection() async throws {
        let first = try await harness()
        try await openPhoneOnB(first)
        let second = try await harness(persistence: first.persistence)
        second.store.start()
        await second.store.settle()
        try expect(second.store.profile?.device == "dev-phone", "appareil restauré : \(String(describing: second.store.profile))")
        try expect(second.store.selection == phoneOnB.selection, "sélection restaurée : \(second.store.selection)")
        try expect(second.store.thread.value?.host.id == "host-b", "hôte du fil : \(second.store.thread)")
        try expect(second.store.thread.value?.events.compactMap { $0.text } == [Forbidden.hostB], "même fil")
        try expect(second.store.notice == nil, "avis inattendu : \(String(describing: second.store.notice))")
    }

    static func resumeKeepsThread() async throws {
        let h = try await harness()
        try await openPhoneOnB(h)
        guard let before = h.store.thread.value else { throw CheckFailure(description: "fil absent") }
        h.store.resume()
        try expect(h.store.thread.value == before, "le fil disparaît pendant la revalidation")
        try expect(h.store.sessions.value != nil, "la liste disparaît pendant la revalidation")
        await h.store.settle()
        try expect(h.store.thread.value == before, "fil changé après retour : \(h.store.thread)")
        try expect(h.store.selection == phoneOnB.selection, "sélection changée : \(h.store.selection)")
    }

    static func lateAnswerFromAIsIgnored() async throws {
        var conditions = TrialConditions()
        conditions.latencyMs = ["host-a": 300]
        conditions.honorsCancellation = false
        let h = try await harness(conditions: conditions)
        h.store.openTrial(try profile(h.store, "dev-phone"))
        await h.store.settle()
        // Liste : A part puis B est choisi avant la réponse de A.
        h.store.selectHost("host-a")
        h.store.selectHost("host-b")
        await h.store.settle()
        await pause(milliseconds: 500)
        await h.store.settle()
        try expect(h.store.selection.hostId == "host-b", "hôte : \(String(describing: h.store.selection.hostId))")
        try expect((h.store.sessions.value ?? []).allSatisfy { $0.hostId == "host-b" }, "sessions de A affichées sous B")
        try expect(h.store.sessions.value?.count == 2, "sessions de B : \(h.store.sessions)")
        // Fil : celui de A part puis B est choisi.
        h.store.selectHost("host-a")
        await h.store.settle()
        h.store.selectSession("ses-1")
        h.store.selectHost("host-b")
        await h.store.settle()
        await pause(milliseconds: 500)
        await h.store.settle()
        try expect(h.store.thread == .idle, "fil de A affiché sous B : \(h.store.thread)")
        h.store.selectSession("ses-1")
        await h.store.settle()
        try expect(h.store.thread.value?.events.compactMap { $0.text } == [Forbidden.hostB], "fil de B : \(h.store.thread)")
        try expect(!describe(h.store.thread).contains(Forbidden.hostA), "texte de A dans le fil de B")
    }

    static func rapidClicksKeepLastSelection() async throws {
        var conditions = TrialConditions()
        conditions.latencyMs = ["host-a": 150, "host-b": 60]
        conditions.honorsCancellation = false
        let h = try await harness(conditions: conditions)
        h.store.openTrial(try profile(h.store, "dev-phone"))
        await h.store.settle()
        for id in ["host-a", "host-b", "host-a", "host-b", "host-a", "host-b"] {
            h.store.selectHost(id)
        }
        await h.store.settle()
        await pause(milliseconds: 400)
        await h.store.settle()
        try expect(h.store.selection == Selection(hostId: "host-b"), "sélection : \(h.store.selection)")
        try expect(h.store.sessions.value?.map { $0.hostId } == ["host-b", "host-b"], "sessions : \(h.store.sessions)")
    }

    static func unreachableHostKeepsSelection() async throws {
        var conditions = TrialConditions()
        conditions.unreachable = ["host-b"]
        let h = try await harness(phoneOnB, conditions: conditions)
        h.store.start()
        await h.store.settle()
        try expect(h.store.selection == phoneOnB.selection, "sélection perdue : \(h.store.selection)")
        try expect(h.store.sessions == .failure(.unreachable), "sessions : \(h.store.sessions)")
        try expect(h.store.thread == .failure(.unreachable), "fil : \(h.store.thread)")
        try expect(h.store.hosts.first { $0.id == "host-a" }?.state.value != nil, "A reste listé")
        try expect(h.store.notice == nil, "aucune bascule annoncée")
        await h.double.setConditions(TrialConditions())
        h.store.retry()
        await h.store.settle()
        try expect(h.store.thread.value?.host.id == "host-b", "fil de B après retour : \(h.store.thread)")
    }

    // MARK: Refus et revalidation

    static func revokedDeviceIsPurged() async throws {
        let saved = SavedState(device: "dev-lost", account: "acct-alpha", selection: phoneOnB.selection)
        let h = try await harness(saved)
        h.store.start()
        await h.store.settle()
        try expect(h.store.hosts.first { $0.id == "host-b" }?.state == .failure(.revoked), "B : \(h.store.hosts)")
        try expect(h.store.hosts.first { $0.id == "host-a" }?.state == .failure(.notPaired), "A : \(h.store.hosts)")
        try expect(h.store.selection == Selection(hostId: "host-b"), "sélection : \(h.store.selection)")
        try expect(h.persistence.state?.selection == Selection(hostId: "host-b"), "état purgé : \(String(describing: h.persistence.state))")
        try expect(h.store.sessions == .failure(.revoked) && h.store.thread == .idle, "aucune donnée après révocation")
        try expect(h.store.notice == .purged(hostId: "host-b"), "avis : \(String(describing: h.store.notice))")
        let writes = await h.double.writes(host: "host-b")
        try expect(writes == 0, "écritures : \(writes)")
    }

    static func expiredGrantNeedsPairing() async throws {
        let h = try await harness()
        h.store.openTrial(try profile(h.store, "dev-old"))
        await h.store.settle()
        try expect(h.store.hosts.first { $0.id == "host-b" }?.state == .failure(.grantExpired), "B : \(h.store.hosts)")
        h.store.selectHost("host-b")
        try expect(h.store.sessions == .failure(.grantExpired), "sessions : \(h.store.sessions)")
        await h.store.settle()
        try expect(h.store.thread == .idle, "fil : \(h.store.thread)")
    }

    static func tabletIsReadOnly() async throws {
        let h = try await harness()
        h.store.openTrial(try profile(h.store, "dev-tablet"))
        await h.store.settle()
        try expect(h.store.hosts.first { $0.id == "host-a" }?.state == .failure(.notPaired), "A : \(h.store.hosts)")
        guard let b = h.store.hosts.first(where: { $0.id == "host-b" })?.state.value else {
            throw CheckFailure(description: "B absent : \(h.store.hosts)")
        }
        try expect(b.capabilities == [.sessionsRead, .threadRead, .diffRead] && !b.canDecide, "B en lecture seule : \(b.capabilities)")
        h.store.selectHost("host-b")
        await h.store.settle()
        h.store.selectSession("ses-1")
        await h.store.settle()
        try expect(h.store.thread.value?.capabilities.contains(.decisionOnce) == false, "décision proposée à la tablette")
        try expect(h.store.thread.value?.events.compactMap { $0.text } == [Forbidden.hostB], "fil de B : \(h.store.thread)")
        h.store.selectHost("host-a")
        await h.store.settle()
        try expect(h.store.sessions == .failure(.notPaired), "A non associé : \(h.store.sessions)")
        try expect(h.store.thread == .idle, "aucun fil sous A")
    }

    static func restoreRevalidatesSelection() async throws {
        // Tablette enregistrée sur A, où elle n'est pas associée.
        let tablet = try await harness(SavedState(device: "dev-tablet", account: "acct-beta", selection: Selection(hostId: "host-a", projectId: "proj-1", sessionId: "ses-1")))
        tablet.store.start()
        await tablet.store.settle()
        try expect(tablet.store.selection == Selection(hostId: "host-a"), "tablette : \(tablet.store.selection)")
        try expect(tablet.store.sessions == .failure(.notPaired), "tablette : \(tablet.store.sessions)")
        try expect(tablet.store.notice == .selectionDropped(.notPaired), "tablette : \(String(describing: tablet.store.notice))")
        try expect(tablet.store.thread == .idle, "tablette : fil")

        // Session disparue.
        let gone = try await harness(SavedState(device: "dev-phone", account: "acct-alpha", selection: Selection(hostId: "host-b", projectId: "proj-1", sessionId: "ses-404")))
        gone.store.start()
        await gone.store.settle()
        try expect(gone.store.selection == Selection(hostId: "host-b"), "session disparue : \(gone.store.selection)")
        try expect(gone.store.notice == .sessionDropped, "session disparue : \(String(describing: gone.store.notice))")
        try expect(gone.store.sessions.value?.count == 2, "liste de B toujours lisible")

        // Projet hors périmètre : jamais lu.
        let reserved = try await harness(SavedState(device: "dev-phone", account: "acct-alpha", selection: Selection(hostId: "host-b", projectId: "proj-2", sessionId: "ses-9")))
        reserved.store.start()
        await reserved.store.settle()
        try expect(reserved.store.selection == Selection(hostId: "host-b"), "projet réservé : \(reserved.store.selection)")
        try expect(reserved.store.thread == .idle, "projet réservé : fil")
        try expect(reserved.persistence.state?.selection == Selection(hostId: "host-b"), "projet réservé : état")

        // Compte changé : l'appareil n'est plus reconnu, retour au vierge.
        let other = try await harness(SavedState(device: "dev-phone", account: "acct-beta", selection: phoneOnB.selection))
        other.store.start()
        await other.store.settle()
        try expect(other.store.mode == .blank && other.persistence.state == nil, "compte changé : \(other.store.mode)")
        try expect(other.store.notice == .selectionDropped(.notPaired), "compte changé : avis")
    }

    static func emptyHostShowsEmptyState() async throws {
        var conditions = TrialConditions()
        conditions.withoutSessions = ["host-a"]
        let h = try await harness(conditions: conditions)
        h.store.openTrial(try profile(h.store, "dev-phone"))
        await h.store.settle()
        h.store.selectHost("host-a")
        await h.store.settle()
        try expect(h.store.sessions == .empty, "liste vide attendue : \(h.store.sessions)")
    }

    static func switchingDeviceStartsClean() async throws {
        let h = try await harness()
        try await openPhoneOnB(h)
        h.store.openTrial(try profile(h.store, "dev-tablet"))
        try expect(h.store.selection == Selection(), "sélection d'un autre compte : \(h.store.selection)")
        try expect(h.store.sessions == .idle && h.store.thread == .idle, "données d'un autre compte")
        try expect(h.persistence.state == SavedState(device: "dev-tablet", account: "acct-beta", selection: Selection()), "état : \(String(describing: h.persistence.state))")
        await h.store.settle()
        try expect(h.store.thread == .idle, "fil réapparu")
    }

    static func leaveTrialForgetsEverything() async throws {
        let h = try await harness()
        try await openPhoneOnB(h)
        h.store.leaveTrial()
        await h.store.settle()
        try expect(h.store.mode == .blank, "mode : \(h.store.mode)")
        try expect(h.persistence.state == nil, "état gardé : \(String(describing: h.persistence.state))")
        try expect(h.store.hosts.isEmpty && h.store.selection == Selection(), "données gardées")
        try expect(h.store.sessions == .idle && h.store.thread == .idle, "fil gardé")
    }
}

@MainActor
enum CompanionChecks {
    static let all: [(name: String, run: @MainActor () async throws -> Void)] = [
        ("contrat.version", ContractChecks.filesShareVersion),
        ("contrat.copie", ContractChecks.bundledCopyMatchesSource),
        ("contrat.types", ContractChecks.contractMatchesClient),
        ("contrat.enveloppe", ContractChecks.envelopeRules),
        ("contrat.alerte", ContractChecks.alertPayloadIsStrict),
        ("contrat.diff", ContractChecks.boundDiffLimits),
        ("contrat.cas", ContractChecks.casesReplay),
        ("contrat.timeline", ContractChecks.timelineReplay),
        ("contrat.gate", ContractChecks.gateFollowsHello),
        ("contrat.lecture-seule", ContractChecks.readOnlyTransportBlocksWrites),
        ("store.vierge", StoreChecks.blankStartLoadsNothing),
        ("store.contrat-absent", StoreChecks.missingContractIsExplicit),
        ("store.homonymes", StoreChecks.homonymousHostsById),
        ("store.fil-b", StoreChecks.selectingBShowsOnlyB),
        ("store.etat-ids", StoreChecks.persistedStateHoldsIdsOnly),
        ("store.relance", StoreChecks.relaunchRestoresSelection),
        ("store.retour", StoreChecks.resumeKeepsThread),
        ("store.reponse-tardive", StoreChecks.lateAnswerFromAIsIgnored),
        ("store.clics-rapides", StoreChecks.rapidClicksKeepLastSelection),
        ("store.injoignable", StoreChecks.unreachableHostKeepsSelection),
        ("store.revocation", StoreChecks.revokedDeviceIsPurged),
        ("store.expiration", StoreChecks.expiredGrantNeedsPairing),
        ("store.tablette", StoreChecks.tabletIsReadOnly),
        ("store.revalidation", StoreChecks.restoreRevalidatesSelection),
        ("store.liste-vide", StoreChecks.emptyHostShowsEmptyState),
        ("store.changement-appareil", StoreChecks.switchingDeviceStartsClean),
        ("store.quitter", StoreChecks.leaveTrialForgetsEverything),
    ]
}
