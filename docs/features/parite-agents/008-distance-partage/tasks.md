# Tâches · Continuer ailleurs et partager un résultat

[Plan](plan.md) · [Contrats](contracts/partage.md) · [Recette](quickstart.md) · [Ordre des lots](../plan.md)

Aucune tâche d’implémentation n’est déclarée terminée. Les chemins Rust sont des points d’intégration depuis la racine du dépôt. Les futurs scénarios et les livrables hors du client sont identifiés comme tels. Un chemin de contrat est relatif à ce lot.

## Phase 1 · Préparer la recette

- [ ] T226 [P] Simuler deux hôtes homonymes, un appareil révoqué, une version privée et deux invités dans `crates/inser-agents/src/harness/mock/machine.rs`.

## Phase 2 · Établir le socle

- [ ] T227 Formaliser les identités d’hôte, les droits par client et la relecture des décisions par version dans `crates/inser-core/src/harness/mod.rs`.
- [ ] T228 Distinguer stockage privé, versions rendues accessibles et projection invitée sans héritage de droits dans `crates/inser-core/src/store/mod.rs`.

La préparation des données peut avancer en parallèle avec T227. Vérifier le refus d’une capacité absente avant les parcours qui la requièrent. Commencer chaque US par son test en échec, terminer par les trois critères et le résultat mesurable indiqués.

<a id="us44"></a>

## Phase 3 · [US44 · Rattacher un hôte Agents distant](spec.md#us44) · P2

