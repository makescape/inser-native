import Foundation
#if canImport(InserCompanion)
@testable import InserCompanion
#endif

// Vérifications partagées entre XCTest (simulateur, `InserCompanionTests`) et l'exécutable
// macOS compilé par `swiftc` (`Tools/run-core-checks.sh`). Aucune ne touche au réseau.

struct CheckFailure: Error, CustomStringConvertible {
    let description: String
}

func expect(_ condition: Bool, _ message: @autoclosure () -> String, file: StaticString = #fileID, line: UInt = #line) throws {
    if !condition {
        throw CheckFailure(description: "\(file):\(line) \(message())")
    }
}

enum ContractFixtures {
    /// `mobile/contract/v1/`, déduit de l'emplacement de ce fichier dans le dépôt.
    static var sourceDirectory: URL {
        URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent() // Checks
            .deletingLastPathComponent() // InserCompanionTests
            .deletingLastPathComponent() // apple
            .deletingLastPathComponent() // mobile
            .appendingPathComponent("contract", isDirectory: true)
            .appendingPathComponent("v1", isDirectory: true)
    }

    /// Copie du paquet si elle existe (application et tests hébergés), sinon les sources.
    static var directory: URL {
        ContractResources.directory(in: .main) ?? sourceDirectory
    }

    static func data(_ name: String) throws -> Data {
        try Data(contentsOf: directory.appendingPathComponent(name))
    }

    static func json(_ name: String) throws -> JSONValue {
        try JSONValue.parse(data(name))
    }

    static func double(_ conditions: TrialConditions = TrialConditions()) throws -> SyntheticHostDouble {
        try SyntheticHostDouble.load(from: directory, conditions: conditions)
    }
}

/// Textes et identifiants qui ne doivent jamais atteindre l'interface : contenu de l'hôte A
/// (témoin), projet, session et demande réservés de B.
enum Forbidden {
    static let reserved = ["réservé", "proj-2", "ses-9", "req-9", "prune"]
    static let hostA = "témoin-A : pomme"
    static let hostB = "témoin-B : cerise"
}

/// Rend une valeur lisible pour une recherche de texte, champs compris.
func describe(_ value: Any) -> String {
    var output = ""
    dump(value, to: &output)
    return output
}
