# Conception - Lot 5 : écrans et réglages

> **Nom du harness.** Document écrit quand le harness s'appelait termorcharness (RPC 1 et 2) : ces mentions sont historiques. Le harness actuel est orcharness (`makescape/orcharness`, daemon `orcharness-kerneld`, RPC 4). Voir le [README](../../../README.md#orcharness-en-développement).

> **inser natif.** Document écrit pour l'app d'origine (Tauri 2 + React 19), gardé pour l'historique des choix ; le comportement décrit reste la référence. Les chemins `src/…` sont remplacés par leur module Rust ; les autres noms `.ts` / `.tsx` se retrouvent dans la table de correspondance de [docs/README.md](../../README.md). Équivalences : CodeMirror → éditeur de gpui-kit (tree-sitter) ; xterm.js → `alacritty_terminal` (`inser-terminal`) ; `localStorage` / IndexedDB → fichiers JSON du dossier de données ; commandes Tauri (`invoke`, `Channel`) → appels directs à `inser-core` ; `inser.harness` / `inser.mock.*` → `INSER_HARNESS=mock`.

- **Spec :** [spec.md](spec.md), AC-5.1 à AC-5.4
- **Date :** 2026-11-30
- **Statut :** Approuvée le 2026-11-30

## Ce que le harness installé permet (0.2.4)

| Besoin | Source | Dans inser |
|---|---|---|
| Activité par jour et par heure (AC-5.1) | `harness_activity` | à ajouter au client |
| Coût et tokens détaillés | `harness_usage_summary`, **absente de 0.2.4** | la page « Usage » actuelle l'attend |
| Historiques locaux de Codex et Claude Code | **aucune méthode** : fichiers de la machine | commande Rust à écrire |
| Approbations, Journal, Activité, Suivi | instantané, `harness_journal`, `harness_answer`, `harness_engine_places` | déjà au client |
| Noyaux Python | `harness_kernels` | à ajouter au client |
| Réglages d'OpenCode | `harness_opencode_settings` et `_save` | à ajouter au client |
| Masquer un modèle, thèmes | aucune : préférences d'inser | `localStorage` |

## Ce que tu verras

| Élément | AC | Comportement |
|---|---|---|
| Navigation | 5.3 | champ « Rechercher un réglage », groupes Compte, Sessions, Application ; Entrée ouvre la première page trouvée |
| Forfait et usage | 5.1 | « Tous les comptes » puis un onglet par compte ; fenêtres de quota ; tours, tâches, tokens, coût, séries ; calendrier de 53 semaines ; tokens sur 30 jours ; tours par heure |
| Historiques locaux | 5.1 | comptés sur demande, sans les sessions déjà passées par le harness |
| Approbations | 5.2 | « En attente » (répondre sur place) et « Historique » (qui a décidé, quoi, pour quelle durée) |
| Activité | 5.2 | les 50 derniers faits depuis l'ouverture de la fenêtre ; un clic ouvre la session |
| Suivi des sessions | 5.2 | Attend ta réponse, En file, En cours, Terminées |
| Journal | 5.2 | 100 événements à la fois, « Plus ancien », filtre par session, détail au clic |
| Application | 5.3 | page « Harness » actuelle, avec l'état du paquet installé |
| Développement | 5.3 | état du harness, noyaux Python actifs, drapeaux |
| Modèles visibles | 5.3 | un interrupteur par modèle, appliqué au sélecteur ; « Tout afficher » |
| OpenCode | 5.3 | identité, exécution, variables, modèles personnalisés ; un secret saisi n'est jamais relu |
| Apparence | 5.4 | thèmes Graphite, Clair, Sombre, Bordeaux et Système ; accent ; texte de 12 à 16 px ; densité des réglages |

## Architecture