Dépend de [US39](../007-services/spec.md#us39). [FR-044 et AC-44.1 à .3](spec.md#us44) · [Contrat](contracts/partage.md#us44)

- [ ] T229 [US44] Tester homonymes, changement de capacité, trou de journal, révocation et décision traitée par un autre poste dans `crates/inser-core/src/harness/mod.rs`.
- [ ] T230 [US44] Définir le rattachement Agents distinct de l’accès dossier, qualifier toutes les identités par hôte et imposer la reprise par curseur dans `crates/inser-core/src/harness/mod.rs`.
- [ ] T231 [US44] Qualifier les caches et intentions par hôte, reconstruire une session après trou de journal ou révocation dans `crates/inser-agents/src/store/connect.rs`.
- [ ] T232 [US44] Livrer l’association et le journal distant de `contracts/partage.md` côté hôte puis le client Web dédié en respectant le contrat du dépôt. Documenter séparément les frontières d’exécution dans `plan.md`.
- [ ] T233 [US44] Présenter les hôtes et appareils, leur portée et leur révocation, puis raccorder la vue à distance et le client web prévu au même contrat dans `crates/inser-agents-settings/src/pages/harness.rs`.

**Sortie** — [Recette SC-044](quickstart.md#us44). Depuis deux clients et deux hôtes homonymes, chaque message atteint seulement la session choisie. Une reconnexion n’ajoute aucun tour et un appareil révoqué ne reçoit plus de données.

<a id="us45"></a>

## Phase 4 · [US45 · Suivre et décider depuis une application mobile](spec.md#us45) · P2

Dépend de [US44](spec.md#us44) et [US36](../006-activite/spec.md#us36). [FR-045 et AC-45.1 à .3](spec.md#us45) · [Contrat](contracts/partage.md#us45)

- [ ] T234 [US45] Tester le clic d’alerte tardif, le mode hors ligne, la révocation et deux réponses concurrentes sur le contrat partagé dans `crates/inser-agents/src/store/tests/queue_recovery.rs`.
- [ ] T235 [US45] Exposer la lecture bornée du fil et du diff, la décision conditionnelle et la remise de notifications neutres par appareil dans `crates/inser-core/src/harness/mod.rs`.
- [ ] T236 [US45] Revalider la demande par identifiant avant toute réponse mobile et propager la décision à tous les appareils dans `crates/inser-agents-shell/src/board.rs`.
- [ ] T237 [US45] Réaliser le parcours d’association, fil, diff, consentement et notification du client iOS et iPadOS décrit dans `contracts/partage.md`, puis valider VoiceOver et les tailles de texte agrandies.
- [ ] T238 [US45] Réaliser le même parcours sur le client Android prévu dans `contracts/partage.md`, y compris tablette, retour d’arrière-plan, TalkBack et révocation.
- [ ] T239 [US45] Ajouter la gestion des appareils mobiles côté poste, la portée des notifications, les options de révocation et le diagnostic de synchronisation dans `crates/inser-agents-settings/src/pages/harness.rs`.

**Sortie** — [Recette SC-045](quickstart.md#us45). La même recette sur iPhone, tablette et Android produit une seule décision par demande, zéro extrait sur écran verrouillé et zéro validation hors ligne rejouée.

<a id="us46"></a>

## Phase 5 · [US46 · Conserver une bibliothèque de résultats versionnés](spec.md#us46) · P2

Livrable après le socle. [FR-046 et AC-46.1 à .3](spec.md#us46) · [Contrat](contracts/partage.md#us46)

- [ ] T240 [US46] Tester deux éditions concurrentes, une source absente, la restauration additive et la lecture après archivage dans `crates/inser-agents/src/review/files.rs`.
- [ ] T241 [US46] Concevoir les versions immuables par projet, l’écriture atomique des contenus, la reprise et la projection filtrée par droit dans `crates/inser-core/src/store/mod.rs`.
- [ ] T242 [US46] Vérifier les contenus à l’entrée et à l’export puis traiter les collisions d’écriture sur une même version parente dans `crates/inser-agents/src/review/files.rs`.
- [ ] T243 [US46] Ajouter le stockage partagé par projet prévu dans `contracts/partage.md` avec contrôle de révision parente et historique récupérable sur deux postes.
- [ ] T244 [US46] Ajouter « Enregistrer dans la bibliothèque », recherche, comparaison, export et restauration sans écrasement dans `crates/inser-agents-shell/src/session_panel/dashboard.rs`.

**Sortie** — [Recette SC-046](quickstart.md#us46). Deux versions suivies d’une restauration donnent trois versions retrouvables. L’export de la première garde le même contenu après archivage du fil et après un enregistrement interrompu.

<a id="us47"></a>

## Phase 6 · [US47 · Consulter un document interactif produit par le fil](spec.md#us47) · P2

Dépend de [US46](spec.md#us46). [FR-047 et AC-47.1 à .3](spec.md#us47) · [Contrat](contracts/partage.md#us47)

- [ ] T245 [US47] Tester un type inconnu, une source volumineuse, deux états de filtre et un effet explicitement refusé dans `crates/inser-agents/src/review/files.rs`.
- [ ] T246 [US47] Définir le document déclaratif borné et la séparation entre contenu immuable, état de lecture et commande à confirmer dans `crates/inser-agents/src/review/tabs.rs`.
- [ ] T247 [US47] Ouvrir la version rendue depuis son message et relier les demandes d’action au circuit ordinaire de permission dans `crates/inser-agents-ui/src/thread/timeline.rs`.
- [ ] T248 [US47] Rendre les blocs en composants GPUI avec navigation clavier, export de la vue et présentation statique de secours dans `crates/inser-agents-ui/src/review/files_tab.rs`.

**Sortie** — [Recette SC-047](quickstart.md#us47). Deux lecteurs appliquent des filtres différents sans modifier les données source. Une action refusée produit zéro effet et la même version reste lisible en mode statique.

<a id="us48"></a>

## Phase 7 · [US48 · Partager une version et recueillir des retours](spec.md#us48) · P2

Dépend de [US46](spec.md#us46) et [US44](spec.md#us44). [FR-048 et AC-48.1 à .3](spec.md#us48) · [Contrat](contracts/partage.md#us48)

- [ ] T249 [US48] Tester le périmètre d’une version, la révocation pendant une réponse, l’expiration et les doublons de commentaire dans `crates/inser-core/src/store/mod.rs`.
- [ ] T250 [US48] Décrire un accès invité distinct du rattachement à un hôte, valider le droit à chaque lecture ou commentaire et tracer la révocation dans `crates/inser-core/src/harness/mod.rs`.
- [ ] T251 [US48] Indexer les commentaires par version avec une identité de requête et appliquer la révocation dès la prochaine opération dans `crates/inser-core/src/store/mod.rs`.
- [ ] T252 [US48] Fournir au lecteur invité la vue expurgée et le dépôt de commentaire du contrat `contracts/partage.md`, vérifier la révocation en cours de chargement de pièce et en cours de saisie.
- [ ] T253 [US48] Ajouter aperçu invité, durée, droits, copie volontaire du lien, suivi des commentaires et révocation immédiate dans `crates/inser-agents-shell/src/session_panel/dashboard.rs`.

**Sortie** — [Recette SC-048](quickstart.md#us48). Un lien version 2 ne donne accès ni à la version 3 ni au fil. Après expiration ou révocation, la lecture suivante et l’ajout de commentaire sont refusés.

## Phase 8 · Vérification croisée

- [ ] T254 [P] Créer le scénario `e2e/3-difficile/D38-appareils-et-partage.yaml` couvrant un appareil distant, une décision déjà traitée, deux versions de rapport et une révocation pendant annotation.
- [ ] T255 Vérifier l’archivage du fil, les données hors ligne et l’absence de navigation invitée vers les sessions privées dans `crates/inser-agents-shell/src/session_panel/dashboard.rs`.
- [ ] T256 Exécuter les vérifications de [quickstart.md](quickstart.md), consigner capacités, résultats observés, captures expurgées et limites par US. Vérifier la [définition de fini](../checklists/requirements.md) avant de cocher.

## Ordre et parallélisme

Les numéros de phase facilitent le suivi. L’ordre impératif suit les dépendances de chaque US. Les phases indépendantes peuvent avancer après le socle quand elles ne modifient pas les mêmes fichiers. T254 peut être préparée en parallèle de T255. Les actions à effet externe se vérifient sur doubles ou dans un environnement de recette autorisé.
