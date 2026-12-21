import XCTest
@testable import InserCompanion

/// Les vérifications partagées, une méthode par vérification, sur simulateur.
final class CompanionChecksTests: XCTestCase {
    func testBundleCarriesContract() throws {
        let directory = try XCTUnwrap(ContractResources.directory(in: .main), "v1/ absent du paquet de l'application")
        for name in ContractResources.files {
            XCTAssertTrue(FileManager.default.fileExists(atPath: directory.appendingPathComponent(name).path), name)
        }
    }

    @MainActor
    func testRegistryIsComplete() {
        XCTAssertEqual(CompanionChecks.all.count, 27)
        XCTAssertEqual(Set(CompanionChecks.all.map { $0.name }).count, CompanionChecks.all.count)
    }

    @MainActor func testContractVersion() async throws { try await ContractChecks.filesShareVersion() }
    @MainActor func testContractBundledCopy() async throws { try await ContractChecks.bundledCopyMatchesSource() }
    @MainActor func testContractTypes() async throws { try await ContractChecks.contractMatchesClient() }
    @MainActor func testContractEnvelope() async throws { try await ContractChecks.envelopeRules() }
    @MainActor func testContractAlert() async throws { try await ContractChecks.alertPayloadIsStrict() }
    @MainActor func testContractDiff() async throws { try await ContractChecks.boundDiffLimits() }
    @MainActor func testContractCases() async throws { try await ContractChecks.casesReplay() }
    @MainActor func testContractTimeline() async throws { try await ContractChecks.timelineReplay() }
    @MainActor func testContractGate() async throws { try await ContractChecks.gateFollowsHello() }
    @MainActor func testContractReadOnly() async throws { try await ContractChecks.readOnlyTransportBlocksWrites() }

    @MainActor func testStoreBlankStart() async throws { try await StoreChecks.blankStartLoadsNothing() }
    @MainActor func testStoreMissingContract() async throws { try await StoreChecks.missingContractIsExplicit() }
    @MainActor func testStoreHomonymousHosts() async throws { try await StoreChecks.homonymousHostsById() }
    @MainActor func testStoreThreadOfB() async throws { try await StoreChecks.selectingBShowsOnlyB() }
    @MainActor func testStorePersistedIdsOnly() async throws { try await StoreChecks.persistedStateHoldsIdsOnly() }
    @MainActor func testStoreRelaunch() async throws { try await StoreChecks.relaunchRestoresSelection() }
    @MainActor func testStoreResume() async throws { try await StoreChecks.resumeKeepsThread() }
    @MainActor func testStoreLateAnswer() async throws { try await StoreChecks.lateAnswerFromAIsIgnored() }
    @MainActor func testStoreRapidClicks() async throws { try await StoreChecks.rapidClicksKeepLastSelection() }
    @MainActor func testStoreUnreachable() async throws { try await StoreChecks.unreachableHostKeepsSelection() }
    @MainActor func testStoreRevoked() async throws { try await StoreChecks.revokedDeviceIsPurged() }
    @MainActor func testStoreExpired() async throws { try await StoreChecks.expiredGrantNeedsPairing() }
    @MainActor func testStoreTablet() async throws { try await StoreChecks.tabletIsReadOnly() }
    @MainActor func testStoreRevalidation() async throws { try await StoreChecks.restoreRevalidatesSelection() }
    @MainActor func testStoreEmpty() async throws { try await StoreChecks.emptyHostShowsEmptyState() }
    @MainActor func testStoreSwitchDevice() async throws { try await StoreChecks.switchingDeviceStartsClean() }
    @MainActor func testStoreLeave() async throws { try await StoreChecks.leaveTrialForgetsEverything() }
}
