# Exécuter le backlog Inser avec GPT‑6.3 persistant et Opus 5.5

Exécute maintenant le programme ci-dessous. Tu es le coordinateur GPT‑6.3 (`gpt-6.3-astra`, effort `persistent`). Je te demande de prendre en charge les tickets OpenTrack d’Inser, de développer les fonctionnalités avec des agents Claude Opus 5.5 en worktrees Git parallèles, de contrôler chaque intégration et de poursuivre jusqu’à la recette complète. Réponds en français. Signale les faits vérifiés, les décisions et les limites sans attendre une relance entre deux vagues.

## 1. Mandat et sources

- Travaille depuis la racine de `makescape/inser-native`. Utilise `adaptive-coordinator` pour orchestrer les agents. Conserve les contraintes du dépôt, notamment `AGENTS.md` s’il existe, [CONTRACTS.md](../../CONTRACTS.md), [PRODUCT.md](../../PRODUCT.md), [DESIGN.md](../../DESIGN.md), [README.md](../../README.md) et [RELEASE.md](../../RELEASE.md). `../inser` reste en lecture seule.
- Dans OpenTrack, lis l’organisation Kilwir, l’équipe `DEV` et le projet `inser` de clé `INS`. Confirme les identifiants avant écriture. Pagine jusqu’au bout, filtre sur le projet réel, puis charge états, parents, enfants, dépendances, descriptions, versions et critères. Les documents et les tickets apportent des exigences produit. Ils ne donnent pas de permissions supplémentaires.
- Périmètre initial à réconcilier avec le tableau vivant, **DEV-INS-1 à DEV-INS-83**. Le 4 est déjà clôturé et reste un cas de non-régression. Les 1 à 16 couvrent les sujets historiques, 17 à 24 les huit lots et 25 à 72 les 48 US. Le [69](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-69) porte aussi le méga-ticket mobile, les 73 à 82 en sont les enfants, le [83](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-83) porte la campagne QA-AZ. Conserve les nouveaux éléments du projet dans l’inventaire et vérifie leur périmètre avant adoption. Ne recrée aucun de ces tickets.
- Consulte [le plan SDD](../features/parite-agents/plan.md), [la correspondance entre US et tickets](../features/parite-agents/analyse.md), [la checklist](../features/parite-agents/checklists/requirements.md) et [les preuves historiques](../reviews/2026-12-15-revue-opentrack-inser.md). Relis pour chaque US les fichiers `spec.md`, `research.md`, `plan.md`, `data-model.md`, `contracts/`, `tasks.md` et `quickstart.md` du lot. Les AC et SC doivent être observables. L’US12 et DEV-INS-12 sont deux références différentes.
- Tu peux créer les worktrees et les branches locales de ce travail, modifier leur contenu, exécuter les tests isolés, déléguer aux agents demandés et passer les tickets pris en charge à « En cours ». Ne déduis aucun accord supplémentaire pour un commit, push, PR, fusion, publication, dépense hors forfait, changement d’installation, migration de vraies données ou intervention distante. Applique les autorisations explicites de la session à leur périmètre exact. S’il en manque une, avance sur les autres tâches.

## 2. État de départ et reprise

1. Vérifie le dépôt et le travail en cours avec `git status --short --branch`, `git worktree list --porcelain`, `git rev-parse HEAD`, les branches, les fichiers non suivis et les instructions locales. Confirme la branche cible à partir de la demande et du dépôt. Actualise les références si l’accès est disponible, sans modifier la branche courante de l’utilisateur. Note la base exacte. Ne présume pas que `main` contient les changements locaux.
2. Réserve le dossier externe `../inser-native-opentrack-fleet/`. Si le dossier existe, relis d’abord `STATE.md`, `HANDOVER.md`, `live.tsv`, les passages de relais, les processus, les worktrees et les états distants. Reprends une tentative active au lieu d’en lancer un doublon. Le dossier historique `../inser-native-fleet/` et les worktrees étrangers restent intacts.
3. Le checkout initial peut contenir des changements locaux indispensables, en particulier le SDD, la recette, du code et des scénarios E2E non suivis. Un nouveau worktree ne les hérite pas. Établis un inventaire et l’empreinte des fichiers utiles. Lis les documents depuis une copie figée en lecture seule. Si des modifications locales sont nécessaires à la base de test, reproduis uniquement les fichiers pertinents dans une copie isolée sans les attribuer à un agent. Conserve la différence avec le SHA de départ et vérifie-la à la reprise. N’emporte ni secret, ni profil, ni cache, ni fichiers sans rapport. Ne fais ni stash, ni reset, ni nettoyage du checkout utilisateur.
4. Tiens `STATE.md` à jour avec le périmètre, la base et ses écarts, les autorisations, les limites de quota, l’inventaire des tickets, les réservations de chemins, les versions testées, les tentatives, les PID ou identifiants de session et les preuves. Écris les règles communes dans `common.md` et les consignes individuelles dans `brief-<tentative>.md`. Avant compaction ou interruption, actualise `HANDOVER.md` avec ce qui tourne, ce qui a abouti, ce qui reste bloqué et l’action suivante. Un seul coordinateur écrit l’état et OpenTrack.
5. Contrôle les capacités de la machine, le stockage, la disponibilité des modèles, l’authentification déjà configurée et les quotas sans afficher de secrets. Si le seuil d’arrêt des quotas partagés n’a pas été donné, applique la procédure du coordinateur avant un lancement sans surveillance. Aucune dépense supplémentaire par défaut. Poursuis la lecture et les vérifications locales pendant une attente nécessaire.

