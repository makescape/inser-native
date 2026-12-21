import Foundation

// Double local et déterministe de deux hôtes, port de
// `crates/inser-core/src/harness/mobile/double.rs`. Il lit `fixtures.json` (données sources) et
// ne rend que la projection v1 autorisée pour l'appareil. Les sources ne sortent jamais du double.

// MARK: - Données sources

struct FixtureDevice: Decodable, Sendable {
    let id: String
    let account: String
    let form: String
}

struct FixtureGrant: Decodable, Sendable {
    let device: String
    let account: String
    let grantVersion: Int
    let projects: [String]
    let capabilities: [Capability]
    let expiresAtMs: Int
    let revoked: Bool
}

struct FixtureAlert: Decodable, Sendable {
    let id: String
    let device: String
    let request: String
}

struct ProjectSource: Decodable, Sendable {
    let id: String
    let label: String
}

struct JournalSource: Decodable, Sendable {
    let epoch: String
    /// Premier `seq` encore conservé.
    let retainedFrom: Int
    var events: [Event]

    var head: Int { events.last?.seq ?? max(0, retainedFrom - 1) }
}

struct SessionSource: Decodable, Sendable {
    let id: String
    let project: String
    let title: String
    let state: String
    let turn: Int
    var journal: JournalSource
}

struct DiffRepeat: Decodable, Sendable {
    let line: String
    let times: Int
}

struct RequestSource: Decodable, Sendable {
    let id: String
    let session: String
    let turn: Int
    var revision: Int
    let effect: String
    let summary: String
    let sensitive: Bool
    let expiresAtMs: Int
    var diff: [String]
    /// N'existe que dans les données sources : évite d'écrire 250 lignes à la main.
    let diffRepeat: DiffRepeat?
    var resolution: Resolution?

    func state(nowMs: Int) -> RequestState {
        if resolution != nil { return .resolved }
        return nowMs >= expiresAtMs ? .expired : .open
    }
}

struct HostSource: Decodable, Sendable {
    let id: String
    let label: String
    let offered: [Capability]
    let grants: [FixtureGrant]
    let alerts: [FixtureAlert]
    let projects: [ProjectSource]
    var sessions: [SessionSource]
    var requests: [RequestSource]
}

struct FixtureFile: Decodable, Sendable {
    let contract: String
    let nowMs: Int
    let accounts: [String]
    let devices: [FixtureDevice]
    let hosts: [HostSource]
}

// MARK: - Projection

/// Périmètre effectif d'un appareil sur un hôte. Une capacité accordée mais non offerte
/// n'est pas effective.
struct Access: Sendable {
    let projects: Set<String>
    let capabilities: Set<Capability>

    init(offered: [Capability], granted: [Capability], projects: [String]) {
        self.projects = Set(projects)
        self.capabilities = Set(granted.filter { offered.contains($0) })
    }

    func require(_ capability: Capability) throws {
        if !capabilities.contains(capability) {
            throw Refusal(.capabilityMissing, capability: capability)
        }
    }
}

/// Aperçu borné en lignes et en octets, coupé sur une frontière de caractère.
func boundDiff(_ lines: [String]) -> DiffPreview {
    var budget = MobileContract.limits.diffBytes
    var kept: [String] = []
    var truncated = false
    for line in lines {
        if kept.count == MobileContract.limits.diffLines || budget == 0 {
            truncated = true
            break
        }
        let bytes = Array(line.utf8)
        if bytes.count <= budget {
            budget -= bytes.count
            kept.append(line)
        } else {
            var end = budget
            while end > 0 && (bytes[end] & 0xC0) == 0x80 {
                end -= 1
            }
            kept.append(String(decoding: bytes[0..<end], as: UTF8.self))
            truncated = true
            break
        }
    }
    return DiffPreview(lines: kept, totalLines: lines.count, truncated: truncated)
}

extension HostSource {
    var ref: HostRef { HostRef(id: id, label: label) }

    func projectLabel(_ projectId: String) -> String {
        projects.first { $0.id == projectId }?.label ?? ""
    }

    /// Hors périmètre et inexistant donnent la même réponse : l'existence n'est pas révélée.
    func session(_ access: Access, _ sessionId: String, hidden: Bool) throws -> SessionSource {
        guard !hidden,
              let session = sessions.first(where: { $0.id == sessionId && access.projects.contains($0.project) })
        else { throw Refusal(.notFound) }
        return session
    }

    func active(_ sessionId: String, nowMs: Int) -> [ActiveRequest] {
        requests
            .filter { $0.session == sessionId && $0.state(nowMs: nowMs) == .open }
            .map { ActiveRequest(requestId: $0.id, revision: $0.revision, turn: $0.turn) }
    }

