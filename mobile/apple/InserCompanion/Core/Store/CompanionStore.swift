import Foundation
import Observation

/// État de l'application : un mode (vierge ou essai synthétique), une sélection restaurable
/// et trois chargements annulables (hôtes, sessions, fil). Chaque chargement porte une
/// génération : une réponse arrivée après un changement de sélection est ignorée.
@MainActor
@Observable
final class CompanionStore {
    enum Mode: Equatable {
        /// Démarrage vierge : aucun hôte associé, aucune donnée chargée.
        case blank
        /// Essai synthétique ouvert délibérément sur un appareil de `fixtures.json`.
        case trial(TrialProfile)
    }

    private(set) var mode: Mode = .blank
    private(set) var profiles: Loadable<[TrialProfile]> = .idle
    private(set) var hosts: [HostEntry] = []
    private(set) var selection = Selection()
    private(set) var sessions: Loadable<[SessionView]> = .idle
    private(set) var thread: Loadable<ThreadContent> = .idle
    private(set) var notice: Notice?
    private(set) var conditions: TrialConditions

    private let persistence: StatePersistence
    private let openBackend: @MainActor (TrialConditions) throws -> TrialBackend
    @ObservationIgnored private var backend: TrialBackend?
    @ObservationIgnored private var started = false
    @ObservationIgnored private var hostsGeneration = 0
    @ObservationIgnored private var sessionsGeneration = 0
    @ObservationIgnored private var threadGeneration = 0
    @ObservationIgnored private(set) var hostsTask: Task<Void, Never>?
    @ObservationIgnored private(set) var sessionsTask: Task<Void, Never>?
    @ObservationIgnored private(set) var threadTask: Task<Void, Never>?
    /// Nombre d'ouvertures du double : zéro tant que l'utilisateur n'a rien demandé.
    @ObservationIgnored private(set) var backendOpenings = 0

    init(
        persistence: StatePersistence,
        conditions: TrialConditions = TrialConditions(),
        openBackend: @escaping @MainActor (TrialConditions) throws -> TrialBackend
    ) {
        self.persistence = persistence
        self.conditions = conditions
        self.openBackend = openBackend
    }

    // MARK: Lecture

    var profile: TrialProfile? {
        if case .trial(let profile) = mode { return profile }
        return nil
    }

    var selectedHost: HostInfo? {
        guard let id = selection.hostId else { return nil }
        return hosts.first { $0.id == id }?.state.value
    }

    var hostIds: [String] { hosts.map { $0.id } }

    /// Liaison de la colonne des hôtes.
    var hostSelection: String? {
        get { selection.hostId }
        set { selectHost(newValue) }
    }

    /// Liaison de la colonne des sessions.
    var sessionSelection: String? {
        get { selection.sessionId }
        set { selectSession(newValue) }
    }

    // MARK: Cycle de vie

    /// Démarrage : vierge sans état enregistré, sinon reprise revalidée de l'essai précédent.
    func start() {
        guard !started else { return }
        started = true
        guard mode == .blank, let saved = persistence.load() else { return }
        guard let backend = openIfNeeded() else {
            persistence.clear()
            return
        }
        guard let profile = backend.profiles.first(where: { $0.device == saved.device && $0.account == saved.account }) else {
            persistence.clear()
            self.backend = nil
            notice = .selectionDropped(.notPaired)
            return
        }
        profiles = .content(backend.profiles)
        enter(profile, selection: saved.selection)
    }

    /// Action délibérée : charge la liste des appareils synthétiques, sans rien sélectionner.
    func prepareTrial() {
        guard let backend = openIfNeeded() else { return }
        profiles = .content(backend.profiles)
    }

    func openTrial(_ profile: TrialProfile) {
        guard let backend = openIfNeeded(), backend.profiles.contains(profile) else { return }
        notice = nil
        enter(profile, selection: Selection())
    }

    /// Quitte l'essai : tâches annulées, mémoire et état enregistré effacés, retour au vierge.
    func leaveTrial() {
        cancelAll()
        mode = .blank
        hosts = []
        selection = Selection()
        sessions = .idle
        thread = .idle
        notice = nil
        profiles = .idle
        backend = nil
        persistence.clear()
    }

    /// Retour au premier plan : revalide l'association puis la sélection, sans vider l'écran.
    func resume() {
        guard profile != nil else { return }
        loadHosts(keepContent: true)
    }

