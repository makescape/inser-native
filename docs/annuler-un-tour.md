# Revenir à un message

Le panneau dépend des méthodes et des capacités annoncées par l’hôte des sessions. Kernel propose le retour à un message avec un choix pour les fichiers. Sur une session Bash compatible, le retour modifie seulement la conversation. Les anciens hôtes gardent leurs propres possibilités de récupération.

## Avec `turnHistoryProtocol: 1`

Sous le dernier message, **Annuler ce message**. Au survol des autres, **Revenir ici**. Les deux ouvrent un panneau au-dessus du champ de saisie. Il lit d’abord l’état du fil et des fichiers (`harness_turn_history` avec `preview`), et rien ne change avant son bouton.

```
Annuler ce message / Revenir ici
        │  lecture : tours, fichiers, voies possibles
        ▼
┌─ panneau ───────────────────────────────────────────────┐
│ Dans cette session     un par un depuis le dernier      │
│ Dans une nouvelle      celle-ci ne change pas           │
│ Garder mes fichiers, ou les ramener à l’état d’avant    │
└──────────────┬──────────────────────────────────────────┘
               ▼  clé écrite dans le profil, puis envoi
   fait ────> texte dans le champ, « Rétablir le message N »
   refusé ──> rien n’a changé, une phrase et les fichiers
   perdu ───> reçu relu avec la même clé, la file attend
```

- **Annuler un message** le retire du fil. Si vous avez choisi de ramener les fichiers à l’état d’avant, Inser annule aussi les changements du message (*revert*). **Rétablir** remet le message dans le fil et, selon votre choix, rétablit les fichiers (*restore*). Le contrat utilise `files: "restore"` pour les deux opérations.
- **Trois lignes au plus sous le titre.** La conversation, les fichiers et la suite gardent chacun leur place. Si du texte dépasse, « Afficher les détails » déplie le contenu. Chaque message est nommé par son numéro, du plus ancien au plus récent, comme dans le fil.
- **Les fichiers.** « Garder » est choisi au départ, et `files` part toujours (`keep` ou `restore`). Si l’autre choix est pris, une phrase dit ce que devient chaque fichier. Au-delà de cinq, elle compte le reste et le survol les nomme. Un choix impossible est fermé, avec son motif et les chemins concernés.
- **Plus loin que le dernier message.** Les tours sont annulés un par un, une clé par tour, jusqu’au message choisi. Le premier refus arrête la suite : ce qui est annulé le reste, et se rétablit. La lecture ne connaît que les fichiers du dernier tour : le panneau dit donc seulement où l’on revient, et l’hôte vérifie chaque tour quand vient le sien.
- **Dans une nouvelle session** (`variantForkProtocol: 1`). Elle garde les messages d’avant celui choisi, s’ouvre avec le message choisi dans son brouillon, et part des fichiers actuels ou de ceux d’avant ce message. Les fichiers que Git ne suit pas restent dans la première session, sauf ceux cochés. Sans dépôt Git, sans commit, ou si le dépôt est apparu après le début de la session, cette voie est fermée et le dit.
- **Le fil de la nouvelle session** montre d’abord les messages gardés, sous « Messages gardés de “Titre” », puis « Suite de “Titre”, depuis le message 3 », puis la suite, comme T3 Code. Le harness ne recopie pas ces messages : Inser les lit dans la session d’origine, tels qu’ils étaient alors, et remonte jusqu’à huit origines. S’ils y ont été annulés depuis, si leur lecture échoue ou si cette session a été supprimée, le fil le dit. Un message repris se copie, se cherche et se cite, mais ne s’annule pas d’ici. Dans les deux fils, le titre de l’autre session l’ouvre, et le seul numéro affiché est celui du message choisi.
- **Le texte.** Celui du message choisi revient en tête du champ de saisie, sans effacer le brouillon. Un rétablissement ne retire que le texte introduit par Inser et encore intact. Un début de brouillon identique qui était là auparavant reste en place.
- **Les pièces jointes.** Avec `turnAttachmentsProtocol: 1`, Inser demande à l’hôte les pièces du message par session et numéro de tour avant de proposer le retour. L’hôte vérifie le contenu et l’emplacement qu’il a enregistrés au départ du tour. Une liste écrite dans le texte ne suffit jamais à ouvrir un fichier. Le panneau prévient si les pièces sont indisponibles, notamment sur un ancien journal. Il faut alors les joindre de nouveau. Les pièces déjà dans le brouillon restent à leur place après rétablissement. Seules celles qu’Inser a remises intactes en tête peuvent être retirées automatiquement. Une pièce retirée puis rejointe à la main reste dans le champ.
- **Les consignes données pendant une réponse** (« Guider ») n’ouvrent pas de tour. Le bouton n’apparaît que sous le message qui l’a ouvert, et elles partent avec lui. Le panneau les cite avant et après, et « Ajouter ces consignes au champ » les rend à la suite du message.
- **Le fil reste court.** Une annulation suivie de son rétablissement ne laisse rien, si les fichiers sont revenus eux aussi. Plusieurs annulations de suite font une ligne (« Messages 3 et 4 annulés »).
- **Plusieurs messages annulés** se rétablissent un par un, le plus ancien d’abord. Le panneau nomme le suivant.
- **Rétablir.** Possible tant qu’aucun nouveau message n’est parti, y compris après un redémarrage d’Inser entre deux rétablissements. Le fil relu indique la suite des annulations encore en attente. L’hôte confirme le prochain message disponible. Le brouillon garde le numéro de ce message, le profil et les consignes qui l’accompagnaient. Les consignes déjà ajoutées au champ ne sont pas proposées une deuxième fois.
- **La mémoire de l’agent.** Il repart d’un résumé des messages qui restent (`conversation: "recap"`). Le panneau le dit avant et après.