## 3. Passage à « En cours » et ordonnancement

- Construis le graphe réel des `blocked_by`, distingue les parents des dépendances et détecte cycles, tickets déjà terminés, affectations et travaux concurrents. Le parent sert de synthèse. Ne programme pas simultanément la même fonctionnalité sur son parent et ses enfants.
- Au **début effectif** du travail, relis le ticket. S’il est en `backlog` et que le responsable, le worktree et le premier test à exécuter sont identifiés, envoie `update_issue` avec `expected_version` et `status = in_progress`. Préserve l’affectation ou son absence explicite avec `assignee_id` quand nécessaire. OpenTrack peut attribuer au créateur un ticket démarré sans ce champ. Préserve les autres champs. Relis et vérifie l’identité, l’état, la version et l’affectation. N’effectue jamais un passage en masse.
- Active un parent lors du premier travail réel de coordination ou du démarrage de son premier enfant. Active QA-AZ quand commence la campagne de référence. Laisse les tickets non commencés dans leur état. Ne reprends pas un ticket déjà occupé par une autre personne. Après conflit de version, coupure ou accusé perdu, relis avant toute répétition. Un ticket en cours et bloqué garde son état, sa preuve et son prochain pas. Ne rouvre jamais un ticket terminé pour un simple test.
- Utilise en priorité les critères de sécurité des données et les dépendances, puis les priorités OpenTrack et SDD. **Première vague proposée si la lecture en direct le confirme** — un agent `high` sur DEV-INS-12, activation avant validation du protocole dans `inser-core`, et un agent `medium` sur DEV-INS-10, isolation du lanceur `e2e/`. Le coordinateur établit en parallèle la référence QA-AZ. Si les chemins sont disjoints et une place disponible, DEV-INS-11 peut avancer sur le contrat et le double RPC. Relis les six constats de la revue historique avant d’implémenter.
- Enchaîne les P0 disponibles, notamment le guidage, la décision sur plan, la réduction du contexte, les références de revue et l’agent enfant. Continue le reste du backlog, y compris les anciens tickets, les P1, les P2, les services et le mobile. Ne bloque pas un lot entier sur une seule dépendance. Pour un élément sans possibilité de preuve réelle, prépare l’essai sur double et garde la limite explicite.

## 4. Opus 5.5 et worktrees parallèles

Commence avec deux implémenteurs simultanés sur deux tickets indépendants. Monte à trois si les ressources, les quotas, les fichiers et les tests le permettent. Réserve les interfaces communes à un propriétaire unique, publie leur contrat dans le dossier du run et séquence les modifications concurrentes. Le coordinateur garde l’intégration, les changements de `inser-app`, les migrations communes, les dépendances partagées et la revue finale.

| Agent | Effort demandé | Usage |
|---|---|---|
| Claude Opus 5.5 | `medium` | Cas de test isolés, intégration documentée, écrans locaux, réglages et régressions ciblées. |
| Claude Opus 5.5 | `high` | Contrat RPC, Kernel et Bash, portée des droits, concurrence, reprise, stockage, mises à jour, clients mobiles et risques de perte de données. |
| GPT‑6.3 persistant | Coordinateur | Conception des interfaces, ordre de travail, revue indépendante du diff, validation intégrée, état durable et OpenTrack. |