```mermaid
flowchart LR
    nav["SettingsNav + pages.ts : table et filtre [modifié]"] --> follow["Approbations, Activité, Suivi, Journal [nouveau]"]
    nav --> usage["Forfait et usage [modifié]"]
    nav --> look["Apparence [nouveau]"]
    nav --> app["Application, Développement, Modèles, OpenCode [nouveau]"]
    follow --> store["store des agents [modifié]"]
    store --> h["termorcharness"]
    usage -- "harness_activity" --> h
    usage -- "local_activity" --> rust["Rust : historiques locaux [nouveau]"]
    rust -- "lecture seule" --> files["JSONL de Codex et Claude Code"]
    rust -- "sessions déjà comptées" --> db["journal.sqlite3 du harness"]
    app -- "kernels, opencode" --> h
    look -- "data-theme" --> tokens["theme.css, thread.css, xterm, CodeMirror [modifié]"]
    classDef new fill:#d4f8d4,stroke:#2e7d32,color:#000
    class follow,look,app,rust new
```

## Compter l'usage sans doublon

```mermaid
sequenceDiagram
    participant U as Utilisateur
    participant P as Forfait et usage
    participant H as termorcharness
    participant R as Rust (local_activity)
    U->>P: ouvre la page
    P->>H: harness_activity (53 semaines)
    H-->>P: jours et heures par fournisseur
    P-->>U: chiffres du harness
    U->>P: « Inclure les historiques locaux »
    P->>R: local_activity
    R->>R: lit au journal les sessions déjà comptées
    alt journal lisible
        R->>R: lit les JSONL, écarte ces sessions et les répétitions
        R-->>P: jours et heures en plus, coût marqué « partiel »
    else journal illisible
        R-->>P: avertissement, rien n'est ajouté
    end
    P-->>U: totaux fusionnés
```

## Solution

- **Navigation** : la liste des pages devient une table (titre, description, icône, groupe), filtrée ; flèches et dépliage des moteurs gardés.
- **Suivi** : Approbations réutilise le chemin de réponse du fil, confiance avec son détail comprise ; un secret renvoie à la session. Activité est un tampon en mémoire.
- **Forfait et usage** : une seule page, bâtie sur `harness_activity`, qui marche avec le harness installé. Le détail de coût et de tokens existant s'ajoute quand le harness le propose.
- **Historiques locaux** : lus en Rust, en lecture seule, avec un cache par fichier. Seuls des nombres remontent à la fenêtre ; aucun contenu n'est gardé ni envoyé.
- **Thèmes** : mêmes noms de variables, redéfinies par thème. xterm est repeint à chaque changement ; CodeMirror et `crates/inser-agents-ui/src/theme.rs` reçoivent une variante claire, couleurs de syntaxe comprises.

## Choix retenus

| Question | Choix |
|---|---|
| Thème par défaut | **Graphite** d'inser, avec son accent ambre ; rien ne change sans choix |
| Portée d'un thème | **toute la fenêtre**, mode Editor compris (la barre de titre est commune) ; la spec ne visait que le mode Agents |
| Accents | Ambre, plus les sept de Codescape |
| Historiques locaux | **sur demande**, choix retenu |
| Extensions | pas de page : inser ne gère qu'un paquet signé, son état va dans « Application » |
| Remise à zéro du harness | non proposée (elle écarte tout le dossier de données) |

## Alternatives écartées

- **Garder la page « Usage » seule** : elle attend une méthode que le harness installé n'a pas.
- **Lire les historiques depuis la fenêtre** : des centaines de fichiers, et leur contenu passerait côté web.
- **Thème limité au mode Agents** : deux palettes dans la même fenêtre, et des couleurs à relire ailleurs que sur la racine.
- **Reprendre la règle « modèles de moins de 4 mois »** : le harness ne donne pas la date de sortie d'un modèle.

## Risques

| Risque | Parade |
|---|---|
| Compter deux fois une session | identifiants lus au journal ; en cas de doute, rien n'est ajouté |
| Format du journal ou des JSONL différent | lecture tolérante, avertissement, jamais de chiffre deviné |
| Premier parcours long | travail hors du fil principal, cache, progression affichée |
| Thème Clair illisible par endroits | revue de chaque écran dans les quatre thèmes, contrastes mesurés |
| OpenCode écrit la configuration et des secrets | confirmation, secrets jamais relus, refus du harness tels quels |
| Méthode absente d'un autre harness | « non disponible avec cette version », sans bouton mort |

