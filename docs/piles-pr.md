# Piles de pull requests

Dans la fiche d’une session, choisis **Afficher la pile** sous la pull request liée. Inser ouvre une fenêtre au-dessus du fil. La branche de base apparaît en haut. Chaque ligne indique le numéro de la PR, sa branche source, sa cible et l’état des contrôles. Un repère identifie la PR liée à la session.

Si la première PR échoue, son état explique le blocage. Les autres indiquent le numéro de la PR attendue. Une relation incertaine figure à part et interrompt les opérations de la pile. L’action en bas de fenêtre propose uniquement l’étape disponible. L’aperçu indique les changements de commits et de fichiers et leurs conséquences avant toute confirmation.

Utilise Tab pour parcourir les commandes, puis Entrée ou Espace pour les activer. Échap ou le bouton de fermeture rend le clavier à la fiche. Fermer puis rouvrir la pile conserve la dernière lecture. Le blocage reste applicable à la fusion même quand la fenêtre est fermée.

## Règles

- **Parenté.** La relation déclarée par la forge est prioritaire : la base de la PR correspond à la branche source d’une autre PR du même dépôt. Pour une même branche, Inser retient d’abord la PR ouverte, puis la PR fusionnée, puis la PR fermée. Deux candidates au même rang rendent la relation ambiguë. Une parenté est déduite uniquement lorsque la révision de base enregistrée correspond à la tête d’une seule autre PR. Elle reste isolée et n’accorde aucune autorisation. Un fork homonyme ne devient jamais parent.
- **Propagation.** Une couche ouverte dont le parent est encore ouvert n’est jamais proposée à la fusion. La première cause bloquante d’un ancêtre, y compris une fermeture sans fusion, se propage à tous ses descendants.
- **Après un squash.** Le parent fusionné reste visible dans la chaîne. Si la couche cible encore la branche du parent, l’étape devient « mettre à jour la base ». Si la forge l’a reciblée d’elle-même, l’étape devient « relire sur la nouvelle base ». Cette revalidation est locale, sans effet distant, et elle est liée à la tête, à la base et au commit de squash. Lorsque la nouvelle base réintroduit des commits déjà intégrés, l’aperçu affiche la comparaison et le nombre de commits concernés, puis bloque le parcours. Inser ne propose aucune réécriture ni push forcé : la personne rebase hors d’Inser, puis demande un nouvel aperçu.
- **Une opération à la fois.** Chaque aperçu couvre une couche et une opération, avec une empreinte. La confirmation relit la pile. Elle refuse toute différence de tête, de base, de compte, de profil, de relations ou de comparaison, puis effectue une opération au maximum. Aucune étape suivante ne démarre automatiquement.
- **Reprise.** Une réponse perdue donne « à vérifier ». Jusqu’à une relecture explicite (**Relire la pile**), Inser bloque tout nouvel aperçu, toute confirmation et toute fusion de la pile. Les reçus et l’éventuelle issue à vérifier sont conservés dans le profil (`inser.pr_stack.<empreinte du profil>`). Un envoi coupé par une fermeture est marqué « à vérifier » à la réouverture. Si le journal est illisible ou a changé dans un autre processus, l’écriture est suspendue. Rouvre Inser après avoir vérifié le profil et l’état de la PR sur GitHub.
- **Relation modifiée pendant l’absence.** La relation est isolée et toutes les opérations attendent. **Accepter la nouvelle base de #n** est proposé uniquement pour une nouvelle relation déclarée. Une relation déduite, ambiguë ou cyclique doit être corrigée sur GitHub.

## Ce que GitHub garantit

En production, la lecture passe uniquement par `gh api --method GET --hostname github.com --include …`, contrôlé par `pr_link::read_only` (US11). Les verdicts proviennent de la lecture qualifiée des contrôles (US12, `pr_ci::read`). Inser borne ces lectures : 3 pages de 100 PR, 8 couches et 96 appels par lecture. Le compte est relu à la fin. La route de modification d’une PR ne permet de conditionner le changement de base ni par la tête ni par la base, et la création ne protège pas contre une course. Pour cette raison, le transport de production (`GhStackForge`) refuse toute écriture : l’aperçu reste exact, mais la confirmation affiche « fais-le sur GitHub ».

## Publication et fusion

Pour une nouvelle PR, Inser vérifie la destination parmi les PR ouvertes au moment de la publication. Si la destination est devenue une couche, ouvre la pile et vérifie l’aperçu de la PR enfant.

Avant de présenter un squash et avant de l’envoyer, Inser relit la pile. Une couche dépendante, un résultat à vérifier ou une relation incertaine empêchent la fusion. Une évolution de la tête, de la branche, du dépôt source ou de la cible entre deux lectures requiert d’actualiser la PR liée puis la pile.

## Démonstration

Le double en mémoire exige la compilation avec `automation`, `INSER_HARNESS=mock` et `INSER_MOCK_STACK=trois`. Ajoute `INSER_MOCK_FORGE=review` pour ouvrir la fiche avec la PR de démonstration. La PR liée est la troisième couche. Une branche `stack/d` est proposée comme enfant. Le double repart de son état initial à chaque processus.

`pr_stack::stack_fixture_views(now_ms)` rend sept états, dont une chaîne de quatorze couches, une boucle, une réécriture nécessaire et une réponse à vérifier.

## Recette isolée

```sh
cargo test --offline --locked -p inser-core -p inser-agents -p inser-agents-shell --lib -- us18 pr_stack
```

Le pilote GPUI `us18_pilote_gpui_pile_sur_double` (`crates/inser-agents-shell/src/session_panel/pr_stack/tests.rs`) ouvre une vraie `SessionPanelView` avec le harness simulé, lie `acme/app#3` et impose le double. Il ouvre la pile sur demande, ignore un clic périmé, simule la fusion de A et la réécriture de B, puis produit l’aperçu et une confirmation unique. Il vérifie ensuite la chaîne recalculée, C intacte et le verrou aval. Ces tests ne remplacent ni une capture de l’interface rendue ni une recette sur GitHub. Une action publique exige un dépôt jetable autorisé et un accord explicite.
