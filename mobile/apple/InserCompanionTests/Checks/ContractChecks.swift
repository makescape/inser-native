import Foundation
#if canImport(InserCompanion)
@testable import InserCompanion
#endif

/// Procédure indépendante de `mobile/contract/README.md`, côté client Apple.
@MainActor
enum ContractChecks {
    /// Étape 1 : chaque fichier porte `inser.mobile/1`.
    static func filesShareVersion() async throws {
        for name in ContractResources.files {
            let root = try ContractFixtures.json(name)
            try expect(root["contract"]?.string == MobileContract.version, "\(name) : version \(String(describing: root["contract"]))")
        }
    }

    /// La copie du paquet est identique, octet pour octet, aux sources (aucune copie divergente).
    static func bundledCopyMatchesSource() async throws {
        guard let bundled = ContractResources.directory(in: .main) else {
            // Exécutable macOS : aucune copie, les sources sont lues directement.
            for name in ContractResources.files {
                let path = ContractFixtures.sourceDirectory.appendingPathComponent(name).path
                try expect(FileManager.default.fileExists(atPath: path), "source absente : \(path)")
            }
            return
        }
        for name in ContractResources.files {
            let copy = try Data(contentsOf: bundled.appendingPathComponent(name))
            let source = try Data(contentsOf: ContractFixtures.sourceDirectory.appendingPathComponent(name))
            try expect(copy == source, "\(name) : la copie du paquet diverge des sources")
        }
    }

    /// Étape 2 : capacités, méthodes, bornes, codes et alerte correspondent aux types du client.
    static func contractMatchesClient() async throws {
        let contract = try ContractFixtures.json("contract.json")
        let limits = contract["limits"]
        try expect(limits?["eventsPerPage"]?.int == MobileContract.limits.eventsPerPage, "eventsPerPage")
        try expect(limits?["snapshotEvents"]?.int == MobileContract.limits.snapshotEvents, "snapshotEvents")
        try expect(limits?["diffLines"]?.int == MobileContract.limits.diffLines, "diffLines")
        try expect(limits?["diffBytes"]?.int == MobileContract.limits.diffBytes, "diffBytes")
        func strings(_ values: [String]) -> JSONValue {
            JSONValue.array(values.map { JSONValue.string($0) })
        }
        try expect(contract["capabilities"] == strings(Capability.allCases.map { $0.rawValue }), "capacités")
        var methods: [String: JSONValue] = [:]
        for method in Method.allCases {
            if let needed = method.needs {
                methods[method.rawValue] = JSONValue.string(needed.rawValue)
            } else {
                methods[method.rawValue] = JSONValue.null
            }
        }
        try expect(contract["methods"] == JSONValue.object(methods), "méthodes et capacités exigées")
        try expect(contract["writes"] == strings(Method.allCases.filter { $0.writes }.map { $0.rawValue }), "écritures")
        try expect(contract["decisions"] == strings(Decision.allCases.map { $0.rawValue }), "décisions")
        try expect(contract["scopes"] == strings(DecisionScope.allCases.map { $0.rawValue }), "portées")
        try expect(contract["requestStates"] == strings(RequestState.allCases.map { $0.rawValue }), "états")
        var errors: [String: JSONValue] = [:]
        for code in ErrorCode.known {
            errors[code.rawValue] = JSONValue.string(code.handling.rawValue)
        }
        try expect(contract["errors"] == .object(errors), "codes d'erreur et conduites")
        try expect(contract["unknownError"]?.string == ErrorCode.unknown.handling.rawValue, "code inconnu → reçu")
        try expect(
            Set((contract["alert"]?.array ?? []).compactMap { $0.string }) == MobileContract.alertKeys,
            "clés de l'alerte"
        )
    }