## Découpage

1. **Naviguer et suivre** : navigation et filtre, Approbations, Activité, Suivi, Journal, Application, Développement (aucun code Rust).
2. **Apparence** : thèmes, accent, taille du texte, densité (aucun code Rust).
3. **Usage et modèles** : Forfait et usage, historiques locaux, modèles visibles, OpenCode.

Je vérifie dans l'application après chaque partie.

## Réalisé : partie 1

Aucun code Rust, aucune dépendance. Tout se teste sur le mock et par des tests (happy-dom pour les écrans).

| Tâche | Fichiers | Comment |
|---|---|---|
| S1 Navigation | `settings/pages.ts` (`NAV_PAGES`, `filterNav`, `firstFound`), `settings/PageIcon.tsx`, `settings/SettingsNav.tsx`, `crates/inser-agents-shell/src/palette.rs` | table titre, description, icône, groupe ; trois groupes ; « Rechercher un réglage » sans accents ni casse (titre, description, moteurs par nom ou fournisseur) ; groupes vides masqués ; Entrée ouvre la première page ; ↑/↓ passent par le champ ; la palette lit la même table |
| S2 Approbations | `settings/ApprovalsPage.tsx`, `settings/follow.ts`, `settings/sessionLink.ts`, `settings/useJournal.ts` | En attente : toutes les cartes (chats latéraux rattachés à leur mère), détail requête, dossier, session ; réponse par l'`answer` du store avec `approvalOptions` ; confiance par `TrustDock` ; secret : « Saisir la valeur dans la session ». Historique : `permission.decided` par 100, tes réponses, ce qu'elles couvrent et les refus |
| S3 Activité, Suivi | `settings/ActivityPage.tsx`, `settings/SlotsPage.tsx`, `store.ts` (`activity`, rempli dans `onUpdate`) | 50 faits en mémoire depuis l'ouverture, gardés si le lien se perd ; quatre groupes avec `harness_engine_places` relu toutes les 2 s ; « Nouvelle session » |
| S4 Journal | `settings/JournalPage.tsx`, `settings/useJournal.ts` | pages de 100, « Plus ancien » (`beforeSeq`), filtre par session, heure et résumé, charge JSON au clic, rendue comme texte ; `content-visibility` sur les lignes |
| S5 Application, Développement | `settings/HarnessPage.tsx`, `settings/FlagsPage.tsx`, `settings/DevStatus.tsx`, `harness/{contract,client,tauri,mock}.ts`, `harness/contract.drift.test.ts` | `harness_kernels` au contrat, au client, à Tauri et au mock ; `HarnessStatus` lit aussi `sandbox`, `python`, `engineSandbox`, `engineSandboxSource` (facultatifs) ; état et noyaux relus toutes les 2 s ; le test de dérive vérifie que chaque méthode appelée par `TauriHarness` est dans `HarnessMethod` du contrat généré |

Le mock tient maintenant un journal général (`harness_journal` sans type ou `permission.decided`) tiré des updates qu'il émet, des créations et des réponses ; il honore `unknownMethods` pour `harness_kernels` et `harness_journal`.

### Écarts

