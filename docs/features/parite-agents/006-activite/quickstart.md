# Recette · Retrouver son travail et connecter ses outils

[Spécification](spec.md) · [Plan](plan.md) · [Tâches](tasks.md) · [Contrats](contracts/activite.md)

## Préparer un essai isolé

Sources CLI synthétiques, tickets fictifs, heure contrôlée, deux fenêtres et un serveur MCP local de test. Utiliser des exemples de connexion sans compte réel ni lien privé.

Restaurer le jeu de départ avant chaque US. Un prérequis fonctionnel peut être représenté par un résultat enregistré pour un essai isolé. Pour la validation du lot, exercer aussi le parcours réel entre ces US.

## Contrôles à lancer après implémentation

Depuis la racine du dépôt, commencer par le test ciblé puis les vues. Vérifier le nombre de tests sélectionnés. Un filtre qui ne sélectionne aucun test ne valide rien.

```sh
INSER_HARNESS=mock cargo test --locked -p inser-agents --lib -- settings:: store::tests::sessions store::tests::view
INSER_HARNESS=mock cargo test --locked -p inser-agents-shell --lib -- board:: palette::
```

Après création de `e2e/3-difficile/D36-import-et-taches.yaml` selon le [guide E2E](../../../../e2e/README.md), vérifier le scénario déclaré puis l’exécuter sur le profil temporaire du lanceur.

```sh
bun test ./e2e/run.test.ts
bun e2e/run.ts liste --harness simulé
bun e2e/run.ts lance --harness simulé --filtre '^D36-'
```

## Essais indépendants

Rejouer les trois scénarios de chaque US en plus de la manipulation indiquée. Comparer les résultats au critère SC lié, vérifier les états de refus et de reprise, puis conserver le verdict par critère.

<a id="us34"></a>

### [US34 · Importer un historique Codex ou Claude](spec.md#us34)

Créer des sources synthétiques Codex et Claude avec deux identifiants identiques chez des fournisseurs différents, un dossier déplacé, une conversation supplémentaire et une ligne invalide. Interrompre, reprendre deux fois et comparer les empreintes des originaux et le bilan.

[AC-34.1 à .3 et SC-034](spec.md#us34) · [Effets attendus](contracts/activite.md#us34) · [T173 à T176](tasks.md#us34)

<a id="us35"></a>

### [US35 · Préparer et déléguer une tâche avant le premier tour](spec.md#us35)

Préparer une tâche locale, une issue GitHub et un ticket Linear de même numéro. Modifier le ticket pendant la préparation, puis interrompre l’admission de l’issue. Vérifier la déduplication et l’absence d’écriture distante.

[AC-35.1 à .3 et SC-035](spec.md#us35) · [Effets attendus](contracts/activite.md#us35) · [T177 à T180](tasks.md#us35)

<a id="us36"></a>

### [US36 · Traiter les décisions, rappels et notifications](spec.md#us36)

Injecter trois événements dupliqués dans deux fenêtres. Reporter une échéance, simuler veille et changement de fuseau, résoudre la question ailleurs et rouvrir son ancienne alerte. Comparer compteur, palette et notifications avec puis sans permission système.

[AC-36.1 à .3 et SC-036](spec.md#us36) · [Effets attendus](contracts/activite.md#us36) · [T181 à T184](tasks.md#us36)

<a id="us37"></a>

### [US37 · Choisir un connecteur MCP et voir son état réel](spec.md#us37)

Préparer le même connecteur sur deux projets, une définition manuelle concurrente et les cinq réponses de statut. Activer dans A puis couper sa connexion. Contrôler que la configuration et le statut de B ne changent pas.

[AC-37.1 à .3 et SC-037](spec.md#us37) · [Effets attendus](contracts/activite.md#us37) · [T185 à T188](tasks.md#us37)

<a id="us38"></a>

### [US38 · Autoriser un connecteur et utiliser ses prompts](spec.md#us38)

Configurer un fournisseur fictif avec un argument requis et un facultatif. Terminer l’autorisation puis annuler une tentative suivante. Tester la révocation pendant la lecture du modèle, l’absence d’envoi automatique et l’absence de données de connexion dans les diagnostics.

[AC-38.1 à .3 et SC-038](spec.md#us38) · [Effets attendus](contracts/activite.md#us38) · [T189 à T192](tasks.md#us38)

## Preuves et limites

Comparer bilan d’import, index du Board, statut par projet et brouillons. Valider séparément chaque importeur et l’autorisation interactive sur service de recette. Une simple présence au catalogue ne prouve pas une connexion effective.