Réponse perdue, lien coupé ou Inser fermé : la demande est notée dans `inser.agents.rewind.<profil>` avant l’envoi, sans contenu de fichier. Inser relit le reçu sous la même clé, seul à la reconnexion ou par **Vérifier à nouveau**. Un effet que l’hôte a commencé sans le finir est terminé par le même appel, sous la même clé, que l’hôte n’applique qu’une fois. Tant que l’effet est inconnu, la file de la session attend. Après une coupure, les tours restants ne sont pas annulés seuls.

Code : `crates/inser-agents/src/store/history/rewind.rs` (déroulement), `rewind/words.rs` (phrases des refus), `crates/inser-agents-ui/src/thread/rows_view/rewind.rs` (boutons et panneau), `harness/turn_history.rs` (contrat), `thread/lineage.rs` et `store/lineage.rs` (messages gardés d’une autre session), `rows_view/lineage.rs` (séparateur), `thread/turn_edits.rs` (lignes regroupées). Le double `harness/mock/named.rs` joue les réponses perdues, coupées et refusées. Identifiants stables : `rewind-undo`, `rewind-to-<tour>`, `rewind-headline`, `rewind-here`, `rewind-apart`, `rewind-keep`, `rewind-restore`, `rewind-untracked-<i>`, `rewind-detail`, `rewind-confirm`, `rewind-redo`, `rewind-redo-files`, `rewind-guides`, `rewind-check`, `rewind-close`.

## Avec Bash et `conversationHistoryProtocol: 1`

Le moteur doit annoncer une reprise par résumé. La session elle-même doit avoir une révision.
Une session créée avec un hôte antérieur peut donc rester sans commande de retour.
Le panneau annonce que les fichiers restent en place. Il ne propose ni remise du dossier
à son état antérieur ni création d’une copie à partir du message.

La confirmation nomme le tour et la révision lus à l’ouverture du panneau.
Un changement du fil invalide ce choix, même si le dernier message a été annulé puis rétabli.
La clé de l’opération permet de relire le reçu après une coupure.
Le brouillon déjà présent reste dans le champ et le rétablissement retire seulement
le préfixe intact qu’Inser avait ajouté. Une nouvelle consigne admise met fin à la possibilité de rétablir.

Pour les nouvelles sessions Bash avec pièces jointes, le daemon doit également annoncer
`turnAttachmentsProtocol` 1. Inser indique alors à l’annulation et au rétablissement qu’il
sait retrouver les pièces. Un client ancien qui omet cet accord ne peut pas appliquer
l’opération à un tel tour. Un ancien message dépourvu des preuves d’origine ne peut pas
être rendu fiable en relisant les chemins écrits dans le texte.