- **Clés de page gardées** : « Application » reste la page `harness` et « Développement » la page `flags` (l'ancienne « Drapeaux », dont elle garde le contenu sous l'état et les noyaux). Les liens « Drapeaux » des modules expérimentaux y mènent toujours ; rien de stocké ne change.
- **Usage** garde son titre : « Forfait et usage » vient avec la partie 3.
- **Groupes** : Budgets et Repli de quota vont dans Compte, Nouvelles tâches dans Sessions, Serveurs MCP, Projets de confiance et Secrets dans Application (Codescape n'a pas ces pages).
- **Approbations** : les portées sont les boutons du fil (Approuver, « Autoriser pour ce tour », « Toujours autoriser pour cette tâche ») posés côte à côte, sans menu « Plus ». L'historique suit Codescape : les autorisations de routine de la politique sont omises.
- **Suivi des sessions** : une session attend aussi quand un de ses chats latéraux a une carte.
- **Activité** : seule une update qui change l'état d'une tâche connue fait un fait (un statut répété n'en fait pas).

## Vérification dans l'application (partie 1, 2026-11-30)

Harness réel, une session jetable sur le dépôt temporaire (Haiku, effort faible), supprimée ensuite.

- **Vérifié** : navigation et recherche (résultat unique, aucun résultat, Entrée) ; Approbations (demande de confiance avec son détail, refusée depuis la page) ; Activité ; Suivi des sessions ; Journal et détail d'un événement ; Application ; Développement.
- **À savoir** : l'historique des Approbations ne montre que `permission.decided` ; les décisions de confiance restent visibles dans le Journal.
- **Non vérifié** : réponse à une demande d'exécution, « Plus ancien » (moins de 100 événements), noyau Python actif.

## Réalisé : partie 2

Aucun code Rust, aucune dépendance, aucune permission nouvelle. Préférences dans `localStorage` (`inser.appearance`).

| Tâche | Fichiers | Comment |
|---|---|---|
| A1 Thèmes | `styles/theme.css`, `features/agents/thread/thread.css`, `stores/appearance.ts`, `index.html`, `crates/inser-app/src/main.rs`, `crates/inser-app/src/shell/mod.rs` (classe `chassis`), `styles/theme.test.ts`, `stores/appearance.test.ts` | mêmes variables redéfinies sous `:root[data-theme="light" \| "dark" \| "bordeaux"]` et `:root[data-accent="…"]` ; sans attribut, le Graphite du `@theme` (rien n'est posé pour Graphite, Ambre, 13 px, Standard) ; Système suit `prefers-color-scheme` en direct ; le script d'index.html pose la racine avant le premier rendu (même résultat que le store, testé) ; le test lit les deux feuilles et mesure chaque thème avec chaque accent |
| A2 Page Apparence | `settings/AppearancePage.tsx`, `settings/pages.ts` (`appearance`, groupe Application), `settings/PageIcon.tsx` (Palette), `crates/inser-agents-settings/src/screen.rs`, `settings/ui.tsx` (densité), `settings/AppearancePage.test.ts` | tuiles de thème avec aperçu, pastilles d'accent et ce qu'elles colorent, taille du texte (`NumberField`), densité (`Segmented`) ; groupes radio au clavier (flèches, Origine, Fin ; le choix suit le focus), effet immédiat |
| A3 Suivi du thème | `terminal/sessions.ts` (`onThemeChange`), `review/terminals.ts`, `editor/theme.ts` (`darkMode`, `onDarkChange`), `editor/buffers.ts`, `editor/DiffView.tsx`, `explorer/FileIcon.tsx`, `review/SideChat.tsx` | xterm repeint (les deux sortes, affichés ou non) au changement de thème ou d'accent ; drapeau `dark` de CodeMirror dans un compartiment, reconfiguré dans chaque état et dans le diff ouvert ; syntaxe, aperçu Markdown et lignes de code suivent par leurs variables ; voiles blancs de `crates/inser-agents-ui/src/theme.rs` passés en `--th-veil` (noir sur Clair) ; icônes Material `_light` sur Clair |

Mesures (theme.test.ts) : `fg`, `fg-soft`, `fg-muted` sur `chrome` (chaque arrêt du dégradé Bordeaux), `panel`, `thread`, `group` ; `fg` sur `raised`, `panel-active`, `card`, `selection` ; accent sur `panel`, `thread`, `group` (3:1 sur `chrome`, où il ne colore que des icônes) ; `on-accent` sur l'accent ; syntaxe, Git, diagnostics, ANSI ; textes du fil, bulle, bouton principal et Envoyer : tous au moins 4,5:1. L'accent reste à un écart oklab d'au moins 0,12 du rouge « attend ta réponse ».

### Écarts

- **Fond natif de la fenêtre** : il reste celui de `tauri.conf.json` (Graphite). Le changer au démarrage demande `core:window:allow-set-background-color`, une permission nouvelle : non fait. Le script d'index.html applique le thème avant le premier rendu de la page ; avec Clair, la fenêtre peut montrer le gris graphite le temps que WebView2 peigne.
- **Accent « Graphite » de Codescape** nommé « Neutre » : il porterait le nom du thème.
- **Teintes sur Clair** : Ambre `#8f5a00` (le `#f2a14a` fait 2:1 sur blanc, et un ambre plus orangé se confond avec le rouge) ; Rose, Sarcelle et Émeraude en 700 (le 600 de Codescape fait 3,4 à 4,2:1).
- **Rose sur Clair** : le rouge « attend ta réponse » (`danger`) passe à l'orange brûlé `#b84500`, sinon trop proche de l'accent.
- **Bouton principal du fil** : avec un accent autre qu'Ambre, `th-primary` (Envoyer, « Faire confiance », anneau, radios du sélecteur) prend l'accent, texte `on-accent`. Avec Ambre, le bleu de T3 reste (pas d'aplat ambre, DESIGN.md).
- **Bordeaux** : `fg-muted` plus clair que celui de Codescape (`#b3aca7`), pour tenir 4,5:1 sur le dégradé ; le dégradé ne peint que le châssis (`--chrome-fill`), `chrome` reste un aplat neutre (fond des champs) ; survol du châssis en voile blanc, sélection `raised` en aplat (Codescape : voile blanc).
- **Sombre et Bordeaux** : le fil reste un cran plus sombre que les panneaux, comme dans Graphite.
- **Taille du texte** : elle passe par la taille de la racine ; les tailles en px des classes (`text-[12.5px]`…) sont ramenées en rem dans theme.css, marges et rayons figés en px. Titres compris ; l'éditeur et le terminal gardent leur propre réglage ; icônes et tailles posées en style ne suivent pas.
- **Densité** : marges de la colonne, en-tête de page et espacement des sections des réglages ; la hauteur des lignes ne change pas.
- **Graphite inchangé, donc mesuré tel quel** : `fg-muted` sur `raised` 4,0:1 (menus), `fg-faint` 4,1:1 sur `panel` (secondaire), texte blanc sur `danger` 3,9:1 (bouton Supprimer ; aussi dans Sombre et Bordeaux, qui gardent ce rouge). Le test exige ces paires ailleurs seulement, ou ne les exige pas.
- **Accent Bleu ou Indigo** : proche de `diag-info` (« En cours » au Board, à côté de « En revue » en accent) ; non traité, la demande ne visait que « attend ta réponse ».
- **Réglages du mode Editor** : leur section « Apparence » (icônes de fichiers) reste ; la page Apparence est dans les réglages du mode Agents.

## Vérification dans l'application (partie 2, 2026-11-30)

- **Vérifié** : Graphite inchangé sans choix ; page Apparence ; Clair, Sombre et Bordeaux sur le châssis, le fil, le diff, l'aperçu, le panneau de session, un menu, le terminal (repeint en direct) et l'éditeur ; trois accents ; texte à 16 px. Préférences remises par défaut ensuite.
- **Non vérifié** : thème Système au changement de Windows, densité à l'écran, les cinq autres accents.

## Réalisé : partie 3

Aucune dépendance nouvelle (npm ou cargo). Une commande Rust (`local_activity`), en lecture seule. Aucun vrai historique ni journal ouvert pendant le travail : les formats viennent du code du harness (tag `v0.2.4`) et de la référence (`src/settings/activity/local.rs`), les tests Rust écrivent leurs fichiers dans un dossier temporaire.

| Tâche | Fichiers | Comment |
|---|---|---|
| U1 `harness_activity` | `harness/{contract,client,tauri,mock,mockActivity}.ts`, `harness/contract.drift.test.ts`, `harness/mockActivity.test.ts` | `ActivityCall`, `DayActivity`, `ProviderActivity` au contrat (et les types OpenCode) ; `activity`, `localActivity`, `opencodeSettings`, `saveOpencodeSettings` au client, à `TauriHarness` et au mock (activité tirée de `usageFixture`, mêmes refus de paramètres, `unknownMethods` honoré) ; le test de dérive compare ces six types au contrat généré et exige `harness_activity` et les deux méthodes OpenCode dans `HarnessMethod` |
| U2 Forfait et usage | `settings/UsagePage.tsx`, `settings/UsageActivityPanel.tsx`, `settings/useUsageActivity.ts`, `crates/inser-agents/src/usage_activity.rs`, `crates/inser-agents/src/usage_summary.rs` (préférences), `settings/pages.ts`, `crates/inser-agents-shell/src/usage_meters.rs`, `crates/inser-agents-shell/src/session_panel.rs`, `store.ts` (`setUsagePrefs`), `usageActivity.test.ts`, `settings/UsagePage.test.ts` | une page : onglets « Tous les comptes » puis un par compte d'abonnement connecté (forfait en étiquette, ←/→, Origine, Fin), forfaits et fenêtres (`UsageWindows`), activité (Tours, Tâches, Tokens, Coût API, Série en cours, Meilleure série ; calendrier de 53 semaines lundi en haut, Tours / Tokens ; tokens sur 30 jours et tours par heure empilés par fournisseur), puis « Coût et tokens » (`harness_usage_summary`) seulement si le harness répond. Couleurs : accent à 35, 55, 80 et 100 % et `hairline` pour le calendrier, `agent-claude`, `agent-codex`, `agent-opencode` (sinon `fg-muted`) pour les fournisseurs. Chaque graphique a un résumé (`role=img`) et ses chiffres dans un tableau replié. Un compteur du pied ou la ligne Utilisation du panneau de session ouvrent l'onglet de leur compte |
| U3 Historiques locaux | `crates/inser-core/src/local_activity.rs`, `crates/inser-core/src/harness/mod.rs` (`data_dir`), `crates/inser-core/src/lib.rs` | lus seulement après « Inclure les historiques locaux » (choix retenu dans `inser.agents.usagePage`, retiré par le même interrupteur, qui oublie aussi les chiffres) ; `spawn_blocking`, cache par fichier (taille, date), lignes de plus de 4 Mio sautées sans être gardées, contenu des messages jamais gardé (seuls le type des parties et les compteurs sont lus) ; journal ouvert `SQLITE_OPEN_READ_ONLY` + `query_only` ; tours dédoublonnés par identifiant, relevés Codex répétés écartés, réponses Claude comptées une fois par message et requête ; rien que des quarts d'heure UTC, des sessions distinctes et `chatgpt` / `claude` remontent |
| U4 Modèles visibles | `crates/inser-agents/src/model_visibility.rs`, `settings/ModelsPage.tsx`, `thread/ModelPicker.tsx`, `features/settings/controls.tsx` (`Toggle` : `disabled`, `title`), `modelVisibility.test.ts` | `inser.agents.hiddenModels` (masqués par moteur) ; le sélecteur montre les non masqués et le modèle en cours, et « N modèles masqués (Réglages, Modèles visibles) » ; sans choix valable, la nouvelle session part sur le premier visible ; tout masqué (catalogue changé) : tout est montré ; le dernier visible d'un moteur a son interrupteur figé ; « Tout afficher » par moteur et pour tous |
| U5 OpenCode | `settings/OpenCodePage.tsx`, `settings/opencode.ts`, `settings/opencode.test.ts`, `settings/ModelsOpenCode.test.ts` | sections Identité (nom affiché, Activer), Exécution (binaire, URL, mot de passe), Variables, Modèles personnalisés (`fournisseur/modèle`, nom, contexte facultatif) ; « Enregistrer… » puis confirmation qui dit combien de valeurs partent au coffre ; secrets dans des champs masqués non contrôlés, lus à l'envoi et vidés ; refus du harness tel quel |

### Écarts

- **Activité par fournisseur** : `harness_activity` compte par fournisseur du registre, pas par compte. Un onglet de compte montre son forfait et l'activité de son fournisseur (tous ses comptes), comme Codescape.
- **Onglets** : seulement les comptes d'abonnement connectés (ceux des compteurs). Une instance à clé d'API n'a pas d'onglet (Codescape lui en donne un) ; son activité est dans « Tous les comptes ». Un onglet retenu dont le compte n'est pas encore lu affiche « Tous les comptes » sans oublier le choix.
- **Historiques locaux sur demande** : Codescape les lit à chaque ouverture ; ici, jamais avant l'interrupteur (choix de la conception). Le Rust rend des quarts d'heure UTC et la fenêtre les range sur ses jours et heures (changements d'heure compris, fuseaux à 30 ou 45 minutes aussi) : pas de crate de dates.
- **Sessions écartées** : `engine.codex.usage.threadId` et `engine.claude.init.sessionId`. `engine.claude.usage.session` (lu par Codescape) est un nombre dans termorcharness 0.2.4 : il n'est retenu que s'il est un texte. Le dossier du journal vient de `harness_status` du daemon qui tourne ; harness arrêté ou journal illisible : un avertissement par historique présent, rien d'ajouté.
- **Format inconnu** : jugé par fichier (Codex sans `session_meta`, Claude sans ligne reconnue) : ce fichier n'est pas compté et le nombre de fichiers écartés est dit ; les autres le sont.
- **Coût** : les historiques locaux n'ont pas de coût ; dès qu'ils s'ajoutent, « Coût API · partiel » et une phrase le disent.
- **Mesure « Limites » retirée** : les fenêtres de quota sont en tête de page. Une préférence enregistrée à « Limites » revient à « Coût ». Le détail garde ses périodes, mesures et tableaux, sous l'activité.
- **Survol des graphiques** : info-bulle native (`title`) plutôt que la bulle flottante de Codescape ; le texte équivalent est un tableau replié sous chaque graphique (jours actifs du calendrier, 30 jours, 24 heures).
- **Modèles visibles** : une page à part dans Compte (Codescape : dans Fournisseurs, avec ordre et favoris, non repris). Préférence par moteur, pas par instance. Pas de règle des 4 mois (aucune date de sortie dans le harness) : un nouveau modèle apparaît.
- **OpenCode** : une variable enregistrée garde son nom (la renommer : la retirer puis l'ajouter). Après un refus du harness, les valeurs secrètes saisies sont à retaper (elles ne sont gardées nulle part). L'enregistrement est refusé par le harness pendant un tour OpenCode, tel quel.
- **Navigation** : Compte devient Agents, Fournisseurs, Forfait et usage, Modèles visibles, OpenCode, Budgets, Repli de quota. La clé de page `usage` reste.
- **`localActivity` au client** : une commande d'inser, pas une méthode du harness, mise dans `HarnessClient` pour que le mock la simule (le test de dérive ne la cherche pas au contrat).

### Non vérifié

- À l'écran : rien (pas de pilotage de l'application).
- Les formats réels de Codex et de Claude Code sur cette machine : aucun fichier réel n'a été lu, même pour ses clés ; les lecteurs suivent la référence et sont tolérants (ligne inconnue sautée).
- La lecture du journal pendant que le daemon écrit (WAL), et la durée d'un premier parcours sur de gros historiques.
- L'enregistrement OpenCode sur le harness réel (aucune écriture faite).

## Vérification dans l'application (partie 3, 2026-11-30)

- **Vérifié** : « Forfait et usage » (onglets, forfaits réels, chiffres et graphiques à zéro, faute de session au journal) ; « Modèles visibles » (un modèle masqué disparaît du sélecteur, « Tout afficher » le rend ; préférence d'essai retirée) ; « OpenCode » en lecture.
- **Corrigé** : le catalogue d'un moteur désactivé n'est plus demandé (erreur « OpenCode est désactivé » à l'ouverture de « Modèles visibles »).
- **Non vérifié** : lecture réelle des historiques locaux (jamais activée sans l'accord de l'utilisateur), graphiques avec des données, enregistrement d'OpenCode.