    func retry() {
        resume()
    }

    func dismissNotice() {
        notice = nil
    }

    func setConditions(_ next: TrialConditions) {
        conditions = next
        guard let apply = backend?.applyConditions else { return }
        Task { [weak self] in
            await apply(next)
            self?.resume()
        }
    }

    // MARK: Sélection

    func selectHost(_ id: String?) {
        guard profile != nil, selection.hostId != id else { return }
        selection = Selection(hostId: id)
        persist()
        stopThread()
        loadSessions(keepContent: false)
    }

    func selectSession(_ id: String?) {
        guard profile != nil, selection.sessionId != id else { return }
        guard let id else {
            selection.projectId = nil
            selection.sessionId = nil
            persist()
            stopThread()
            return
        }
        guard let session = sessions.value?.first(where: { $0.sessionId == id }) else { return }
        selection.projectId = session.projectId
        selection.sessionId = id
        persist()
        loadThread(keepContent: false)
    }

    /// Attend la fin des chargements en cours, y compris ceux qu'ils déclenchent.
    func settle() async {
        var previous: [Int] = []
        while true {
            let marks = [hostsGeneration, sessionsGeneration, threadGeneration]
            if marks == previous { return }
            previous = marks
            await hostsTask?.value
            await sessionsTask?.value
            await threadTask?.value
        }
    }

    // MARK: Interne

    private func openIfNeeded() -> TrialBackend? {
        if let backend { return backend }
        do {
            let opened = try openBackend(conditions)
            backendOpenings += 1
            backend = opened
            return opened
        } catch {
            notice = .contractUnavailable
            profiles = .failure(.contractUnavailable)
            return nil
        }
    }

    private func enter(_ profile: TrialProfile, selection: Selection) {
        cancelAll()
        mode = .trial(profile)
        self.selection = selection
        sessions = .idle
        thread = .idle
        persist()
        loadHosts(keepContent: false)
    }

    private func persist() {
        guard let profile else { return }
        persistence.save(SavedState(device: profile.device, account: profile.account, selection: selection))
    }

    private func cancelAll() {
        hostsTask?.cancel()
        sessionsTask?.cancel()
        threadTask?.cancel()
        hostsGeneration += 1
        sessionsGeneration += 1
        threadGeneration += 1
    }

    private func stopThread() {
        threadTask?.cancel()
        threadGeneration += 1
        thread = .idle
    }

    private func markHost(_ id: String, _ state: Loadable<HostInfo>) {
        guard let index = hosts.firstIndex(where: { $0.id == id }) else { return }
        hosts[index].state = state
    }

    /// Révocation : la sélection et tout ce qui est gardé en mémoire pour cet hôte disparaît.
    /// Une copie déjà hors ligne n'est pas effaçable à distance.
    private func purge(host hostId: String) {
        guard selection.hostId == hostId else { return }
        let hadData = selection.sessionId != nil || sessions.value != nil || thread.value != nil
        selection.projectId = nil
        selection.sessionId = nil
        persist()
        stopThread()
        sessionsTask?.cancel()
        sessionsGeneration += 1
        sessions = .failure(.revoked)
        if hadData { notice = .purged(hostId: hostId) }
    }

    // MARK: Hôtes

    private func loadHosts(keepContent: Bool) {
        hostsTask?.cancel()
        hostsGeneration += 1
        let generation = hostsGeneration
        guard let profile, let backend else { return }
        if !keepContent || hosts.isEmpty {
            hosts = backend.hostIds.map { HostEntry(id: $0, state: .loading) }
            if selection.hostId != nil { sessions = .loading }
        }
        let ids = backend.hostIds
        let nowMs = backend.nowMs
        let transport = backend.transport
        hostsTask = Task { [weak self] in
            let results = await CompanionStore.hello(ids: ids, identity: profile, nowMs: nowMs, transport: transport)
            self?.applyHosts(results, generation: generation)
        }
    }

    nonisolated private static func hello(
        ids: [String],
        identity: TrialProfile,
        nowMs: Int,
        transport: any MobileTransport
    ) async -> [String: Loadable<HostInfo>] {
        await withTaskGroup(of: (String, Loadable<HostInfo>).self, returning: [String: Loadable<HostInfo>].self) { group in
            for id in ids {
                group.addTask {
                    let state = await CompanionStore.fetchHello(host: id, identity: identity, nowMs: nowMs, transport: transport)
                    return (id, state)
                }
            }
            var results: [String: Loadable<HostInfo>] = [:]
            for await (id, state) in group {
                results[id] = state
            }
            return results
        }
    }

