import Foundation

// Exécutable macOS des vérifications partagées, sans simulateur ni XCTest.
// Construit par `Tools/run-core-checks.sh` avec `Core/` et `InserCompanionTests/Checks/`.

@MainActor
func runAll() async -> Int32 {
    let checks = CompanionChecks.all
    var failures = 0
    for check in checks {
        do {
            try await check.run()
            print("ok     \(check.name)")
        } catch {
            failures += 1
            print("ÉCHEC  \(check.name) : \(error)")
        }
    }
    print("\(checks.count - failures)/\(checks.count) vérifications réussies")
    return failures == 0 && !checks.isEmpty ? 0 : 1
}

let status = await runAll()
exit(status)