    /// Enveloppes : autre version incompatible, ambiguïté, illisible et code inconnu jamais un succès.
    static func envelopeRules() async throws {
        func reply(_ text: String) -> Result<Sessions, Refusal> {
            ContractReply.decode(Sessions.self, from: Data(text.utf8))
        }
        let other = reply(#"{"contract":"inser.mobile/2","ok":{"host":{"id":"h","label":"l"},"sessions":[]}}"#)
        try expect(other == .failure(Refusal(.contractIncompatible)), "autre version : \(other)")
        let missing = reply(#"{"ok":{"host":{"id":"h","label":"l"},"sessions":[]}}"#)
        try expect(missing == .failure(Refusal(.contractIncompatible)), "version absente : \(missing)")
        let both = reply(#"{"contract":"inser.mobile/1","ok":{"host":{"id":"h","label":"l"},"sessions":[]},"error":{"code":"not_found"}}"#)
        try expect(both == .failure(Refusal(.unknown)), "enveloppe ambiguë : \(both)")
        let future = reply(#"{"contract":"inser.mobile/1","error":{"code":"brand_new"}}"#)
        try expect(future == .failure(Refusal(.unknown)), "code inconnu : \(future)")
        try expect(ErrorCode.unknown.handling == .receipt, "code inconnu → lire le reçu")
        let shape = reply(#"{"contract":"inser.mobile/1","ok":{"sessions":"x"}}"#)
        try expect(shape == .failure(Refusal(.unknown)), "contenu illisible : \(shape)")
        let garbage = reply("pas du json")
        try expect(garbage == .failure(Refusal(.unknown)), "octets illisibles : \(garbage)")
        let missingCapability = reply(#"{"contract":"inser.mobile/1","error":{"code":"capability_missing","capability":"diff.read"}}"#)
        try expect(missingCapability == .failure(Refusal(.capabilityMissing, capability: .diffRead)), "capacité jointe")
        let extra = reply(#"{"contract":"inser.mobile/1","ok":{"host":{"id":"h","label":"l"},"sessions":[],"futur":1}}"#)
        try expect((try? extra.get())?.host.id == "h", "un champ facultatif inconnu est ignoré")
    }

    /// Alerte : exactement `{ contract, alert }`, sinon rejetée.
    static func alertPayloadIsStrict() async throws {
        try expect(AlertPayload.decode(Data(#"{"contract":"inser.mobile/1","alert":"alr-b-7d1"}"#.utf8))?.alert == "alr-b-7d1", "alerte exacte")
        try expect(AlertPayload.decode(Data(#"{"contract":"inser.mobile/1","alert":"alr-b-7d1","title":"x"}"#.utf8)) == nil, "champ en trop")
        try expect(AlertPayload.decode(Data(#"{"contract":"inser.mobile/2","alert":"alr-b-7d1"}"#.utf8)) == nil, "autre version")
        try expect(AlertPayload.decode(Data(#"{"contract":"inser.mobile/1"}"#.utf8)) == nil, "alerte absente")
        try expect(AlertPayload.decode(Data(#"{"contract":"inser.mobile/1","alert":""}"#.utf8)) == nil, "alerte vide")
    }

    /// Diff borné en lignes et en octets, coupé sur une frontière de caractère.
    static func boundDiffLimits() async throws {
        let long = boundDiff(Array(repeating: "+ligne", count: 250))
        try expect(long.lines.count == 200 && long.totalLines == 250 && long.truncated, "borne en lignes")
        let wide = String(repeating: "é", count: 9_000) // 18 000 octets
        let cut = boundDiff([wide])
        try expect(cut.truncated && cut.lines.count == 1, "borne en octets")
        try expect(cut.lines[0].utf8.count <= MobileContract.limits.diffBytes, "octets bornés")
        try expect(cut.lines[0].utf8.count % 2 == 0, "frontière de caractère respectée")
        let short = boundDiff(["-a", "+b"])
        try expect(!short.truncated && short.totalLines == 2, "diff court complet")
    }

    /// Étape 3 : chaque étape de `cases.json` sur le double Swift, décodée puis réencodée par
    /// les types du client, avec le décompte cumulé d'écritures.
    static func casesReplay() async throws {
        let file = try ContractFixtures.json("cases.json")
        let cases = file["cases"]?.array ?? []
        try expect(cases.count == 16, "16 cas attendus, \(cases.count) lus")
        var steps = 0
        for item in cases {
            let caseId = item["id"]?.string ?? "?"
            let double = try ContractFixtures.double()
            for (index, step) in (item["steps"]?.array ?? []).enumerated() {
                let label = "\(caseId)#\(index)"
                guard let host = step["host"]?.string else { throw CheckFailure(description: "\(label) : hôte absent") }
                if let action = step["hostAction"] {
                    try await double.hostAction(host: host, action: action)
                    continue
                }
                guard let device = step["device"]?.string, let method = step["method"]?.string else {
                    throw CheckFailure(description: "\(label) : appel incomplet")
                }
                let account: String
                if let explicit = step["account"]?.string {
                    account = explicit
                } else {
                    account = await double.account(of: device)
                }
                let call = ContractCall(
                    host: host,
                    device: device,
                    account: account,
                    contract: step["contract"]?.string ?? MobileContract.version,
                    method: method,
                    params: step["params"]?.object ?? [:]
                )
                let data = await double.respond(call)
                let actual = try JSONValue.parse(data)
                steps += 1
                if step["lose"]?.bool == true {
                    // Réponse perdue : rien n'est lu, seul le décompte d'écritures compte.
                } else if let expected = step["expect"] {
                    try expect(actual.contains(expected), "\(label) : \(actual) ne contient pas \(expected)")
                    try roundTrip(method: method, data: data, expected: expected, label: label)
                } else {
                    throw CheckFailure(description: "\(label) : ni attendu ni perte")
                }
                if let writes = step["writes"]?.int {
                    let count = await double.writes(host: host)
                    try expect(count == writes, "\(label) : \(count) écritures au lieu de \(writes)")
                }
            }
        }
        try expect(steps >= 40, "trop peu d'étapes rejouées : \(steps)")
    }

    /// Les champs présents dans `expect` survivent au décodage puis au réencodage du client.
    private static func roundTrip(method: String, data: Data, expected: JSONValue, label: String) throws {
        let encoder = JSONEncoder()
        func check<Value: Codable>(_ type: Value.Type) throws {
            switch ContractReply.decode(type, from: data) {
            case .success(let value):
                guard let wanted = expected["ok"] else {
                    throw CheckFailure(description: "\(label) : succès inattendu")
                }
                let again = try JSONValue.parse(encoder.encode(value))
                try expect(again.contains(wanted), "\(label) : réencodage \(again) perd \(wanted)")
            case .failure(let refusal):
                guard let wanted = expected["error"] else {
                    throw CheckFailure(description: "\(label) : refus inattendu \(refusal)")
                }
                let again = try JSONValue.parse(encoder.encode(refusal))
                try expect(again.contains(wanted), "\(label) : refus réencodé \(again) perd \(wanted)")
            }
        }
        switch Method(rawValue: method) {
        case .hello: try check(Hello.self)
        case .sessions: try check(Sessions.self)
        case .snapshot: try check(Snapshot.self)
        case .events: try check(Page.self)
        case .request: try check(RequestReply.self)
        case .alertOpen: try check(AlertRef.self)
        case .decide, .receipt: try check(ReceiptReply.self)
        case .none: try check(JSONValue.self)
        }
    }

    /// Étape 4 : `timeline.json` rejoué sur le suivi de fil du client, depuis un état vide.
    static func timelineReplay() async throws {
        let file = try ContractFixtures.json("timeline.json")
        guard let hostId = file["follow"]?["hostId"]?.string, let sessionId = file["follow"]?["sessionId"]?.string else {
            throw CheckFailure(description: "timeline.json : suivi absent")
        }
        var timeline = Timeline(hostId: hostId, sessionId: sessionId)
        let decoder = JSONDecoder()
        let encoder = JSONEncoder()
        let steps = file["steps"]?.array ?? []
        try expect(steps.count == 10, "10 étapes attendues, \(steps.count) lues")
        for step in steps {
            let id = step["id"]?.string ?? "?"
            guard let expected = step["expect"] else { throw CheckFailure(description: "\(id) : attendu absent") }
            let outcome: Timeline.Applied
            if let raw = step["snapshot"] {
                let snapshot = try decoder.decode(Snapshot.self, from: encoder.encode(raw))
                if let from = step["snapshotFromHost"] {
                    try await snapshotMatchesDouble(snapshot, from: from, label: id)
                }
                outcome = timeline.apply(snapshot: snapshot)
            } else if let raw = step["page"] {
                let page = try decoder.decode(Page.self, from: encoder.encode(raw))
                outcome = timeline.apply(page: page)
            } else {
                throw CheckFailure(description: "\(id) : ni instantané ni page")
            }
            switch (expected["outcome"]?.string, outcome) {
            case ("replaced", .replaced), ("need_snapshot", .needSnapshot), ("other_source", .otherSource):
                break
            case ("applied", .applied(let added, let duplicates)):
                try expect(added == expected["added"]?.int, "\(id) : ajoutés \(added)")
                try expect(duplicates == expected["duplicates"]?.int, "\(id) : doublons \(duplicates)")
            default:
                throw CheckFailure(description: "\(id) : issue \(outcome) au lieu de \(String(describing: expected["outcome"]))")
            }
            let cursor = try decoder.decode(Cursor.self, from: encoder.encode(expected["cursor"] ?? .null))
            try expect(timeline.cursor == cursor, "\(id) : curseur \(String(describing: timeline.cursor))")
            let seqs = (expected["seqs"]?.array ?? []).compactMap { $0.int }
            try expect(timeline.events.map { $0.seq } == seqs, "\(id) : seqs \(timeline.events.map { $0.seq })")
            let active = try decoder.decode([ActiveRequest].self, from: encoder.encode(expected["active"] ?? .array([])))
            try expect(timeline.active == active, "\(id) : demandes actives \(timeline.active)")
            try expect(!describe(timeline.events).contains(Forbidden.hostA), "\(id) : texte de A dans le fil de B")
        }
    }

    private static func snapshotMatchesDouble(_ snapshot: Snapshot, from: JSONValue, label: String) async throws {
        guard let host = from["host"]?.string, let device = from["device"]?.string, let session = from["sessionId"]?.string else {
            throw CheckFailure(description: "\(label) : snapshotFromHost incomplet")
        }
        let double = try ContractFixtures.double()
        let account = await double.account(of: device)
        let call = ContractCall(host: host, device: device, account: account, method: Method.snapshot.rawValue, params: ["sessionId": .string(session)])
        let served = ContractReply.decode(Snapshot.self, from: await double.respond(call))
        try expect(served == .success(snapshot), "\(label) : l'instantané du double diffère du vecteur")
    }

    /// `Gate` : capacités effectives d'après `mobile_hello`, état dégradé explicite sinon.
    static func gateFollowsHello() async throws {
        let double = try ContractFixtures.double()
        func gate(_ host: String, _ device: String) async -> Gate {
            let account = await double.account(of: device)
            return Gate(reply: await double.respond(ContractCall(host: host, device: device, account: account, method: Method.hello.rawValue)))
        }
        let phoneB = await gate("host-b", "dev-phone")
        try expect(phoneB.check(.decide, link: .online) == nil, "téléphone sur B : décision possible")
        try expect(phoneB.check(.decide, link: .offline) == .offline, "hors ligne : rien ne part")
        let tabletB = await gate("host-b", "dev-tablet")
        try expect(tabletB.check(.snapshot, link: .online) == nil, "tablette : lecture du fil")
        try expect(tabletB.check(.decide, link: .online) == .capabilityMissing(.decisionOnce), "tablette : lecture seule")
        let phoneA = await gate("host-a", "dev-phone")
        try expect(phoneA.check(.request, link: .online) == .capabilityMissing(.diffRead), "A n'offre que la lecture")
        let lost = await gate("host-b", "dev-lost")
        try expect(lost.check(.sessions, link: .online) == .refused(.revoked), "appareil révoqué")
        let old = await gate("host-b", "dev-old")
        try expect(old.check(.sessions, link: .online) == .refused(.grantExpired), "association échue")
        let tabletA = await gate("host-a", "dev-tablet")
        try expect(tabletA.check(.hello, link: .online) == .refused(.notPaired), "tablette non associée à A")
    }

    /// Le client de MOB-03 ne transmet aucune écriture : refus avant tout envoi, zéro écriture.
    static func readOnlyTransportBlocksWrites() async throws {
        let double = try ContractFixtures.double()
        let transport = ReadOnlyTransport(inner: double)
        let decide = ContractCall(
            host: "host-b", device: "dev-phone", account: "acct-alpha", method: Method.decide.rawValue,
            params: ["requestId": .string("req-1"), "revision": .int(2), "decision": .string("allow"), "scope": .string("once"), "key": .string("key-ro")]
        )
        do {
            _ = try await transport.send(decide)
            throw CheckFailure(description: "la décision est partie")
        } catch let error as TransportError {
            try expect(error == .writeBlocked, "refus attendu : \(error)")
        }
        var unknown = decide
        unknown.method = "mobile_unknown"
        do {
            _ = try await transport.send(unknown)
            throw CheckFailure(description: "une méthode inconnue est partie")
        } catch let error as TransportError {
            try expect(error == .writeBlocked, "méthode inconnue refusée : \(error)")
        }
        let writes = await double.writes(host: "host-b")
        try expect(writes == 0, "écritures admises : \(writes)")
    }
}