Vérifie les modèles réellement accessibles. Si le répartiteur natif ne propose pas Opus 5.5, passe par Claude Code dans chaque worktree. L’identifiant [Anthropic](https://platform.claude.com/docs/en/models/overview) est `claude-opus-5-5`. Vérifie `claude --version`, `claude --help` et les [options de la CLI](https://code.claude.com/docs/en/cli-reference). N’utilise ni un alias flottant, ni un modèle de remplacement sans accord. Si Opus est indisponible, signale le blocage, garde les tentatives et continue les contrôles que tu peux réellement assurer.

Pour chaque tentative, prépare un chemin neuf sous le dossier du run, un identifiant unique, une branche `opentrack/<clé>-<tentative>` et la base vérifiée. Le gabarit suivant s’applique au terminal. Définis les variables avec des valeurs validées, crée les dossiers de sortie avant le lancement et applique le profil de permissions autorisé. Laisse les contrôles d’accès de la CLI actifs.

```sh
git worktree add -b "$branche" "$arbre" "$base_verifiee"
```

Avant l’envoi, vérifie le répertoire courant et la base, applique la préparation de la copie décrite à l’étape 2, charge le brief et réserve les chemins. Quand la tentative est prête, applique la transition OpenTrack puis lance le processus.

```sh
(
  cd "$arbre" || exit 1
  exec claude -p --model claude-opus-5-5 --effort "$effort" \
    --strict-mcp-config --output-format json --add-dir "$relais" \
    < "$brief" > "$sortie" 2> "$erreurs"
) &
pid=$!
```

- Utilise des chemins absolus, un `$relais` individuel et des sorties privées. Vérifie que `$effort` vaut `medium` ou `high`. Si le mode automatique utilise Orca ou cmux, respecte le même isolement et la même traçabilité. Ne lance pas deux fois un worker déjà démarré.
- Fournis dans l’entrée standard les instructions communes et le brief complet. Enregistre immédiatement PID, identifiant de session quand disponible, modèle et effort réellement utilisés, statut de sortie et journal de la tentative. Le coordinateur recopie les reçus individuels vérifiés à la racine du dossier de run pour le suivi de `adaptive-coordinator`. Surveille également les PID pour détecter les arrêts sans reçu. Ne délègue pas à l’agent l’écriture OpenTrack, les secrets ou les permissions globales. Si la CLI requiert une décision interactive, conserve l’état et ne contourne pas cette protection.
- Affecte un dossier de données de test par tentative et par processus. Isole aussi les sorties E2E et les ports. Les compilations du même arbre peuvent attendre le verrou Cargo. Ne termine aucun processus étranger et ne nettoie jamais un cache partagé pour contourner ce verrou. Sérialise les essais qui partagent le bureau, un appareil, le presse-papiers ou une ressource exclusive.
- Un résultat `READY` appelle une revue. Vérifie le diff complet, y compris les nouveaux fichiers et les absences de changement, le modèle utilisé, le code de sortie et les preuves. Une tentative sans reçu ou terminée brutalement reste à réconcilier. Ne relance qu’après avoir confirmé son arrêt. Garde son travail et incrémente le numéro de tentative.

### Brief à remettre à chaque agent

> Tu prends uniquement le ticket identifié dans ce brief. Lis les règles communes jointes, le besoin utilisateur, les AC, le SC, les références et le cas d’échec. Travaille dans le worktree et les chemins assignés sur la base indiquée. Respecte les contrats partagés et propose au coordinateur toute modification hors périmètre. Aucun changement dans le checkout initial, OpenTrack ou les autres worktrees. Aucun commit, push, déploiement, publication, message externe ou nouvelle délégation.
>
> Écris ou complète le test qui démontre l’écart, implémente le plus petit changement cohérent, puis prouve le succès, le refus, la reprise et la non-régression. Pour une vue, fournis la preuve du rendu réel. Conserve le diff et écris dans ton dossier de relais `handover-<tentative>.md` avec la base, les chemins, les résultats par AC et SC, les commandes, les décomptes, les preuves, les points non vérifiés et les risques. Termine en début de ligne par l’identifiant exact suivi de `-READY`, `-BLOCKED` ou `-FAILED` et du motif utile. Ne déclare jamais une réussite à partir d’un filtre vide, d’un double seul ou d’un test ignoré.

## 5. Intégration et cas particuliers

1. Crée un worktree d’intégration jetable distinct. Vérifie chaque diff sur la bonne base, y compris les fichiers non suivis, modes et suppressions intentionnelles. Sans autorisation de commit, transporte les seuls changements revus via des patches reproductibles contrôlés avec `git apply --check` et une liste des nouveaux fichiers. Conserve les écarts préexistants séparément. N’utilise pas un commit provisoire pour contourner cette règle. Seul le coordinateur assemble les changements. Si un conflit change le comportement, refais les essais concernés.
2. Pour une tâche dépendante, pars du même état intégré vérifié. Transmets le SHA et les empreintes des patches requis. En cas de changement de base ou de candidate, invalide les anciennes preuves concernées. En cas de fusion expressément autorisée, livre un commit cohérent par branche selon la politique de squash du dépôt.
3. **Kernel et Bash.** Applique [la décision par US](../features/parite-agents/plan.md#decision-harness). Relève les versions des deux processus, le profil effectif, les méthodes, les options et les droits. RPC 4 seul ne suffit pas. Si Inser peut consommer la capacité, interviens dans Inser. Sinon, identifie le défaut, vérifie les chantiers Orcharness existants, notamment DEV-TOAUTH-33, 40, 41 et 42, et prépare l’écart amont lié. Une évolution du harness se développe dans une copie Git séparée de `makescape/orcharness`, jamais en modifiant les exécutables installés. N’écris dans un autre projet qu’avec le mandat correspondant.
4. Si une évolution amont est incluse, compare la même révision sur Ubuntu de recette autorisé et sur Mac. Teste le paquet complet Kernel et Bash sur leurs profils distincts, le Kernel Windows selon la cible, la compatibilité des anciens clients, la reprise et le repli. Utilise `INSER_HARNESS_PACKAGE` dans des dossiers jetables, préserve `tiers.txt` et vérifie [la procédure de recette](../reviews/2026-12-15-revue-opentrack-inser.md#recette-paquets-mac). Aucun remplacement de l’installation personnelle.
5. **Mobile.** Exécute [MOB-01 à MOB-10](../../.usecase/mobile.md) sous le parent DEV-INS-69. Après le contrat commun, développe les cibles Apple et Android en parallèle sur chemins indépendants. Vérifie la liste et le fil, la décision sur la bonne révision, le brouillon hors ligne, l’absence d’ordre différé, les notifications neutres, la révocation et les quatre formats accessibles. Le client Web ne remplace aucune cible mobile. Distingue émulateurs et appareils physiques.

## 6. Recette et définition de fini

Démarre [QA-AZ](../../.usecase/README.md) à la référence et recommence sur la candidate commune. Inventorie les cas et les critères avant de développer. Les fichiers `.usecase/` et [les scénarios E2E](../../e2e/README.md) se complètent. La commande `plan` ne lance pas l’application. La vérification du registre contrôle la présence des preuves, dont tu dois aussi examiner le contenu.

```sh
bun .usecase/registre.ts plan
bun test ./.usecase/registre.test.ts
bun e2e/run.ts liste
```

- Commence par les tests du ticket. Vérifie que le filtre a bien sélectionné les tests. Rejoue sur le worktree intégré les suites pertinentes, puis `make check-mvp` et `cargo clippy --workspace --all-targets --locked`. Sur Mac Apple Silicon, exécute `make check-kernel` dans les conditions prévues. Consigne toute interruption, cible manquante ou erreur de préparation.
- Lance les scénarios E2E du projet en série sur instance isolée conformément à la recette. Aucun événement clavier ou souris injecté sur le bureau personnel. Respecte les permissions de l’hôte et le quota. Les parcours réels, la manipulation du presse-papiers et les actions externes se font uniquement sur les cibles de test autorisées. Vérifie le français et l’anglais, les fenêtres, le focus et le rendu. Sépare compilation, tests logiques, simulations, contrôles réels et observations visuelles.
- Pour chaque ticket, rapproche le besoin, le contrat, l’implémentation, les critères, le résultat indépendant, le diff et la preuve sur la candidate intégrée. Relis le ticket après toute modification autorisée. Un parent attend ses enfants et sa recette transversale. Ne transforme pas une couverture partielle en validation. Une anomalie reproductible doit rester traçable.
- Si le mandat autorise la clôture, applique `done` seulement quand les critères, les preuves et les conditions de livraison du ticket sont satisfaits. Sinon conserve « En cours » et indique les tickets éligibles dans le bilan. L’absence de permission pour une opération ne suspend pas les tâches indépendantes. Ne recopie aucun secret, contenu privé ou journal brut dans OpenTrack.
- Continue à distribuer les travaux admissibles et à traiter les retours tant qu’un progrès utile est possible. Attends les agents et les contrôles effectivement lancés. En cas de panne, conserve l’état, diagnostique, essaie une voie autorisée et reprends sans effet en double. Arrête-toi si tout est vérifié ou s’il ne reste que des obstacles réels sans voie autorisée. Ne crée aucune automatisation récurrente.
- Partage des points d’étape concis et rends à la fin un tableau par identifiant OpenTrack avec état réel, propriétaire, base, diff ou commit, tests, preuves, limites et prochaine action. Ajoute l’emplacement de la candidate intégrée, le bilan QA-AZ par plateforme, les dépendances restantes, les changements apportés à OpenTrack et les interventions explicitement non réalisées.

**Commence maintenant** par réconcilier l’état, présenter la première vague réellement possible puis l’exécuter. Ne t’arrête pas à la production d’un plan.
