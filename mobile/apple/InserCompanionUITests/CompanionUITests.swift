import XCTest

/// Parcours MOB-03 sur simulateur : démarrage vierge, sélection, relance, rotation, retour du
/// second plan, réponse tardive, refus et accessibilité, en anglais puis en français.
/// Aucun réseau : l'application n'utilise que le double synthétique ouvert par le test.
final class CompanionUITests: XCTestCase {
    private let timeout: TimeInterval = 10

    override func setUp() {
        super.setUp()
        continueAfterFailure = false
    }

    override func tearDown() {
        XCUIDevice.shared.orientation = .portrait
        super.tearDown()
    }

    // MARK: Outils

    private func launch(reset: Bool, language: String = "en", extra: [String] = []) -> XCUIApplication {
        let app = XCUIApplication()
        var arguments = ["-AppleLanguages", "(\(language))", "-AppleLocale", language == "fr" ? "fr_FR" : "en_US"]
        if reset {
            arguments += ["-InserCompanionReset", "YES"]
        }
        app.launchArguments = arguments + extra
        app.launch()
        return app
    }

    private func element(_ app: XCUIApplication, _ identifier: String) -> XCUIElement {
        app.descendants(matching: .any)[identifier].firstMatch
    }

    private func count(_ app: XCUIApplication, _ identifier: String) -> Int {
        app.descendants(matching: .any).matching(identifier: identifier).count
    }

    private func waitFor(_ app: XCUIApplication, _ identifier: String, file: StaticString = #filePath, line: UInt = #line) -> XCUIElement {
        let target = element(app, identifier)
        XCTAssertTrue(target.waitForExistence(timeout: timeout), "\(identifier) absent", file: file, line: line)
        return target
    }

    private func texts(_ app: XCUIApplication, containing text: String) -> Int {
        let predicate = NSPredicate(format: "label CONTAINS %@ OR value CONTAINS %@", text, text)
        return app.descendants(matching: .any).matching(predicate).count
    }

    private func capture(_ app: XCUIApplication, _ name: String) {
        XCTAssertEqual(app.state, .runningForeground)
        let image = XCTAttachment(screenshot: XCUIScreen.main.screenshot())
        image.name = name
        image.lifetime = .keepAlways
        add(image)
    }

    /// Une List ne crée les lignes qu'à l'approche du champ visible.
    private func reveal(_ app: XCUIApplication, _ identifier: String, in list: String) {
        let target = element(app, identifier)
        if target.waitForExistence(timeout: 2), target.isHittable { return }
        let container = waitFor(app, list)
        for _ in 0..<4 {
            container.swipeUp()
            if target.waitForExistence(timeout: 1), target.isHittable { return }
        }
        XCTFail("\(identifier) inaccessible après défilement dans \(list)")
    }

    private func openTrial(_ app: XCUIApplication, device: String) {
        waitFor(app, "pairing.trial.open").tap()
        waitFor(app, "pairing.profile.\(device)").tap()
        reveal(app, "host.row.host-b", in: "hosts.list")
    }

    /// Sur iPhone la colonne des hôtes peut être recouverte : revenir en arrière si besoin.
    private func showHosts(_ app: XCUIApplication) {
        let row = element(app, "host.row.host-b")
        if row.exists && row.isHittable { return }
        let hosts = element(app, "hosts.back")
        if hosts.exists {
            hosts.tap()
            reveal(app, "host.row.host-b", in: "hosts.list")
            return
        }
        let back = app.navigationBars.buttons.element(boundBy: 0)
        if back.exists { back.tap() }
        _ = row.waitForExistence(timeout: timeout)
        if !row.isHittable, back.exists { back.tap() }
    }

    private func openThreadOfB(_ app: XCUIApplication) {
        showHosts(app)
        waitFor(app, "host.row.host-b").tap()
        reveal(app, "session.row.host-b.ses-1", in: "sessions.list")
        waitFor(app, "session.row.host-b.ses-1").tap()
        _ = waitFor(app, "thread.header")
    }

    private func assertThreadOfB(_ app: XCUIApplication, file: StaticString = #filePath, line: UInt = #line) {
        let header = waitFor(app, "thread.header", file: file, line: line)
        XCTAssertTrue(header.label.contains("host-b"), "en-tête : \(header.label)", file: file, line: line)
        XCTAssertEqual(count(app, "thread.header"), 1, "écran dupliqué", file: file, line: line)
        XCTAssertGreaterThan(texts(app, containing: "témoin-B : cerise"), 0, "fil de B absent", file: file, line: line)
        XCTAssertEqual(texts(app, containing: "témoin-A"), 0, "texte de A visible", file: file, line: line)
        for word in ["réservé", "proj-2", "ses-9", "req-9", "prune"] {
            XCTAssertEqual(texts(app, containing: word), 0, "donnée réservée : \(word)", file: file, line: line)
        }
    }