    nonisolated private static func fetchHello(
        host: String,
        identity: TrialProfile,
        nowMs: Int,
        transport: any MobileTransport
    ) async -> Loadable<HostInfo> {
        let call = ContractCall(host: host, device: identity.device, account: identity.account, method: Method.hello.rawValue)
        let data: Data
        do {
            data = try await transport.send(call)
        } catch {
            return .failure(Failure(transport: error))
        }
        let gate = Gate(reply: data)
        switch gate.access {
        case .failure(let degraded):
            return .failure(Failure(degraded: degraded))
        case .success(let capabilities):
            guard let hello = gate.hello,
                  hello.host.id == host,
                  hello.device == identity.device,
                  hello.account == identity.account
            else { return .failure(.inconsistent) }
            if nowMs >= hello.expiresAtMs { return .failure(.grantExpired) }
            return .content(HostInfo(hello: hello, capabilities: Capability.ordered(capabilities)))
        }
    }

    private func applyHosts(_ results: [String: Loadable<HostInfo>], generation: Int) {
        guard generation == hostsGeneration, let backend, profile != nil else { return }
        hosts = backend.hostIds.map { HostEntry(id: $0, state: results[$0] ?? .failure(.unknown)) }
        for entry in hosts where entry.state == .failure(.revoked) {
            purge(host: entry.id)
        }
        revalidateHost()
    }

    /// Reprise : la sélection n'est gardée que si l'hôte l'autorise encore. Un hôte injoignable
    /// garde la sélection (aucune bascule vers une autre machine) ; un refus la réduit à l'hôte.
    private func revalidateHost() {
        guard let hostId = selection.hostId else {
            sessions = .idle
            stopThread()
            return
        }
        guard let entry = hosts.first(where: { $0.id == hostId }) else {
            selection = Selection()
            persist()
            stopThread()
            sessions = .idle
            notice = .selectionDropped(.notFound)
            return
        }
        switch entry.state {
        case .content(let info):
            if let project = selection.projectId, !info.hello.projects.contains(project) {
                selection.projectId = nil
                selection.sessionId = nil
                persist()
                stopThread()
                notice = .sessionDropped
            }
            loadSessions(keepContent: true)
        case .failure(let failure) where failure.isTransient:
            sessionsTask?.cancel()
            sessionsGeneration += 1
            sessions = .failure(failure)
            if selection.sessionId != nil {
                threadTask?.cancel()
                threadGeneration += 1
                thread = .failure(failure)
            }
        case .failure(let failure):
            if selection.sessionId != nil || selection.projectId != nil {
                selection.projectId = nil
                selection.sessionId = nil
                persist()
                if notice == nil { notice = .selectionDropped(failure) }
            }
            stopThread()
            sessionsTask?.cancel()
            sessionsGeneration += 1
            sessions = .failure(failure)
        case .idle, .loading, .empty:
            sessions = .loading
        }
    }

    // MARK: Sessions

    private func loadSessions(keepContent: Bool) {
        sessionsTask?.cancel()
        sessionsGeneration += 1
        let generation = sessionsGeneration
        guard let profile, let backend, let hostId = selection.hostId else {
            sessions = .idle
            return
        }
        guard let entry = hosts.first(where: { $0.id == hostId }) else {
            sessions = .failure(.notFound)
            return
        }
        guard case .content(let info) = entry.state else {
            if let failure = entry.state.failure {
                sessions = .failure(failure)
            } else {
                sessions = .loading
            }
            return
        }
        guard info.capabilities.contains(.sessionsRead) else {
            sessions = .failure(.capabilityMissing(.sessionsRead))
            stopThread()
            return
        }
        if !(keepContent && sessions.value != nil) {
            sessions = .loading
        }
        let call = ContractCall(host: hostId, device: profile.device, account: profile.account, method: Method.sessions.rawValue)
        let transport = backend.transport
        let projects = info.hello.projects
        sessionsTask = Task { [weak self] in
            let result = await CompanionStore.fetch(Sessions.self, call: call, transport: transport)
            self?.applySessions(result, hostId: hostId, projects: projects, generation: generation)
        }
    }

