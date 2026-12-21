# Typographie, langues et lisibilité du fil

Revue du 12 décembre 2026 sur macOS. Les [rôles de texte](../../crates/inser-ui/src/typography.rs)
donnent au fil et à la saisie un corps de 15 px sur une ligne de 24 px. L’interface
utilise 13/18 et les titres de session 12/16. Toutes les valeurs sont en pixels
logiques à l’échelle de référence. Le [guide visuel](../../DESIGN.md#typographie)
détaille les rôles.

## Ce que déclare Grok Build

Les relevés portent sur les ressources de Grok Build 3.34.14 installées sur ce Mac.
Les lettres entre crochets renvoient au registre de preuves en bas de page.

| Question et état | Observation | Confiance et limite |
| --- | --- | --- |
| Quelles familles sur Mac ? Résolue pour les styles fournis [A, B, C, D] | La fenêtre utilise la pile système Apple. Les styles à chasse fixe privilégient SF Mono, puis Monaco et Menlo. L’éditeur de code a sa propre liste, qui commence par Menlo, Monaco et Courier New. | Élevée pour les déclarations. La présence de JetBrains Mono dans le paquet ne suffit pas pour en faire la famille par défaut. |
| Quelle échelle ? Résolue [C, D, E] | Les couples corps/ligne vont de 10/12 à 22/26. Les intermédiaires sont 11/14, 12/16, 13/18, 15/22, 15/24, 17/21 et 19/26. Les graisses vont de 400 à 700. | Élevée pour les valeurs. Le rôle choisi dépend de la vue. |
| Quels usages ? Résolue pour les vues étudiées [A, B, E] | La barre latérale associe 12/16 aux cellules et 11/14 aux légendes. Les messages et la saisie de conversation emploient 15/24. Les titres de conversation vont de 22/28 à 13/18. La file possède aussi une variante compacte. | Élevée pour les styles identifiés. Le rapprochement avec les composants d’Inser est un choix de conception. |
| Quelles valeurs pour le code ? Résolue [C, D, E] | L’éditeur démarre à 12 px et un facteur de ligne de 1,5 sur Mac. Les autres plateformes ont 14 px et 1,35. Le code inclus dans un message a ses propres styles. | Élevée pour les valeurs par défaut. Les préférences individuelles peuvent les remplacer. |
| Peut-on mesurer les polices actives de Grok ? Partiel [F, G, H] | L’inspection passive de la fenêtre a exposé des groupes et des boutons sans métriques de texte. La version distribuée a refusé le lancement avec le port de débogage. | Les familles finalement résolues et le rendu de chaque glyphe dans Grok restent inconnus. |

## Adaptation dans Inser

- Les [polices](../../crates/inser-ui/src/fonts.rs) sont celles de la plateforme.
  Sur ce Mac, le journal de démarrage d’Inser confirme `.SystemUIFont`,
  `.AppleSystemUIFontMonospaced` et `Menlo`. Aucun fichier de police de Grok
  n’est distribué. GPUI garde l’espacement natif des caractères. Les petits
  ajustements CSS d’approche, par exemple −0,08 px pour le corps, restent propres
  à la référence [E].
- La file utilise 13/18. Le code au fil d’une phrase reste à 13 px. Un bloc
  utilise 12/20 et les cellules d’un tableau 13/18. Le terminal conserve son réglage
  indépendant. Le facteur de taille de l’interface est le corps choisi divisé par 13.
- Les [préférences](../../crates/inser-ui/src/appearance.rs) acceptent de 12 à 17 px.
  Lors du chargement d’un fichier v2, le cran 14 redevient 13 et les quatre autres
  crans se décalent aussi d’un pixel. Les tailles valides des profils v1 restent
  inchangées. Le format v3 enregistre aussi la langue.
- Un profil sans langue explicite utilise l’anglais. Dans les deux modes, choisir
  **Settings → Appearance → Language → Français**, puis relancer l’application.
  La relance assure la même langue dans les menus natifs, les commandes et les
  tâches de fond. Les fichiers, les messages d’un agent et les sorties de commandes
  conservent leur texte. Les [libellés bilingues](../../crates/inser-core/src/i18n.rs)
  sont distincts des identifiants de protocole et de stockage.

## Contrôles dans l’application

Les fenêtres de test sur l’écran interne de 1 728 × 1 117 points occupent 75 % de
chaque dimension, soit 1 296 × 838 points ou 2 592 × 1 676 pixels de capture.
Ce choix ne modifie pas les dimensions d’une ouverture normale. Les profils de
test sont isolés.

| Parcours | Contrôle |
| --- | --- |
| [B09](../../e2e/1-basique/B09-anglais-par-defaut.yaml) | Anglais sur profil vierge, choix du français depuis Agents, vérification dans Editor, puis relance en français. |
| [M12](../../e2e/2-moyen/M12-fil-anglais-et-colonne.yaml) | Douze messages en attente en anglais, ouverture du panneau de contexte, repli et réouverture de la file, départ de deux messages et retour en pleine largeur. La saisie reste accessible. |
| [P03](../../e2e/5-pratiquement-impossible/P03-cinquante-messages-en-file.yaml) | Cinquante messages en attente en français, repli, réouverture et traitement complet. Les [tests de géométrie](../../crates/inser-agents-ui/src/thread/view/geometry_tests.rs) contrôlent aussi les limites entre la dernière réponse, la file et le champ de saisie avec un long brouillon. |
| [Largeurs du fil](../../crates/inser-agents-ui/src/thread/view/horizontal_tests.rs) | Sept cas, trois formes de message, trois tailles de texte et huit étapes de redimensionnement donnent 504 vérifications en mémoire. Les très longs messages ont une fenêtre de mesure plus haute pour contrôler toutes les lignes. Le flux reprend les dimensions d’une fenêtre ordinaire. |
| [Lecture pendant une réponse](../../crates/inser-agents-ui/src/thread/timeline/tests_scroll.rs) | La liste conserve le point de lecture lors des mises à jour et du repli en fin de tour. La recherche suspend le suivi automatique. Le bouton de retour en bas permet de le reprendre. |
| [Texte reçu par fragments](../../crates/inser-agents-ui/src/widgets/chat_markdown.rs) | Le fondu mot à mot masquait temporairement la fin d’une réponse. Le texte reçu est maintenant lisible immédiatement. Une description d’image trop longue reste dans une puce de 144 px au maximum, avec le texte complet au survol. |
| Kernel et Bash | Avec Kernel, les modes Plan, Auto et Full sont proposés. Avec Bash, les choix sont Plan, Auto et YOLO. Contrôle du daemon Kernel local et du daemon Bash distant avec un moteur de réponse de test. |

Les contrôles visuels portent sur macOS. Les polices de repli sur Windows et Linux
restent à vérifier sur ces systèmes. Les scénarios automatisés utilisent un moteur
simulé et des profils distincts des contrôles des deux daemons.

Pour rejouer les trois parcours sur un Mac équipé du pont de pilotage du projet,
suivre la [préparation des tests](../../e2e/README.md), puis lancer depuis la racine

```sh
bun e2e/run.ts lance --harness simulé --filtre '^(B09|M12|P03)-'
```

## Registre des preuves REA

Les identifiants désignent les relevés locaux. Les cinq enregistrements A à E ont
été exportés puis réimportés avec `workflow-rev`. Les sources des observations
sont les déclarations CSS et les constantes JavaScript des fichiers indiqués.
Les vues du graphe facilitent leur localisation. Le graphe couvre 3 202 fichiers
analysés sur 3 447 fichiers JavaScript repérés. Les déductions sur les styles
restent limitées aux ressources consultées.

| Repère | Ressource | Identifiant |
| --- | --- | --- |
| A | `workbench.glass.main.css` | `ev_79b9a04c08771f0b98a3a12643c8aebc76ac788d94970b3af15ac38d59872088` |
| B | `workbench.desktop.main.css` | `ev_eaebc5876ab610fea6609b5177e8727b2c994eaf37ab8403da2abc5f34234ec5` |
| C | `workbench.glass.main.js` | `ev_1e1499fc8ac99df6935cd81db641c6d6501c455290e804db55d7f286a4603fdf` |
| D | `workbench.desktop.main.js` | `ev_0ea77778186caee3c4a09805a8f310c3c3a640d29c49909cc337fcf70f6fabd9` |
| E | `workbench.anysphere-ui.js` | `ev_4d7712635afb921b42dac3604fe6705895f05dd3794b17495da0411fa688d07b` |
| F | Graphe de l’application | `ev_bee7979eea7549be21bd85d49262363b315e91c4957074355c8cefa4bb6c75e0` |
| G | Synthèse de l’analyse | `ev_f3683e5e348a5ce4cd8dc52ea74cba258e913447f8f57637b3e73ce90079720d` |
| H | Inspection native de la fenêtre | `ev_bfd04f4173ba61d60959036a81b6078b8f8b22c0da34c377ae76312dea32f2a0` |
