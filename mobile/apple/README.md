# Compagnon Inser · iPhone et iPad

[MOB-03 · DEV-INS-75](../../.usecase/mobile.md) · [US45](../../docs/features/parite-agents/008-distance-partage/spec.md#us45) · [Contrat `inser.mobile/1`](../contract/README.md)

Client universel iOS et iPadOS 17+, SwiftUI et Foundation seulement, sans dépendance tierce, sans compte et sans réseau. Il démarre vierge, distingue appareil non associé, chargement, liste vide, contenu, refus et hôte indisponible, et ne lit que la projection v1 autorisée.

**Aucun hôte réel n’expose encore le contrat mobile.** L’association réelle relève de MOB-02. Pour développer et recetter, le client embarque le double synthétique du contrat, ouvert seulement sur action délibérée (« Ouvrir l’essai synthétique ») et identifié comme tel sur chaque écran de la colonne des hôtes. Ce client n’envoie aucune écriture : `ReadOnlyTransport` refuse `mobile_decide` et toute méthode inconnue avant envoi. La décision arrive avec MOB-07.

## Choix de cible

Aucun projet mobile n’existait. SwiftUI avec `@Observable` (iOS 17) donne la navigation adaptative native (`NavigationSplitView` avec `preferredCompactColumn`), Dynamic Type, VoiceOver et le thème clair ou sombre sans dépendance. Le projet `InserCompanion.xcodeproj` (format 77) utilise des dossiers synchronisés : aucun fichier source n’est listé à la main. Le dossier `../contract/v1` est une **référence de dossier** copiée telle quelle dans `InserCompanion.app/v1/` à chaque construction. Il n’existe aucune copie éditable du contrat sous `mobile/apple/`.

| Élément | Valeur |
|---|---|
| Identifiant | `lab.inser.companion.dev` (tests : `.tests`, `.uitests`) |
| Schéma partagé | `InserCompanion` (application, tests unitaires, tests d’interface) |
| Cible | iOS et iPadOS 17.0, iPhone et iPad (`TARGETED_DEVICE_FAMILY = 1,2`), toutes orientations sur iPad |
| Fenêtres | Une seule scène (`UIApplicationSupportsMultipleScenes = NO`) : une seule sélection, jamais d’écran dupliqué |
| Signature | Aucune équipe. Simulateur seulement, signature locale ad hoc |
| Langues | Anglais (source) et français, `InserCompanion/Resources/Localizable.xcstrings` |

## Structure

| Chemin | Rôle |
|---|---|
| `InserCompanion/Core/Contract/` | Types du contrat, enveloppe stricte, alerte stricte, `Timeline` et `Gate` (port de `crates/inser-core/src/harness/mobile.rs`) |
| `InserCompanion/Core/Host/` | `MobileTransport`, `ReadOnlyTransport`, double synthétique (port de `double.rs`) et ses conditions d’essai |
| `InserCompanion/Core/Store/` | `CompanionStore` `@Observable` : mode, sélection, chargements annulables avec génération, persistance des seuls identifiants |
| `InserCompanion/UI/` | Vues composées : démarrage, hôtes, sessions, fil, états, thème |
| `InserCompanionTests/Checks/` | Vérifications partagées par XCTest et l’exécutable macOS |
| `InserCompanionUITests/` | Parcours MOB-03 sur simulateur |
| `Tools/run-core-checks.sh` | Compile `Core/` et `Checks/` avec `swiftc` et les exécute sur le Mac |
| `tests/companion.test.ts` | Contrôles statiques des vrais fichiers (projet, catalogue, identifiants) |

## Données et confidentialité

- **Démarrage vierge** : sans état enregistré, rien n’est chargé, le double n’est pas ouvert (`backendOpenings == 0`).
- **État enregistré** : `UserDefaults`, clé `lab.inser.companion.state.v1`, uniquement `{ version, device, account, selection: { hostId, projectId, sessionId } }`. Ni fil, ni libellé, ni texte n’y figure.
- **Reprise** (relance, retour du second plan, rotation) : `mobile_hello` est relu pour chaque hôte, puis la liste et le fil. Un refus (`not_paired`, `grant_expired`, `revoked`, version) réduit la sélection à l’hôte et l’annonce. Un hôte injoignable garde la sélection sans bascule. `revoked` purge sélection, liste et fil gardés en mémoire.
- **Réponses tardives** : chaque chargement porte une génération et l’identité `(hostId, sessionId)` attendue. Une réponse de A arrivée après le choix de B est ignorée. `Timeline` rejette toute page ou instantané d’une autre source.
- **Homonymes** : les deux hôtes s’appellent « Atelier ». L’identifiant stable (`host-a`, `host-b`) est affiché sous le nom et lu par VoiceOver.
- **Horloge** : l’essai utilise `nowMs` de `fixtures.json`, jamais l’heure du téléphone.

## Essai synthétique

Appareils proposés (lus dans `fixtures.json`) : `dev-phone` (deux hôtes, décision effective sur B), `dev-tablet` (lecture seule sur B, non associée à A), `dev-lost` (révoqué), `dev-old` (association échue sur B). Le menu « Essai » de la colonne des hôtes règle les conditions : hôte injoignable, hôte sans session, actualiser, quitter l’essai (efface tout et revient au démarrage vierge).

Arguments de lancement (domaine d’arguments, jamais enregistrés) :

| Argument | Effet |
|---|---|
| `-InserCompanionReset YES` | Efface l’état enregistré avant le démarrage |
| `-InserCompanionUnreachable host-b` | Hôtes injoignables (liste à virgules) |
| `-InserCompanionWithoutSessions host-a` | Hôtes sans session (état « liste vide ») |
| `-InserCompanionLatencyMs 2500 -InserCompanionLatencyHosts host-a` | Réponse tardive de A |
| `-AppleLanguages (fr) -AppleLocale fr_FR` | Français |
| `-UIPreferredContentSizeCategoryName UICTContentSizeCategoryAccessibilityXXXL` | Plus grande taille de texte |

## Commandes

Toutes hors réseau, depuis la racine du dépôt, avec un dossier dérivé **hors sources** (`$TMP_DD`, par exemple `mktemp -d`).

```sh
# Construction simulateur (premier test du ticket)
xcodebuild -project mobile/apple/InserCompanion.xcodeproj -scheme InserCompanion \
  -sdk iphonesimulator -derivedDataPath "$TMP_DD" build

# Vérifications partagées sur le Mac, sans simulateur (27 vérifications)
sh mobile/apple/Tools/run-core-checks.sh "$TMP_OUT"

# Contrôles statiques des fichiers
bun test ./mobile/apple/tests/companion.test.ts

# Tests unitaires puis d'interface, sur simulateurs jetables, un à la fois
xcodebuild -project mobile/apple/InserCompanion.xcodeproj -scheme InserCompanion \
  -destination "platform=iOS Simulator,id=$IPHONE_UDID" -derivedDataPath "$TMP_DD" \
  -parallel-testing-enabled NO test
xcodebuild -project mobile/apple/InserCompanion.xcodeproj -scheme InserCompanion \
  -destination "platform=iOS Simulator,id=$IPAD_UDID" -derivedDataPath "$TMP_DD" \
  -parallel-testing-enabled NO test
```

Installation sur simulateur jetable : `xcrun simctl install "$UDID" "$TMP_DD/Build/Products/Debug-iphonesimulator/InserCompanion.app"` puis `xcrun simctl launch "$UDID" lab.inser.companion.dev -InserCompanionReset YES`.

## Navigation et accessibilité

En largeur régulière, la liste des hôtes cède sa place aux sessions de l’hôte choisi, à côté du fil. Le bouton de retour ramène aux hôtes. En fenêtre étroite et sur téléphone, les destinations apparaissent une à une. Aux tailles de texte d’accessibilité, une pile pleine largeur laisse assez de place aux identifiants de deux hôtes homonymes. La sélection autorisée reste la source de vérité dans chaque présentation.

Sur iPadOS 26, le test de redimensionnement utilise le mode Apps fenêtrées. Il réduit la fenêtre par sa poignée et la rétablit en touchant deux fois le haut de la fenêtre. L’audit d’accessibilité XCUITest porte sur les écrans en français et en anglais, avant et après le défilement vers le second hôte. Il complète la vérification manuelle de VoiceOver.


Toutes les tailles de texte viennent des styles système. Aucune police fixe, aucune limite de lignes : les libellés passent à la ligne. `InfoRow` passe de ligne à colonne aux tailles d’accessibilité. Accent Ambre d’Inser (`#8f5a00` clair, `#f2a14a` sombre) et texte sur accent `OnAccent` (blanc ou `#141414`), 4,5:1 au moins.

| Écran | Ordre de lecture VoiceOver | Identifiants stables |
|---|---|---|
| Démarrage | Titre (focus initial) « No host paired » / « Aucun hôte associé », état d’association, essai, bouton | `pairing.title`, `pairing.state`, `pairing.trial.open`, `pairing.profile.<appareil>`, `pairing.trial.failure`, `notice` |
| Hôtes | Badge d’essai, avis éventuel, en-tête « Hosts of this device », lignes « Atelier, host host-b » avec valeur d’état (« Read only », « Access revoked »…), menu « Trial » | `trial.badge`, `notice`, `notice.dismiss`, `host.row.<hôte>`, `trial.menu`, `trial.menu.refresh`, `trial.menu.leave`, `trial.condition.unreachable.<hôte>`, `trial.condition.empty.<hôte>` |
| Sessions | En-tête d’hôte (libellé, identifiant, droits), en-têtes de projet, lignes de session (titre, état et tour, demandes en attente) | `sessions.header`, `sessions.list`, `session.row.<hôte>.<session>`, `sessions.idle`, `sessions.loading`, `sessions.empty`, `sessions.failure` (`.title`, `.message`, `.action`) |
| Fil | En-tête (focus initial) hôte, identifiant, projet, session, état, tour, droits ; historique incomplet ; demandes en attente ; événements | `thread.header`, `thread.incomplete`, `thread.requests`, `thread.request.<demande>`, `thread.events.title`, `thread.event.<seq>`, `thread.idle`, `thread.loading`, `thread.failure` |

Les états d’erreur placent le focus VoiceOver sur leur titre, puis le message, puis « Try again » / « Réessayer » si un nouvel essai peut aboutir.

## Recette visuelle (coordinateur)

Fixture rendable : l’application elle-même, lancée avec les arguments ci-dessus. Captures attendues, en anglais puis en français, sur un iPhone et un iPad jetables :

1. Démarrage vierge (`-InserCompanionReset YES`).
2. Colonne des hôtes de `dev-phone` (deux « Atelier », `host-a` en lecture seule, `host-b` avec décision).
3. Fil `ses-1` de `host-b` : iPhone portrait, iPad paysage deux colonnes, iPad en fenêtre étroite (moins de 600 points), thème sombre.
4. Relance de l’application : même fil sans action.
5. Refus : `dev-lost` (révoqué), `dev-old` (expiré), `dev-tablet` sur `host-a` (non associé), `-InserCompanionUnreachable host-b`, `-InserCompanionWithoutSessions host-a`.
6. Plus grande taille de texte sur le fil, en français.

Un succès sur ce double ne vaut pas vérification du contrat réel, qui n’existe pas encore côté hôte.

## Extension prévue (MOB-05 à MOB-09)

- MOB-05 : `Timeline.apply(page:)` et `mobile_events` sont prêts et testés sur `timeline.json`. Le store ne lit aujourd’hui que l’instantané.
- MOB-06 : le brouillon se rangera sous la même clé d’identité (compte, appareil, hôte, projet, session) que `SavedState`, sans texte en clair.
- MOB-07 : `DecideCall`, `Receipt`, `Gate.check(.decide, link:)` et les refus du double sont décodés et rejoués ; il faudra un transport d’écriture explicite à la place de `ReadOnlyTransport`.
- MOB-08 : `AlertPayload.decode` rejette toute charge autre que `{ contract, alert }`.
- MOB-09 : `revoked` purge déjà la mémoire et l’état enregistré de l’hôte concerné.