    // MARK: MOB-03.1

    func testBlankStartIsExplicitInEnglishAndFrench() {
        for language in ["en", "fr"] {
            let app = launch(reset: true, language: language)
            let state = waitFor(app, "pairing.state")
            XCTAssertFalse(state.label.isEmpty)
            XCTAssertTrue(element(app, "pairing.trial.open").exists)
            for word in ["Atelier", "demo", "proj-1", "ses-1", "témoin", "host-a", "host-b"] {
                XCTAssertEqual(texts(app, containing: word), 0, "\(language) : « \(word) » visible au démarrage vierge")
            }
            let title = waitFor(app, "pairing.title")
            capture(app, "depart-\(language)")
            XCTAssertEqual(title.label, language == "fr" ? "Aucun hôte associé" : "No host paired")
            app.terminate()
        }
    }

    // MARK: MOB-03.2

    func testSelectionSurvivesRelaunch() {
        var app = launch(reset: true)
        openTrial(app, device: "dev-phone")
        openThreadOfB(app)
        assertThreadOfB(app)
        app.terminate()
        app = launch(reset: false)
        assertThreadOfB(app)
        capture(app, "fil-apres-relance")
    }

    func testThreadInNarrowWindow() {
        let app = launch(reset: true)
        openTrial(app, device: "dev-phone")
        openThreadOfB(app)
        assertThreadOfB(app)
        let window = app.windows.firstMatch
        if window.frame.width > 600 {
            // Le coin de redimensionnement de la fenêtre iPad est une poignée système.
            capture(app, "fenetre-avant")
            let handle = window.coordinate(withNormalizedOffset: CGVector(dx: 0.993, dy: 0.995))
            let narrow = window.coordinate(withNormalizedOffset: CGVector(dx: 0.54, dy: 0.92))
            handle.press(forDuration: 0.35, thenDragTo: narrow)
            let compact = NSPredicate { _, _ in
                let frame = app.windows.firstMatch.frame
                return frame.width > 0 && frame.width < 600
            }
            expectation(for: compact, evaluatedWith: app)
            waitForExpectations(timeout: timeout)
        }
        XCTAssertLessThan(window.frame.width, 600)
        assertThreadOfB(app)
        capture(app, "fenetre-etroite")
        if UIDevice.current.userInterfaceIdiom == .pad {
            let title = window.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.012))
            title.doubleTap()
            let regular = NSPredicate { _, _ in
                app.windows.firstMatch.frame.width >= 600
            }
            expectation(for: regular, evaluatedWith: app)
            waitForExpectations(timeout: timeout)
            assertThreadOfB(app)
            capture(app, "fenetre-retablie")
        }
    }

    func testRotationAndBackgroundKeepTheSameThread() {
        let app = launch(reset: true)
        openTrial(app, device: "dev-phone")
        openThreadOfB(app)
        XCUIDevice.shared.orientation = .landscapeLeft
        assertThreadOfB(app)
        let landscape = NSPredicate { _, _ in
            let frame = app.windows.firstMatch.frame
            return frame.width > frame.height
        }
        expectation(for: landscape, evaluatedWith: app)
        waitForExpectations(timeout: timeout)
        assertThreadOfB(app)
        capture(app, "paysage")
        XCUIDevice.shared.orientation = .portrait
        assertThreadOfB(app)
        let portrait = NSPredicate { _, _ in
            let frame = app.windows.firstMatch.frame
            return frame.height > frame.width
        }
        expectation(for: portrait, evaluatedWith: app)
        waitForExpectations(timeout: timeout)
        assertThreadOfB(app)
        capture(app, "portrait")
        XCUIDevice.shared.press(.home)
        XCTAssertTrue(app.wait(for: .runningBackground, timeout: timeout) || app.wait(for: .runningBackgroundSuspended, timeout: timeout))
        app.activate()
        XCTAssertTrue(app.wait(for: .runningForeground, timeout: timeout))
        assertThreadOfB(app)
    }

    func testLateAnswerFromHostAStaysOutOfHostB() {
        let app = launch(reset: true, extra: ["-InserCompanionLatencyMs", "2500", "-InserCompanionLatencyHosts", "host-a"])
        waitFor(app, "pairing.trial.open").tap()
        waitFor(app, "pairing.profile.dev-phone").tap()
        let rowA = element(app, "host.row.host-a")
        XCTAssertTrue(rowA.waitForExistence(timeout: timeout))
        // Attendre la fin du hello de A, puis lancer sa liste et partir vers B avant la réponse.
        let readOnly = NSPredicate(format: "value == %@", "Read only")
        expectation(for: readOnly, evaluatedWith: rowA)
        waitForExpectations(timeout: timeout)
        rowA.tap()
        showHosts(app)
        waitFor(app, "host.row.host-b").tap()
        _ = waitFor(app, "session.row.host-b.ses-1")
        Thread.sleep(forTimeInterval: 3.5)
        let header = waitFor(app, "sessions.header")
        XCTAssertTrue(header.label.contains("host-b"), "colonne : \(header.label)")
        XCTAssertFalse(element(app, "session.row.host-a.ses-1").exists, "liste de A affichée sous B")
    }

    // MARK: Refus

    func testRefusalsAreExplicit() {
        var app = launch(reset: true)
        openTrial(app, device: "dev-lost")
        XCTAssertEqual(element(app, "host.row.host-b").value as? String, "Access revoked")
        XCTAssertEqual(element(app, "host.row.host-a").value as? String, "Not paired")
        app.terminate()

        app = launch(reset: true, language: "fr")
        openTrial(app, device: "dev-old")
        XCTAssertEqual(element(app, "host.row.host-b").value as? String, "Association expirée")
        app.terminate()

        app = launch(reset: true)
        openTrial(app, device: "dev-tablet")
        XCTAssertEqual(element(app, "host.row.host-a").value as? String, "Not paired")
        XCTAssertEqual(element(app, "host.row.host-b").value as? String, "Read only")
        app.terminate()

        app = launch(reset: true, extra: ["-InserCompanionUnreachable", "host-b"])
        openTrial(app, device: "dev-phone")
        XCTAssertEqual(element(app, "host.row.host-b").value as? String, "Host unavailable")
        waitFor(app, "host.row.host-b").tap()
        _ = waitFor(app, "sessions.failure")
        XCTAssertTrue(element(app, "sessions.failure.action").exists, "réessayer proposé")
        capture(app, "hote-injoignable")
    }

    // MARK: MOB-03.3

    func testFocusOrderOnThread() {
        let app = launch(reset: true)
        openTrial(app, device: "dev-phone")
        openThreadOfB(app)
        let identifiers = app.descendants(matching: .any).allElementsBoundByIndex.map { $0.identifier }
        let header = identifiers.firstIndex(of: "thread.header")
        let requests = identifiers.firstIndex(of: "thread.requests")
        let events = identifiers.firstIndex(of: "thread.events.title")
        let first = identifiers.firstIndex(of: "thread.event.1")
        XCTAssertNotNil(header)
        XCTAssertNotNil(requests)
        XCTAssertNotNil(events)
        XCTAssertNotNil(first)
        if let header, let requests, let events, let first {
            XCTAssertLessThan(header, requests)
            XCTAssertLessThan(requests, events)
            XCTAssertLessThan(events, first)
        }
    }

    private func audit(_ app: XCUIApplication) throws {
        try app.performAccessibilityAudit { issue in
            let item = issue.element?.debugDescription ?? "sans élément"
            let detail = XCTAttachment(string: "\(issue.detailedDescription)\n\(item)")
            detail.name = "Audit-\(issue.compactDescription)"
            detail.lifetime = .keepAlways
            self.add(detail)
            return false
        }
    }

    func testAccessibilityAuditWithLargestTextInBothLanguages() throws {
        for language in ["fr", "en"] {
            let app = launch(reset: true, language: language, extra: [
                "-UIPreferredContentSizeCategoryName", "UICTContentSizeCategoryAccessibilityXXXL",
            ])
            _ = waitFor(app, "pairing.state")
            capture(app, "depart-xxxl-\(language)")
            try audit(app)
            // Auditer la page à son ouverture, puis vérifier que l’hôte en bas
            // de la liste reste accessible après défilement.
            waitFor(app, "pairing.trial.open").tap()
            waitFor(app, "pairing.profile.dev-phone").tap()
            _ = waitFor(app, "host.row.host-a")
            _ = waitFor(app, "trial.menu")
            capture(app, "hotes-xxxl-\(language)")
            try audit(app)
            reveal(app, "host.row.host-b", in: "hosts.list")
            capture(app, "second-hote-xxxl-\(language)")
            try audit(app)
            reveal(app, "host.row.host-b", in: "hosts.list")
            openThreadOfB(app)
            capture(app, "fil-xxxl-\(language)")
            try audit(app)
            app.terminate()
        }
    }
}