    nonisolated private static func fetch<Value: Decodable & Sendable>(
        _ type: Value.Type,
        call: ContractCall,
        transport: any MobileTransport
    ) async -> Result<Value, Failure> {
        do {
            let data = try await transport.send(call)
            switch ContractReply.decode(type, from: data) {
            case .success(let value): return .success(value)
            case .failure(let refusal): return .failure(Failure(refusal: refusal))
            }
        } catch {
            return .failure(Failure(transport: error))
        }
    }

    private func applySessions(_ result: Result<Sessions, Failure>, hostId: String, projects: [String], generation: Int) {
        // Réponse tardive : une autre sélection a été faite depuis l'appel.
        guard generation == sessionsGeneration, selection.hostId == hostId else { return }
        switch result {
        case .failure(let failure):
            if failure == .revoked {
                markHost(hostId, .failure(.revoked))
                purge(host: hostId)
                return
            }
            sessions = .failure(failure)
            if failure.isTransient, selection.sessionId != nil {
                threadTask?.cancel()
                threadGeneration += 1
                thread = .failure(failure)
            } else if !failure.isTransient {
                stopThread()
            }
        case .success(let reply):
            guard reply.host.id == hostId else {
                sessions = .failure(.inconsistent)
                stopThread()
                return
            }
            let allowed = Set(projects)
            let list = reply.sessions.filter { $0.hostId == hostId && allowed.contains($0.projectId) }
            sessions = list.isEmpty ? .empty : .content(list)
            guard let sessionId = selection.sessionId else { return }
            let match = list.first { session in
                session.sessionId == sessionId && (selection.projectId == nil || session.projectId == selection.projectId)
            }
            if let match {
                if selection.projectId != match.projectId {
                    selection.projectId = match.projectId
                    persist()
                }
                loadThread(keepContent: true)
            } else {
                selection.projectId = nil
                selection.sessionId = nil
                persist()
                stopThread()
                notice = .sessionDropped
            }
        }
    }

    // MARK: Fil

    private func loadThread(keepContent: Bool) {
        threadTask?.cancel()
        threadGeneration += 1
        let generation = threadGeneration
        guard let profile, let backend,
              let hostId = selection.hostId,
              let sessionId = selection.sessionId,
              let session = sessions.value?.first(where: { $0.sessionId == sessionId }),
              let info = selectedHost
        else {
            thread = .idle
            return
        }
        guard info.capabilities.contains(.threadRead) else {
            thread = .failure(.capabilityMissing(.threadRead))
            return
        }
        let keep = keepContent && (thread.value.map { $0.host.id == hostId && $0.sessionId == sessionId } ?? false)
        if !keep {
            thread = .loading
        }
        let call = ContractCall(
            host: hostId,
            device: profile.device,
            account: profile.account,
            method: Method.snapshot.rawValue,
            params: ["sessionId": .string(sessionId)]
        )
        let transport = backend.transport
        threadTask = Task { [weak self] in
            let result = await CompanionStore.fetch(Snapshot.self, call: call, transport: transport)
            self?.applyThread(result, session: session, info: info, generation: generation)
        }
    }

    private func applyThread(_ result: Result<Snapshot, Failure>, session: SessionView, info: HostInfo, generation: Int) {
        guard generation == threadGeneration,
              selection.hostId == session.hostId,
              selection.sessionId == session.sessionId
        else { return }
        switch result {
        case .failure(let failure):
            if failure == .revoked {
                markHost(session.hostId, .failure(.revoked))
                purge(host: session.hostId)
                return
            }
            thread = .failure(failure)
        case .success(let snapshot):
            var timeline = Timeline(hostId: session.hostId, sessionId: session.sessionId)
            guard timeline.apply(snapshot: snapshot) == .replaced,
                  snapshot.projectId == session.projectId,
                  let cursor = timeline.cursor
            else {
                thread = .failure(.inconsistent)
                return
            }
            thread = .content(ThreadContent(
                host: snapshot.host,
                projectId: snapshot.projectId,
                projectLabel: session.projectLabel,
                sessionId: snapshot.sessionId,
                title: session.title,
                state: session.state,
                turn: session.turn,
                complete: snapshot.complete,
                cursor: cursor,
                events: timeline.events,
                active: timeline.active,
                capabilities: info.capabilities
            ))
        }
    }
}
