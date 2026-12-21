import Foundation

/// Le fil suivi par le client : un seul hôte, une seule session, un curseur.
/// Port de `Timeline` (`crates/inser-core/src/harness/mobile.rs`), rejoué contre `timeline.json`.
struct Timeline: Equatable, Sendable {
    enum Applied: Equatable, Sendable {
        /// L'instantané a remplacé l'état local.
        case replaced
        case applied(added: Int, duplicates: Int)
        /// Trou, autre époque ou aucun état : relire un instantané. L'état local est inchangé.
        case needSnapshot
        /// Réponse d'un autre hôte ou d'une autre session (réponse tardive) : ignorée.
        case otherSource
    }

    let hostId: String
    let sessionId: String
    private(set) var cursor: Cursor?
    private(set) var events: [Event] = []
    private(set) var active: [ActiveRequest] = []

    init(hostId: String, sessionId: String) {
        self.hostId = hostId
        self.sessionId = sessionId
    }

    private func ours(_ host: HostRef, _ session: String) -> Bool {
        host.id == hostId && session == sessionId
    }

    mutating func apply(snapshot: Snapshot) -> Applied {
        guard ours(snapshot.host, snapshot.sessionId) else { return .otherSource }
        let next = snapshot.cursor
        var ids = Set<String>()
        let invalidActive = snapshot.activeRequests.contains { request in
            request.requestId.isEmpty || request.revision == 0 || !ids.insert(request.requestId).inserted
        }
        let gap = zip(snapshot.events, snapshot.events.dropFirst()).contains { pair in
            pair.0.seq &+ 1 != pair.1.seq
        }
        let older = cursor.map { $0.epoch == next.epoch && next.seq < $0.seq } ?? false
        let tailMismatch = snapshot.events.last.map { $0.seq != next.seq } ?? false
        if next.epoch.isEmpty
            || older
            || snapshot.events.count > MobileContract.limits.snapshotEvents
            || tailMismatch
            || gap
            || invalidActive {
            return .needSnapshot
        }
        cursor = next
        events = snapshot.events
        active = snapshot.activeRequests
        return .replaced
    }

    /// Déduplique par `seq` et refuse tout trou avant de modifier quoi que ce soit.
    mutating func apply(page: Page) -> Applied {
        guard ours(page.host, page.sessionId) else { return .otherSource }
        guard let current = cursor else { return .needSnapshot }
        if page.after.epoch != current.epoch
            || page.next.epoch != current.epoch
            || page.after.seq > current.seq {
            return .needSnapshot
        }
        let lastSeq = page.events.last?.seq ?? page.after.seq
        if !(1...MobileContract.limits.eventsPerPage).contains(page.limit)
            || page.events.count > page.limit
            || page.next.seq != lastSeq
            || (page.events.isEmpty && page.more) {
            return .needSnapshot
        }
        var head = current.seq
        var fresh: [Event] = []
        var duplicates = 0
        var expected = page.after.seq
        for event in page.events {
            let requestEvent = event.kind == "request.opened" || event.kind == "request.revised"
            let malformed = requestEvent
                && ((event.revision ?? 0) == 0 || event.turn == nil || (event.requestId ?? "").isEmpty)
            if expected &+ 1 != event.seq || malformed {
                return .needSnapshot
            }
            expected = event.seq
            if event.seq <= head {
                if let known = events.first(where: { $0.seq == event.seq }), known != event {
                    return .needSnapshot
                }
                duplicates += 1
            } else if event.seq == head + 1 {
                head = event.seq
                fresh.append(event)
            } else {
                return .needSnapshot
            }
        }
        for event in fresh {
            fold(event)
        }
        events.append(contentsOf: fresh)
        cursor = Cursor(epoch: current.epoch, seq: head)
        return .applied(added: fresh.count, duplicates: duplicates)
    }

    private mutating func fold(_ event: Event) {
        guard let id = event.requestId else { return }
        let position = active.firstIndex { $0.requestId == id }
        switch (event.kind, position) {
        case ("request.opened", .some(let index)), ("request.revised", .some(let index)):
            active[index].revision = event.revision ?? active[index].revision
        case ("request.opened", .none), ("request.revised", .none):
            active.append(ActiveRequest(requestId: id, revision: event.revision ?? 1, turn: event.turn ?? 0))
        case ("request.resolved", .some(let index)),
             ("request.expired", .some(let index)),
             ("request.cancelled", .some(let index)):
            active.remove(at: index)
        default:
            break
        }
    }
}

enum Link: Sendable {
    case online, offline
}

/// État dégradé explicite rendu avant tout appel.
enum Degraded: Error, Equatable, Sendable {
    case incompatible
    case capabilityMissing(Capability)
    case refused(ErrorCode)
    /// Aucune commande différée : rien ne part ni n'est mis en file.
    case offline
    /// Une décision attend son reçu.
    case uncertain
}

/// Ce que le client peut tenter, d'après `mobile_hello`.
struct Gate: Sendable {
    let hello: Hello?
    let access: Result<Set<Capability>, Degraded>

    init(reply: Data) {
        switch ContractReply.decode(Hello.self, from: reply) {
        case .success(let hello):
            self.hello = hello
            if hello.host.id.isEmpty || hello.device.isEmpty || hello.account.isEmpty {
                access = .failure(.incompatible)
            } else {
                access = .success(Set(hello.capabilities.filter { hello.offered.contains($0) }))
            }
        case .failure(let refusal):
            hello = nil
            if refusal.code == .contractIncompatible || refusal.code == .unknown {
                access = .failure(.incompatible)
            } else {
                access = .failure(.refused(refusal.code))
            }
        }
    }

    var capabilities: Set<Capability> {
        (try? access.get()) ?? []
    }

    /// `nil` si l'appel peut partir, sinon l'état dégradé à afficher.
    func check(_ method: Method, link: Link) -> Degraded? {
        if link == .offline { return .offline }
        switch access {
        case .failure(let degraded):
            return degraded
        case .success(let capabilities):
            if let needed = method.needs, !capabilities.contains(needed) {
                return .capabilityMissing(needed)
            }
            return nil
        }
    }
}
