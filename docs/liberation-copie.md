# Libérer la copie d’une session (US21)

[Spécification](features/parite-agents/004-environnements/spec.md#us21) · [Contrat](features/parite-agents/004-environnements/contracts/environnements.md#us21) · [Recette](features/parite-agents/004-environnements/quickstart.md#us21)

Trois décisions distinctes :

| Action | Effet | Copie |
|---|---|---|
| Archiver | Retire la session de la liste, ferme ses terminaux | Aucune copie touchée |
| Libérer la copie… | Aperçu, confirmation fraîche, puis `harness_worktree_release` | Seule la copie gérée de cette session, si l’hôte l’atteste |
| Supprimer… | `harness_delete` | Selon le harness. Jamais utilisé à la place d’une libération |

Le fil, ses reçus et le catalogue ne dépendent pas du dossier. Ils restent après une libération.

## Parcours

1. Le harness connecté annonce explicitement `harness_worktree_release_preview` et `harness_worktree_release`. Sinon l’entrée est grisée et explique pourquoi. Il annonce aussi, dans son statut, la garantie de libération (US54, nom provisoire `worktreeReleaseProtocol: 1`). Déclarer les deux méthodes ne suffit pas : un hôte ancien ignore les champs qu’il ne connaît pas et exécute quand même. Sans cette annonce, l’entrée reste active, mais rien n’est demandé à l’hôte, pas même l’aperçu. La fenêtre affiche « Le harness n’atteste pas qu’il revérifie cette copie, seul, au moment de la libérer. La copie est conservée. » puis « Rien n’a été supprimé. La copie reste telle quelle. »
2. Vérifications locales : session connue et fermée, copie gérée (jamais un dossier direct), aucune décision en attente, aucune autre fenêtre d’Inser sur la session.
3. Aperçu en lecture seule : chemin, branche et révision, fichiers suivis modifiés, non suivis, ignorés (retirés avec la copie), sous-modules, liens, objets non récupérables, points récupérables et leur sauvegarde, activités, partage, éléments conservés, garanties de l’hôte.
4. Confirmation fraîche : même état de session, aperçu de moins de 2 minutes, aucun obstacle.
5. Fermeture des terminaux que la fenêtre tient dans la copie, attendue. « Conserver la copie » pendant cette étape empêche tout envoi.
6. Nouvelle vérification, puis un seul appel `harness_worktree_release {taskId, previewToken}`.
7. Réponse `released` avec reçu du même chemin, ou `kept` avec motif. Toute autre issue rend l’effet incertain.
8. Après `released`, « Fermer » (ou Échap) laisse le reçu et son avis intacts : une libération constatée n’est jamais réaffichée comme « copie conservée ».

## Réponse perdue ou illisible

L’état est marqué incertain. Le dossier et son reçu sont relus par un nouvel aperçu avant tout essai. Si l’aperçu rend `released`, la libération est constatée sans réémission. Si la relecture échoue, rien ne part. Après une relecture réussie, seule une nouvelle confirmation peut envoyer. Fermer la fenêtre efface l’état local, mais toute confirmation exige d’abord un aperçu, qui relit l’hôte.

Tant que l’issue n’a pas été relue, la fenêtre dit seulement ce qui est su (US54) : la demande est partie, sa réponse s’est perdue, inser ne sait pas si la copie est encore là. Elle n’affirme ni « conservée » ni « supprimée » : l’hôte a pu libérer la copie avant que sa réponse se perde. La liste s’intitule « Ce que sait inser », le bouton de fermeture devient « Fermer », et fermer n’affiche pas « Copie conservée ». Pour savoir, l’utilisateur regarde le dossier de la copie. Si l’hôte n’annonce plus la garantie, la relecture attend son retour : « Pour le savoir, regarde dans le dossier de la copie. Quand le harness annoncera de nouveau la garantie, « Relancer l’aperçu » relira le dossier et son reçu. » Sinon : « Pour le savoir, regarde dans le dossier de la copie, ou relance l’aperçu pour relire le dossier et son reçu. »

L’annonce `worktreeReleaseProtocol` ne compte que si c’est l’entier 1. Toute autre valeur (booléen, texte, `1.0`, nombre négatif, autre version, `null`, tableau, objet) vaut absence d’annonce et ne gêne pas la lecture du reste du statut. Les autres annonces du statut restent strictes.

Limites connues (US54) :

- L’annonce est celle de l’hôte : Inser ne peut pas vérifier qu’un hôte qui l’envoie tient réellement la garantie.
- La lecture de l’annonce n’accepte qu’un entier littéral, mais le transport lit d’abord chaque réponse du harness comme une valeur JSON générique. Avec la fonctionnalité `raw_value` de serde_json, l’objet `{"$serde_json::private::RawValue":"1"}` y devient l’entier 1 avant cette lecture, et passe donc pour une annonce. Aucun harness publié n’émet cet objet, et un hôte peut de toute façon envoyer 1.
- Après une demande de libération dont la réponse s’est perdue, si l’hôte n’annonce plus la garantie, la fenêtre dit que l’état de la copie est inconnu, mais l’infobulle de l’entrée de menu peut encore dire « La copie est conservée ».

## Contrat actuel et proposition

Le contrat Kernel actuel passe `taskId` seul. Il n’atteste ni la version de l’aperçu confirmé ni un contrôle exclusif au moment de l’effet. Les Kernel publiés (0.6.1, 0.6.8) déclarent pourtant les deux méthodes et répondent `{status: ready|retained|released, checkpoint|reason}`, pas l’inventaire ci-dessous. Faute d’annonce, Inser ne les appelle pas, conserve la copie et affiche « Le harness n’atteste pas qu’il revérifie cette copie, seul, au moment de la libérer ».

Champs proposés à l’hôte, tous requis avant toute libération effective :

- Aperçu : `previewToken` (empreinte de l’état examiné), `expiresAtMs` (permis), `guarantees {exclusive, revalidated, keepsOnDrift}` (toutes vraies), `released {receipt, path}` après une libération déjà faite.
- Libération : paramètre `previewToken`. Sous verrou exclusif, l’hôte relit l’état, le compare au jeton et à l’échéance, puis conserve la copie au moindre écart (fichier suivi, non suivi ou ignoré apparu, activité, autre fenêtre, partage, sous-module, lien, objet non récupérable, tâche rouverte, permis périmé).
- Réponse : `{"outcome":"released","receipt","path"}` ou `{"outcome":"kept","reason","detail"?}` avec `reason` parmi `changed`, `busy`, `shared`, `not_managed`, `not_closed`, `expired`, `unrecoverable`.

Ces champs restent à valider côté Kernel. Ils ne sont simulés que par le double en mémoire `harness/release_double.rs`, qui simule aussi la réponse des Kernel publiés. Quand l’annonce existera, le jeton, le reçu et la lecture de `{status, reason}` seront écrits avec le harness.

## Relais avec US20

US21 ferme seulement les terminaux que la fenêtre tient (`AgentsStore::release_session`). Les préparations, nettoyages et processus de projet d’US20 doivent apparaître comme activités dans l’aperçu de l’hôte (`kind: preparation` ou `process`). Ils bloquent la libération tant qu’ils tournent. US21 ne les arrête jamais. Une activité inconnue bloque aussi.