    func sessionList(_ access: Access, nowMs: Int, hidden: Bool) throws -> Sessions {
        try access.require(.sessionsRead)
        let visible = hidden ? [] : sessions.filter { access.projects.contains($0.project) }
        let views = visible.map { session in
            SessionView(
                hostId: id,
                projectId: session.project,
                projectLabel: projectLabel(session.project),
                sessionId: session.id,
                title: session.title,
                state: session.state,
                turn: session.turn,
                activeRequests: active(session.id, nowMs: nowMs).count
            )
        }
        return Sessions(host: ref, sessions: views)
    }

    func snapshot(_ access: Access, sessionId: String, nowMs: Int, hidden: Bool) throws -> Snapshot {
        try access.require(.threadRead)
        let session = try self.session(access, sessionId, hidden: hidden)
        let journal = session.journal
        let tail = max(0, journal.events.count - MobileContract.limits.snapshotEvents)
        return Snapshot(
            host: ref,
            projectId: session.project,
            sessionId: session.id,
            cursor: Cursor(epoch: journal.epoch, seq: journal.head),
            complete: journal.retainedFrom <= 1 && tail == 0,
            events: Array(journal.events[tail...]),
            activeRequests: active(session.id, nowMs: nowMs)
        )
    }

    /// Une page après `after`. Autre époque, curseur futur ou début purgé : `cursor_gap`.
    func page(_ access: Access, sessionId: String, after: Cursor, limit: Int, hidden: Bool) throws -> Page {
        try access.require(.threadRead)
        let session = try self.session(access, sessionId, hidden: hidden)
        let journal = session.journal
        if after.epoch != journal.epoch || after.seq > journal.head || after.seq + 1 < journal.retainedFrom {
            throw Refusal(.cursorGap)
        }
        let bounded = min(max(limit, 1), MobileContract.limits.eventsPerPage)
        let pending = journal.events.filter { $0.seq > after.seq }
        let events = Array(pending.prefix(bounded))
        return Page(
            host: ref,
            sessionId: session.id,
            after: after,
            limit: bounded,
            events: events,
            next: Cursor(epoch: journal.epoch, seq: events.last?.seq ?? after.seq),
            more: pending.count > events.count
        )
    }

    func request(_ access: Access, requestId: String, nowMs: Int, hidden: Bool) throws -> RequestView {
        try access.require(.diffRead)
        guard let request = requests.first(where: { $0.id == requestId }) else { throw Refusal(.notFound) }
        let session = try self.session(access, request.session, hidden: hidden)
        return RequestView(
            hostId: id,
            projectId: session.project,
            sessionId: session.id,
            turn: request.turn,
            requestId: request.id,
            revision: request.revision,
            effect: request.effect,
            summary: request.summary,
            sensitive: request.sensitive,
            state: request.state(nowMs: nowMs),
            expiresAtMs: request.expiresAtMs,
            diff: boundDiff(request.diff),
            resolution: request.resolution
        )
    }

    /// Cible d'une alerte : de quoi relire la demande, sans son contenu ni aucune action.
    func alertTarget(_ access: Access, requestId: String, hidden: Bool) throws -> AlertRef {
        try access.require(.sessionsRead)
        guard let request = requests.first(where: { $0.id == requestId }) else { throw Refusal(.notFound) }
        let session = try self.session(access, request.session, hidden: hidden)
        return AlertRef(hostId: id, sessionId: session.id, requestId: request.id)
    }

    /// Ajoute un événement en fin de journal avec le `seq` suivant.
    mutating func append(sessionId: String, event: Event) {
        guard let index = sessions.firstIndex(where: { $0.id == sessionId }) else { return }
        var event = event
        event.seq = sessions[index].journal.head + 1
        sessions[index].journal.events.append(event)
    }
}

// MARK: - Double