Le moteur repart d’un résumé du fil conservé. Un mot retiré du fil peut encore
exister dans un fichier du projet. Pour tester la mémoire seule, le scénario D48 demande
au modèle de répondre sans utiliser d’outil et contrôle séparément le contenu du fichier.

### Repartir d’un message ou d’une réponse

Sur un fil Bash compatible, **Revenir ici** puis **Dans une nouvelle session**
place le texte du message choisi dans le nouveau brouillon. Son contexte s’arrête
à la réponse précédente. Par exemple, pour le message 10, vérifiez que le panneau
annonce le résumé jusqu’à la réponse 9 avant de choisir **Créer la conversation
dans ce dossier**. Cette possibilité dépend de l’existence d’une réponse précédente
et des preuves de l’hôte. Le brouillon de la source reste à sa place.

Sur un projet ouvert sur place avec Bash local, **Partir de cette réponse** propose
une conversation distincte. Le résumé inclut la réponse choisie. Le nouveau fil débute
sans message envoyé et le brouillon de l’original reste en place.

**Les deux fils partagent les mêmes fichiers.** Avant de confirmer, vérifiez que les
changements de l’un peuvent être visibles dans l’autre. Cette commande est indisponible
dans une copie liée, sans projet ou dans une conversation déjà issue de cette commande.

Inser exige `conversationForkProtocol` et `verifiedSessionFolderProtocol` à 1.
La création porte sur une révision et un tour précis. Si la réponse se perd,
Inser relit le reçu avec la clé déjà enregistrée. Le lien vers le fil d’origine apparaît
après vérification des deux créations et du dossier. Deux titres identiques ne suffisent
jamais pour choisir un fil.

## Retrouver une citation ou une remarque

Après annulation sur l’un ou l’autre hôte, Inser remet les citations et les remarques
dans le brouillon sous forme de cartes modifiables quand il retrouve la preuve locale
de leur envoi. Si une ancienne citation ne peut plus être vérifiée, le texte reste
à relire. Ajouter à la main une phrase qui ressemble à une citation ne crée pas de carte.

Au rétablissement du message, Inser retire uniquement les cartes et le préfixe de texte
qu’il avait remis et qui sont restés intacts. Une remarque dont vous avez modifié le
second paragraphe reste dans le brouillon, de même que les éléments déjà présents.
Les pièces et les remarques restent à vérifier avant un nouvel envoi.

## Réutiliser le texte sans modifier le fil

Quand Bash ne propose pas de retour certifié pour le moteur du fil, survolez
un de vos messages et choisissez **Réutiliser le texte**. Après relecture,
**Ajouter à mon brouillon** place le texte avant le brouillon actuel, séparé par
une ligne vide. Si ce préfixe est déjà présent, le bouton d’ajout est désactivé.
Masquer l’aperçu conserve le brouillon. Cette action locale laisse la conversation
et les fichiers en place. Elle n’envoie rien au moteur.

## Retrouver la dernière consigne sur un ancien hôte

La commande sous le dernier message indique le tour concerné. Sur les paquets Kernel 0.6.1 et 0.6.8, utiliser **Récupérer mon dernier message**. Relire le texte puis choisir **Ajouter à mon brouillon**. Le texte précède le brouillon en place. Cette opération locale laisse le fil, les fichiers et les effets externes inchangés. Pour conserver le texte récupéré après la fermeture de l’application, l’ajouter au brouillon.

### Quand l’annulation est disponible

Le client exige le protocole et la méthode annoncés, l’exclusivité pour le tour visé et la conservation des fichiers. Les deux paquets étudiés acceptent un identifiant de session seul et leur restauration peut toucher les fichiers. Ils ne donnent pas ces garanties. Aucun appel de modification d’historique n’est donc émis par Inser sur ces paquets.

Le double exclusif de recette permet **Annuler le tour** puis **Rétablir le tour**. Une nouvelle consigne rend la suite précédente caduque. Les départs attendent la relecture. Si la réponse se perd, comparer le fil relu avec le texte récupéré avant de confirmer l’état constaté. Si la relecture échoue, cliquer sur **Relire le fil**. Aucun renvoi automatique de l’annulation ou du rétablissement n’a lieu.

La recette automatisée vérifie trois tours, un brouillon non envoyé, l’ordre des messages, la stabilité des fichiers et les changements concurrents. Le double vérifie le contrat attendu de l’hôte. La récupération locale s’essaie également sur les deux paquets.
