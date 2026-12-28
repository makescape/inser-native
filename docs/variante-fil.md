# Modifier depuis un message choisi · variante du fil (US06)

[Spécification US06](features/parite-agents/001-pilotage/spec.md#us06) · [Contrat K+H](features/parite-agents/001-pilotage/contracts/pilotage.md#us06) · [Recette](features/parite-agents/001-pilotage/quickstart.md#us06)

Cette page décrit le parcours historique US06. Pour les hôtes actuels, consulter [Revenir à un message](annuler-un-tour.md). Le Kernel peut annoncer `turnHistoryProtocol: 1` et créer une variante dans une copie gérée. Bash peut proposer une conversation distincte dans le même dossier avec son propre protocole.

## Choisir le point de départ sur l’hôte actuel

Pour modifier votre dixième message en conservant la réponse au neuvième,
ouvrez **Revenir ici** au message 10 puis **Dans une nouvelle session**.
Relisez le résumé du panneau avant de confirmer.

| Choix | Contexte du nouveau fil | Fichiers |
|---|---|---|
| Kernel, depuis votre message | Messages précédents. Le message choisi va dans le brouillon. | Copie gérée, avec les fichiers actuels ou ceux du point proposé. |
| Bash, depuis votre message | Résumé jusqu’à la réponse précédente. Le message choisi va dans le brouillon. | Dossier partagé avec le fil d’origine. |
| Bash, **Partir de cette réponse** | Résumé qui inclut la réponse choisie. | Dossier partagé avec le fil d’origine. |

Sous Bash, le choix dépend du moteur, de la révision du fil et de la vérification
du dossier. Avec **Réutiliser le texte**, seul votre brouillon actuel change.
Cette action locale ne crée aucun fil.

## Parcours historique US06

1. Sous chaque message de l’utilisateur, dans la rangée de l’heure et de la copie, « Modifier depuis ici » (*Edit from here*) ouvre une comparaison. Rien n’est copié à ce stade.
2. La comparaison montre la frontière juste avant le message (la base pour le premier), les messages laissés hors de la variante, les effets externes déjà produits (jamais annulés), le choix des fichiers et les écarts avec les fichiers courants.
   - « Conserver mes fichiers » (*Keep my files*) : copie des fichiers courants, avec les fichiers non suivis cochés.
   - « Repartir des fichiers de ce point » (*Start from this point’s files*) : fichiers du point juste avant le message. Indisponible, avec son motif, si le point manque.
3. « Créer la variante » (*Create the variant*) agit seulement sur la comparaison affichée. Un changement de choix, une autre fenêtre, un fil ou des fichiers modifiés périment la confirmation.
4. Le reçu est écrit avant tout effet. Ensuite viennent la copie isolée, la relecture, puis la vérification séparée du préfixe du fil et du contenu. Le résultat est un brouillon au texte du message, qui n’est jamais envoyé. La source, son brouillon et ses fichiers ne changent pas.
5. Une variante incomplète reste non démarrée et identifiable : point manquant, copie partielle, réponse perdue, interruption ou stockage insuffisant. Elle propose « Reprendre la copie », qui relit la même variante sans jamais en créer une seconde, et « Garder le brouillon seul », qui place le texte à côté du brouillon de la source.
6. Une variante prête ouvre seulement son brouillon. Son texte est placé dans le premier brouillon de nouvelle session libre (ni rempli, ni en démarrage), puis ce volet s’ouvre avec le projet de la source (`AgentsStore::open_draft`). Rien n’est démarré ni envoyé, et aucun brouillon existant n’est remplacé.
   - Sans emplacement libre, une notification le dit une fois. Rien n’est ouvert et le texte reste dans le panneau de la variante.
   - Le volet s’ouvre une seule fois. Une notification identique, « Masquer » (`dismiss_variant`) ou une relecture des reçus ne le rouvrent jamais.
   - Le volet s’ouvre seulement si la vue a vu la source passer en copie, puis la variante devenir prête, à la même époque du lien et pour le même profil. Une copie commencée avant une reconnexion (vue remontée) ou avant un changement de profil se termine donc sans rien ouvrir.

## Garanties et limites

- La seule présence de `harness_fork_task` ne prouve ni le préfixe du fil ni le sort des fichiers non suivis. Sans contrat suffisant, le parcours historique propose la récupération locale du texte sans modifier le fil.
- Le parcours complet se qualifie sur un double strict en mémoire (`review/variant/double.rs`). Il n’est servi que si le client est le harness simulé, jamais un hôte réel. Il faut en plus soit une installation par un test (build de débogage), soit `INSER_MOCK_VARIANT=us06`.
- Le reçu par profil (`inser.agents.variants.<profil>`) ne contient que des empreintes, des chemins et le texte du message, aucun contenu de fichier. Les variantes sont isolées par profil et par session source. Toute confirmation porte le jeton de l’aperçu.
- Pendant une copie, les éditions du sommet (US05) et une nouvelle variante attendent.
- À chaque connexion, les reçus du profil sont relus (`AgentsStore::restore_variants`, appelé par `reconcile_turn_edits`). Une variante interrompue réapparaît non démarrée dès l’ouverture du fil, sans relance ni appel. Ils sont aussi relus avant chaque comparaison et chaque reprise.

## Recette native sur le double

Lancer l’application avec le harness simulé et `INSER_MOCK_VARIANT=us06`. Créer une session et envoyer quatre messages. Au premier usage, le double prend les messages de la session et pose `src/filtre.rs` dans deux états (A après le tour 1, B ensuite) ainsi que `notes-locales.txt`, un fichier non suivi.

Chaque commande est un bouton nommé, atteignable avec Tab et activable au clavier. Les choix sont annoncés comme boutons radio et cases à cocher. Les éléments ont des identifiants stables : `variant-edit-<tour>`, `variant-headline`, `variant-boundary`, `variant-affected-<i>`, `variant-external-<i>`, `variant-choice-keep`, `variant-choice-point`, `variant-untracked-<i>`, `variant-diffs-<i>`, `variant-text`, `variant-detail`, `variant-confirm`, `variant-draft-only`, `variant-cancel`, `variant-resume`, `variant-dismiss`.

La fixture rendable `crates/inser-agents-ui/src/thread/rows_view/variant/tests.rs::rendered` reproduit ce fil, avec ou sans double.

L’ouverture du brouillon se vérifie dans la vraie vue du mode Agents : `crates/inser-agents-shell/src/session_panes/variant_tests.rs::open` (harness simulé avec ses sessions de démonstration et double strict). Après « Créer la variante », le volet actif devient un brouillon de nouvelle session (`quick-start-mode`) qui contient le texte du message.

### Périmètre du parcours historique

Le brouillon de l’ancien parcours US06 est celui d’une nouvelle session dans le projet de la source. Pour choisir une copie vérifiée par Kernel ou une conversation Bash avec un dossier partagé, suivre [Revenir à un message](annuler-un-tour.md). Les garanties diffèrent selon l’hôte.