actor SyntheticHostDouble: MobileTransport {
    /// Conditions d'essai réglables à la main ou par argument de lancement : hôte injoignable,
    /// hôte sans session, latence (réponse tardive) et respect de l'annulation.
    struct Conditions: Equatable, Sendable {
        var unreachable: Set<String> = []
        var withoutSessions: Set<String> = []
        var latencyMs: [String: Int] = [:]
        var honorsCancellation = true
    }

    private struct ReceiptKey: Hashable {
        let device: String
        let key: String
    }

    private struct HostState {
        var source: HostSource
        var receipts: [ReceiptKey: Receipt] = [:]
        var writes = 0
    }

    let nowMs: Int
    let profiles: [TrialProfile]
    let hostIds: [String]
    private let accounts: [String: String]
    private var hosts: [HostState]
    private var conditions: Conditions

    init(fixtures data: Data, conditions: Conditions = Conditions()) throws {
        let file = try JSONDecoder().decode(FixtureFile.self, from: data)
        guard file.contract == MobileContract.version else { throw Refusal.incompatible() }
        nowMs = file.nowMs
        profiles = file.devices.map { TrialProfile(device: $0.id, account: $0.account, form: $0.form) }
        hostIds = file.hosts.map { $0.id }
        accounts = Dictionary(file.devices.map { ($0.id, $0.account) }, uniquingKeysWith: { first, _ in first })
        hosts = file.hosts.map { raw in
            var source = raw
            for index in source.requests.indices {
                if let repeated = source.requests[index].diffRepeat {
                    source.requests[index].diff += Array(repeating: repeated.line, count: repeated.times)
                }
            }
            return HostState(source: source)
        }
        self.conditions = conditions
    }

    static func load(from directory: URL, conditions: Conditions = Conditions()) throws -> SyntheticHostDouble {
        let data = try Data(contentsOf: directory.appendingPathComponent("fixtures.json"))
        return try SyntheticHostDouble(fixtures: data, conditions: conditions)
    }

    func setConditions(_ conditions: Conditions) {
        self.conditions = conditions
    }

    /// Décisions admises depuis un appareil : la seule écriture du contrat.
    func writes(host: String) -> Int {
        hosts.first { $0.source.id == host }?.writes ?? 0
    }

    func account(of device: String) -> String {
        accounts[device] ?? ""
    }

    func send(_ call: ContractCall) async throws -> Data {
        let delay = conditions.latencyMs[call.host] ?? 0
        let honors = conditions.honorsCancellation
        if delay > 0 {
            try await Self.pause(milliseconds: delay, honoringCancellation: honors)
        }
        if honors {
            try Task.checkCancellation()
        }
        if conditions.unreachable.contains(call.host) || !hostIds.contains(call.host) {
            throw TransportError.unreachable
        }
        return respond(call)
    }

    private static func pause(milliseconds: Int, honoringCancellation: Bool) async throws {
        if honoringCancellation {
            try await Task.sleep(nanoseconds: UInt64(milliseconds) * 1_000_000)
        } else {
            await withCheckedContinuation { (continuation: CheckedContinuation<Void, Never>) in
                DispatchQueue.global().asyncAfter(deadline: .now() + .milliseconds(milliseconds)) {
                    continuation.resume()
                }
            }
        }
    }

    /// Une action faite sur le poste, hors du client mobile (vecteurs `hostAction`).
    func hostAction(host: String, action: JSONValue) throws {
        guard let h = hosts.firstIndex(where: { $0.source.id == host }) else { throw TransportError.unreachable }
        if let id = action["revise"]?.string {
            guard let r = hosts[h].source.requests.firstIndex(where: { $0.id == id }) else {
                throw Refusal(.notFound)
            }
            hosts[h].source.requests[r].revision += 1
            let request = hosts[h].source.requests[r]
            hosts[h].source.append(
                sessionId: request.session,
                event: Event(seq: 0, kind: "request.revised", turn: request.turn, requestId: id, revision: request.revision)
            )
        } else if let id = action["resolve"]?.string,
                  let decision = action["decision"]?.string.flatMap(Decision.init(rawValue:)) {
            guard let r = hosts[h].source.requests.firstIndex(where: { $0.id == id }) else {
                throw Refusal(.notFound)
            }
            let request = hosts[h].source.requests[r]
            hosts[h].source.requests[r].resolution = Resolution(
                decision: decision, revision: request.revision, atMs: nowMs, by: .host
            )
            hosts[h].source.append(
                sessionId: request.session,
                event: Event(seq: 0, kind: "request.resolved", turn: request.turn, requestId: id, revision: request.revision)
            )
        } else {
            throw Refusal(.invalidParams)
        }
    }

    /// L'enveloppe que verrait l'appareil, sans latence ni condition d'essai.
    func respond(_ call: ContractCall) -> Data {
        do {
            return try answer(call)
        } catch let refusal as Refusal {
            return Self.encode(FailureEnvelope(error: refusal))
        } catch {
            return Self.encode(FailureEnvelope(error: Refusal(.invalidParams)))
        }
    }

    private static func encode<Value: Encodable>(_ value: Value) -> Data {
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.sortedKeys]
        return (try? encoder.encode(value)) ?? Data()
    }

    private static func ok<Value: Encodable>(_ value: Value) -> Data {
        encode(SuccessEnvelope(ok: value))
    }

    private func answer(_ call: ContractCall) throws -> Data {
        guard call.contract == MobileContract.version, let method = Method(rawValue: call.method) else {
            throw Refusal.incompatible()
        }
        guard let h = hosts.firstIndex(where: { $0.source.id == call.host }) else { throw Refusal(.notPaired) }
        let source = hosts[h].source
        guard let grant = source.grants.first(where: { $0.device == call.device && $0.account == call.account }) else {
            throw Refusal(.notPaired)
        }
        if grant.revoked { throw Refusal(.revoked) }
        if nowMs >= grant.expiresAtMs { throw Refusal(.grantExpired) }
        let access = Access(offered: source.offered, granted: grant.capabilities, projects: grant.projects)
        if let needed = method.needs, !access.capabilities.contains(needed) {
            throw Refusal(.capabilityMissing, capability: needed)
        }
        let hidden = conditions.withoutSessions.contains(call.host)
        let params = call.params
        func text(_ key: String) throws -> String {
            guard let value = params[key]?.string else { throw Refusal(.invalidParams) }
            return value
        }
        switch method {
        case .hello:
            let hello = Hello(
                host: source.ref,
                device: grant.device,
                account: grant.account,
                grantVersion: grant.grantVersion,
                projects: Array(Set(grant.projects)).sorted(),
                offered: source.offered,
                capabilities: Capability.ordered(access.capabilities),
                expiresAtMs: grant.expiresAtMs,
                limits: MobileContract.limits
            )
            return Self.ok(hello)
        case .sessions:
            return try Self.ok(source.sessionList(access, nowMs: nowMs, hidden: hidden))
        case .snapshot:
            let sessionId = try text("sessionId")
            return try Self.ok(source.snapshot(access, sessionId: sessionId, nowMs: nowMs, hidden: hidden))
        case .events:
            guard let after = params["after"].flatMap(Cursor.init(json:)),
                  let limit = params["limit"]?.int, limit >= 0
            else { throw Refusal(.invalidParams) }
            let sessionId = try text("sessionId")
            return try Self.ok(source.page(access, sessionId: sessionId, after: after, limit: limit, hidden: hidden))
        case .request:
            let requestId = try text("requestId")
            return try Self.ok(RequestReply(request: source.request(access, requestId: requestId, nowMs: nowMs, hidden: hidden)))
        case .alertOpen:
            let id = try text("alert")
            guard let alert = source.alerts.first(where: { $0.id == id && $0.device == call.device }) else {
                throw Refusal(.notFound)
            }
            return try Self.ok(source.alertTarget(access, requestId: alert.request, hidden: hidden))
        case .receipt:
            let keyText = try text("key")
            let key = ReceiptKey(device: call.device, key: keyText)
            guard let receipt = hosts[h].receipts[key] else { throw Refusal(.receiptUnknown) }
            return Self.ok(ReceiptReply(receipt: receipt))
        case .decide:
            let receipt = try decide(host: h, access: access, device: call.device, params: params)
            return Self.ok(ReceiptReply(receipt: receipt))
        }
    }

    /// L'autorité simulée : idempotence par clé, puis état, échéance, révision et diff complet.
    private func decide(host h: Int, access: Access, device: String, params: [String: JSONValue]) throws -> Receipt {
        guard let call = DecideCall(params: params),
              !call.key.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
        else { throw Refusal(.invalidParams) }
        let key = ReceiptKey(device: device, key: call.key)
        if let existing = hosts[h].receipts[key] {
            guard existing.requestId == call.requestId,
                  existing.revision == call.revision,
                  existing.decision == call.decision
            else { throw Refusal(.keyConflict) }
            return existing
        }
        let view = try hosts[h].source.request(access, requestId: call.requestId, nowMs: nowMs, hidden: false)
        guard let r = hosts[h].source.requests.firstIndex(where: { $0.id == call.requestId }) else {
            throw Refusal(.notFound)
        }
        let request = hosts[h].source.requests[r]
        if let resolution = request.resolution { throw Refusal(.requestResolved, resolution: resolution) }
        if nowMs >= request.expiresAtMs { throw Refusal(.requestExpired) }
        if request.revision != call.revision { throw Refusal(.revisionChanged, revision: request.revision) }
        if request.sensitive && boundDiff(request.diff).truncated { throw Refusal(.diffIncomplete) }
        hosts[h].source.requests[r].resolution = Resolution(
            decision: call.decision, revision: call.revision, atMs: nowMs, by: .device
        )
        let receipt = Receipt(
            key: call.key,
            hostId: view.hostId,
            sessionId: view.sessionId,
            requestId: view.requestId,
            revision: call.revision,
            decision: call.decision,
            scope: call.scope,
            outcome: .applied,
            device: device,
            atMs: nowMs
        )
        hosts[h].source.append(
            sessionId: receipt.sessionId,
            event: Event(seq: 0, kind: "request.resolved", turn: request.turn, requestId: request.id, revision: request.revision)
        )
        hosts[h].receipts[key] = receipt
        hosts[h].writes += 1
        return receipt
    }
}
