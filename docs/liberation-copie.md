# Libérer la copie d’une session (US21)

[Spécification](features/parite-agents/004-environnements/spec.md#us21) · [Contrat](features/parite-agents/004-environnements/contracts/environnements.md#us21) · [Recette](features/parite-agents/004-environnements/quickstart.md#us21)

Trois décisions distinctes :

| Action | Effet | Copie |
|---|---|---|
| Archiver | Retire la session de la liste, ferme ses terminaux | Aucune copie touchée |
| Libérer la copie… | Aperçu, confirmation fraîche, puis `harness_worktree_release` | Seule la copie gérée de cette session, si l’hôte l’atteste |
| Supprimer… | `harness_delete` | Selon le harness. Jamais utilisé à la place d’une libération |

Le fil, ses reçus et le catalogue ne dépendent pas du dossier. Ils restent après une libération.

Sur le dossier du projet lui-même, le menu ne propose pas de libérer une copie. Le Kernel peut gérer une copie même si le projet était ouvert sur place. Sous Bash, la libération est réservée aux copies locales créées pour la session par un hôte compatible.

## Ce qu’une suppression laisse

`harness_delete` supprime la session et, d’ordinaire, sa copie. Une copie dont le contenu n’est nulle part ailleurs reste sur le disque, et la réponse la nomme : `keptCopy` sous le Kernel, `keptCopies` en plus sous Bash. La fenêtre « Copies restées sur le disque » dit alors où est chaque copie, pourquoi elle reste (`code`), et ouvre son dossier. Un clic à côté ne la ferme pas, car ces chemins ne sont dits qu’une fois.

Un harness qui annonce `keptCopiesProtocol: 1` (Bash) sait aussi les supprimer. Les copies des sous-agents (`discardCopies`) et le dossier de la session (`discardWorktree`), qui contient le travail de l’utilisateur, se confirment séparément. Sans l’annonce, aucun de ces champs ne part. Dans `/wt`, **Retrouver les copies conservées** relit la liste du projet auprès du même hôte local avec `harness_kept_copies`. Cette consultation ne donne aucun droit de retrait.

Code : `store/sessions/kept.rs`, `inser-agents-shell/src/kept_copies_dialog.rs`.

## Parcours sous Kernel

1. Le harness connecté annonce explicitement `harness_worktree_release_preview` et `harness_worktree_release`. Sinon l’entrée est grisée et explique pourquoi. Il annonce aussi, dans son statut, la garantie de libération (US54, `worktreeReleaseProtocol: 1`). Déclarer les deux méthodes ne suffit pas : un hôte ancien ignore les champs qu’il ne connaît pas et exécute quand même. Sans cette annonce, l’entrée reste active, mais rien n’est demandé à l’hôte, pas même l’aperçu. La fenêtre affiche « Le harness n’atteste pas qu’il revérifie cette copie, seul, au moment de la libérer. La copie est conservée. » puis « Rien n’a été supprimé. La copie reste telle quelle. »
2. Vérifications locales : session connue, copie gérée (jamais un dossier direct), aucun tour qui travaille, aucune décision en attente, aucune autre fenêtre d’Inser sur la session. Une session au repos n’a pas à être fermée d’abord : l’aperçu dit qu’elle sera fermée, et le bouton devient « Fermer la session et libérer la copie ».
   La copie qu’un projet déjà travaillé sur place a reçue du Kernel (`<projet>.worktrees/kernel-<tâche>`) est une copie gérée, même si `task.created` dit `inPlace: true`. Appliquer, publier et les travailleurs n’y sont pas offerts.
3. Aperçu en lecture seule : chemin, branche et révision, branche où le travail est publié (`published`), fichiers suivis modifiés, non suivis, ignorés par dossier avec leur taille (`ignoredGroups`), privés (`ignoredPrivate`), sous-modules, liens, objets non récupérables, points récupérables et leur sauvegarde, activités, partage, éléments conservés, garanties de l’hôte.
   La fenêtre montre d’abord le dossier, ce qui serait perdu (ou « Rien à perdre ») et une phrase : le fil reste, la copie sera recréée si la session est rouverte. Le reste est dans « Détails », replié. Si la copie est retenue, chaque raison passe en premier avec ses fichiers, cinq au plus, le reste compté. Un nom de `untracked` qui finit par `/` est un dépôt Git imbriqué, car le Kernel liste les fichiers un par un et git n’entre pas dans un autre dépôt : la fenêtre le dit à part.
4. Confirmation fraîche : même état de session, aperçu de moins de 2 minutes, aucun obstacle.
5. Fermeture des terminaux que la fenêtre tient dans la copie, attendue. « Conserver la copie » pendant cette étape empêche tout envoi. Puis, si la session est ouverte, `harness_close`, et attente de l’état fermé. Une fermeture refusée ou un tour reparti ne libère rien.
6. Nouvelle vérification, puis un seul appel `harness_worktree_release {taskId, previewToken, discardIgnored?}`. Une fois parti, il ne s’arrête plus : le bouton (et Échap) devient « Fermer », la libération continue et sa notification arrive fenêtre fermée.
7. Réponse `released` avec reçu du même chemin (`receipt`, `path`, `checkpoint`), ou `kept` avec motif. Toute autre issue rend l’effet incertain.
8. Après `released`, la fenêtre se ferme et une notification suffit : « Copie libérée. Elle sera recréée si tu rouvres la session. » (4 s à l’écran) Elle reste ouverte après un refus, une erreur ou une issue inconnue, et quand l’aperçu apprend que la copie était déjà libérée. Dans ce cas, « Fermer » (ou Échap) laisse le reçu et son avis intacts : une libération constatée n’est jamais réaffichée comme « copie conservée ».
9. Après une relance, le menu de la liste et celui du titre réservent la même ligne à la vérification de la copie. Si le reçu est confirmé, la ligne grisée « Copie libérée » remplace la commande. Consulter le fil ne recrée rien. Un nouveau message permet au Kernel de recréer la copie (`task.worktree_recreated`). Le reçu précédent cesse alors de s’appliquer et la commande redevient disponible.

## Après une libération et au redémarrage

Le fil et la fiche distinguent une copie volontairement libérée d’un dossier manquant. Le reçu entraîne la disparition des actions Finder et éditeur qui visaient la copie. Si le premier relevé d’une copie fermée indique un dossier manquant, Inser relit le reçu auprès du même Kernel. La réponse doit nommer la session et le chemin exacts, la session doit rester fermée et l’hôte doit confirmer la gestion de la copie. Sans reçu valide, le dossier manquant reste signalé.

Une lecture antérieure à la libération ne peut pas rétablir les actions de la fiche. Une fois la session relancée, la fiche retrouve les actions du dossier recréé. Cette vérification ne confirme aucune suppression et ne remplace jamais l’aperçu en cours dans le dialogue.

## Reprendre une copie locale sous Bash

Sur macOS, choisis **Utiliser une copie de session** avant le premier envoi. Le dossier naît au commit affiché. Les fichiers non commités restent dans le projet. Un worktree manuel ou celui d’un sous-agent suit son propre parcours.

L’hôte local doit annoncer les trois protocoles `managedWorktreeProtocol`, `worktreeReleaseProtocol` et `managedResumeProtocol` à 1, avec leurs méthodes. Inser vérifie la création de la session sur cette connexion, le dossier et le commit. **Vérifier la copie…** permet d’abord de comparer son contenu au commit de départ. Le moindre ajout, y compris un fichier ignoré, ou une modification, même de taille identique, empêche la libération. Bash ne propose pas de forcer le retrait. La confirmation vaut pour un seul aperçu et exige une copie toujours conforme.

Après la libération, Bash garde la révision du projet et réserve la place de cette copie dans Git. L’ouverture du fil, les menus et le redémarrage ne la recréent pas. **Fichiers**, la recherche et **Changements** indiquent que la copie a été libérée. Les résultats d’une lecture plus ancienne ne remplacent pas ce statut.

Pour reprendre, envoie un nouveau message depuis ce fil. Inser lie cet envoi au reçu de la dernière libération et à l’identité de la session. Si un autre dossier occupe cet emplacement, Bash le laisse intact. Vérifie le dossier toi-même. Le message retenu reste dans la file. Choisis **Modifier** pour le retrouver dans l’éditeur, relis-le, puis confirme l’envoi. La recréation au même commit précède le départ du tour et le panneau **Fichiers** se recharge.

En cas de réponse perdue, vérifie le fil avant de réessayer. Un accusé incomplet n’autorise pas un second départ. Le journal de Bash peut confirmer le tour déjà parti par la clé du message et le reçu de cette libération.

## Fichiers ignorés et fichiers privés sous Kernel

Les fichiers ignorés par git (`node_modules/`, `target/`) retiennent la copie : certains se refont, d’autres non. L’aperçu montre les cinq dossiers les plus lourds, puis le reste compté. La case « Supprimer aussi les fichiers ignorés » est décochée à chaque aperçu et ne vaut que pour lui. Cochée, elle envoie `discardIgnored: true`. L’hôte ne supprime que ce que cet aperçu montrait : un fichier ignoré apparu ou changé depuis conserve la copie.

Un fichier ignoré privé (`.env`, clé, `.ssh/`…) est nommé et retient toujours la copie, case cochée ou non. Inser ne propose pas de le supprimer.

Une copie que l’hôte n’a pas pu lire répond `{status: "retained", reason}` sans inventaire (`PreviewReply::Unread`). La fenêtre montre ce motif et n’offre rien. Un inventaire incomplet reste une réponse illisible.

## Réponse perdue ou illisible

L’état est marqué incertain. Le dossier et son reçu sont relus par un nouvel aperçu avant tout essai. Si l’aperçu rend `released`, la libération est constatée sans réémission. Si la relecture échoue, rien ne part. Après une relecture réussie, seule une nouvelle confirmation peut envoyer. Fermer la fenêtre efface l’état local, mais toute confirmation exige d’abord un aperçu, qui relit l’hôte.

Tant que l’issue n’a pas été relue, la fenêtre dit seulement ce qui est su (US54) : la demande est partie, sa réponse s’est perdue, inser ne sait pas si la copie est encore là. Elle n’affirme ni « conservée » ni « supprimée » : l’hôte a pu libérer la copie avant que sa réponse se perde. La liste s’intitule « Ce que sait inser », le bouton de fermeture devient « Fermer », et fermer n’affiche pas « Copie conservée ». Pour savoir, l’utilisateur regarde le dossier de la copie. Si l’hôte n’annonce plus la garantie, la relecture attend son retour : « Pour le savoir, regarde dans le dossier de la copie. Quand le harness annoncera de nouveau la garantie, « Relancer l’aperçu » relira le dossier et son reçu. » Sinon : « Pour le savoir, regarde dans le dossier de la copie, ou relance l’aperçu pour relire le dossier et son reçu. »

L’annonce `worktreeReleaseProtocol` ne compte que si c’est l’entier 1. Toute autre valeur (booléen, texte, `1.0`, nombre négatif, autre version, `null`, tableau, objet) vaut absence d’annonce et ne gêne pas la lecture du reste du statut. Les autres annonces du statut restent strictes.

Limites connues (US54) :

- L’annonce est celle de l’hôte : Inser ne peut pas vérifier qu’un hôte qui l’envoie tient réellement la garantie.
- La lecture de l’annonce n’accepte qu’un entier littéral, mais le transport lit d’abord chaque réponse du harness comme une valeur JSON générique. Avec la fonctionnalité `raw_value` de serde_json, l’objet `{"$serde_json::private::RawValue":"1"}` y devient l’entier 1 avant cette lecture, et passe donc pour une annonce. Aucun harness publié n’émet cet objet, et un hôte peut de toute façon envoyer 1.
- Après une demande de libération dont la réponse s’est perdue, si l’hôte n’annonce plus la garantie, la fenêtre dit que l’état de la copie est inconnu, mais l’infobulle de l’entrée de menu peut encore dire « La copie est conservée ».

## Contrat

Orcharness sert ce contrat depuis `worktreeReleaseProtocol: 1` (`rpc/src/worktree_release.rs`, `docs/agents/deletion.md` de son dépôt). Avant, la libération passe `taskId` seul. Elle n’atteste ni la version de l’aperçu confirmé ni un contrôle exclusif au moment de l’effet. Les Kernel publiés (0.6.1, 0.6.8) déclarent pourtant les deux méthodes et répondent `{status: ready|retained|released, checkpoint|reason}`, pas l’inventaire ci-dessous. Faute d’annonce, Inser ne les appelle pas, conserve la copie et affiche « Le harness n’atteste pas qu’il revérifie cette copie, seul, au moment de la libérer ».

Champs requis avant toute libération effective :

- Aperçu : `previewToken` (empreinte de l’état examiné), `expiresAtMs` (permis), `guarantees {exclusive, revalidated, keepsOnDrift}` (toutes vraies), `released {receipt, path}` après une libération déjà faite.
- Libération : paramètre `previewToken`. Sous verrou exclusif, l’hôte relit l’état, le compare au jeton et à l’échéance, puis conserve la copie au moindre écart (fichier suivi, non suivi ou ignoré apparu, activité, autre fenêtre, partage, sous-module, lien, objet non récupérable, tâche rouverte, permis périmé).
- Réponse : `{"outcome":"released","receipt","path"}` ou `{"outcome":"kept","reason","detail"?}` avec `reason` parmi `changed`, `busy`, `shared`, `not_managed`, `not_closed`, `expired`, `unrecoverable`.

Le double en mémoire `harness/release_double.rs` applique ces règles et simule aussi la réponse des Kernel publiés. La forme réelle de l’aperçu est lue par le test `release_l_apercu_du_kernel_se_lit_en_entier`.

## Relais avec US20

US21 ferme seulement les terminaux que la fenêtre tient (`AgentsStore::release_session`). Les préparations, nettoyages et processus de projet d’US20 doivent apparaître comme activités dans l’aperçu de l’hôte (`kind: preparation` ou `process`). Ils bloquent la libération tant qu’ils tournent. US21 ne les arrête jamais. Une activité inconnue bloque aussi.
