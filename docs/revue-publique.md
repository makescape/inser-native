# Revue publique GitHub · US16

[Spécification](features/parite-agents/003-github/spec.md#us16) · [Contrat](features/parite-agents/003-github/contracts/github.md#us16) · [Recette](features/parite-agents/003-github/quickstart.md#us16)

Une note destinée à l’agent ne devient jamais une prise de position publique. La revue publique a son propre brouillon, son propre aperçu, son propre accord et ses propres intentions.

## Parcours

1. La fiche lit les discussions de la PR liée (US13) sur la révision courante.
2. Sous ces discussions, la fiche étroite montre **une seule entrée**, « Préparer une revue… » (avec le nombre de notes en attente), et le dernier état d’une action publique de la PR. Aucun formulaire dans la fiche.
3. L’entrée ouvre une **surface centrée** sur la fenêtre, comme la correction d’US14. Étape **Préparer une revue** :
   - les états des actions précédentes (« Publié », « À vérifier », « Bloqué »…) avec « Revérifier », « Non publiée » quand le journal le permet, et le lien GitHub ;
   - trois verdicts en sélecteur (Commenter, Approuver, Demander des changements) ;
   - le message de la revue ;
   - les notes pour GitHub, cochées une à une, chacune avec son emplacement (fichier, ligne, côté), son texte, son retrait et son motif si elle est bloquée ;
   - les fils de la PR : « Ajouter une note », « Répondre… » (le champ de réponse s’ouvre sous le fil), « Résoudre… » ou « Rouvrir… » ;
   - au pied, la destination publique (« Visible sur GitHub par tous ceux qui ont accès à acme/app, sous le compte synth-user. ») et « Continuer (n) ».
4. « Continuer » fige l’aperçu. Étape **Confirmer** : la destination complète (compte, PR, révision, base), le contenu exact, la limite de GitHub (`publish_limits`), puis « Abandonner » et l’action qui nomme GitHub (« Publier sur GitHub », « Publier la réponse », « Résoudre sur GitHub », « Rouvrir sur GitHub »). Le pied rappelle que rien ne part vers l’agent.
5. « Publier » donne l’accord sur **cet avis-là** : l’empreinte de l’action rendue et la version de la limite montrée sont prises au rendu (`Shown`). Le bureau du profil ne donne l’accord (`Consent::grant`) que si l’aperçu en attente a exactement cette empreinte, a moins de 15 minutes, et vise le même profil et la même session. Seule `execute_consented` publie, une fois.
6. Répondre, résoudre et rouvrir ont chacun leur aperçu, leur confirmation et leur intention. La confirmation nomme d’abord le fil visé : « Discussion · fichier:ligne · auteur · “extrait du commentaire d’origine” » (80 caractères au plus, sur une ligne), avec l’identifiant du commentaire en secours (« comment 701 » · « commentaire 701 ») s’il n’y a pas d’extrait. Un fil absent de la lecture reste nommé par son identifiant.

### Fil disparu ou devenu incompatible

Le même contrôle pur (`thread_state`, `thread_check` dans `public.rs`) sert à l’affichage et au clic. Le fil doit :

- être dans la lecture courante, sur la révision, le compte et la base de l’action ;
- être confirmé par la dernière lecture (un fil repris d’une lecture incomplète ne l’est pas) ;
- pour une résolution, être ouvert ; pour une réouverture, être résolu ; pour une réponse, avoir encore le commentaire d’origine de l’aperçu.

Sinon, la confirmation montre le motif (`agents-sp-pub-unavailable`) et l’action ne répond plus. **Au clic**, l’état du fil est relu dans la lecture courante, pas dans celle du rendu : si un autre lecteur a résolu, rouvert ou supprimé le fil entre l’affichage et le clic, rien ne part, aucune intention n’est créée, la confirmation reste avec « Rien n’est parti · motif ». Un clic sur « Résoudre… », « Rouvrir… » ou « Continuer avec cette réponse » fait le même contrôle avant de créer l’aperçu. Pendant l’envoi, aucun refus n’est affiché : la lecture peut déjà montrer l’effet de l’action même.

## Séparations

- Le brouillon public (`inser_agents::review::pr_review::Desk`) ne lit ni n’écrit `compose::drafts`, les extraits collés ou la correction d’US14. Ses clés désignent une PR et un compte.
- **Un bureau par profil** (`PublicReviews` → `ProfileDesk`) : brouillons, aperçus et intentions d’un profil ne sont jamais vus d’un autre. Deux fenêtres du même profil partagent le bureau.
- **Champs de saisie par fiche** : chaque fiche (fenêtre et session) a ses propres champs, oubliés quand le profil, la PR ou le compte changent. Aucun global d’éditeurs. Une saisie en cours n’est jamais écrasée par une autre fenêtre.
- Chaque note publique est une entrée distincte. Une réponse à un fil est séparée du corps et des notes.

## Profil, accord et journal

- **Profil fiable** (`trusted_profile`) : harness connecté et prêt ; avec un vrai harness, son dossier de données doit être annoncé. Sinon l’entrée est inerte et le motif s’affiche : aucune écriture.
- **Journal durable** : le `Journal` d’I40-A02, dans `<données locales>/public-review/<profil>/public-review-journal`, ouvert en arrière-plan à la première lecture de la PR. Il ne contient que les actions publiques confirmées, jamais le brouillon ni une note privée. Sans dossier absolu ou s’il n’est pas fiable : publication refusée, avec le motif.
- **Une action à la fois** : un double clic ou une seconde fenêtre ne lance qu’un envoi (`LaneRefusal::Launched`), et le core verrouille la PR et le compte entre processus.
- **Réponse tardive** : le résultat revient au bureau du profil qui l’a lancé, par l’identifiant de l’intention. Un refus avant tout effet (`Busy`, `Unresolved`, `AlreadySent`) ne bloque pas la PR ; le journal est alors relu.

## Vérifications avant chaque effet

Le module `inser_core::session_panel::pr_review` relit les éléments suivants :

- Le compte, au début et à la fin de la relecture. Il doit être celui de l’aperçu.
- La PR : même dépôt et même numéro, ouverte, même base, même tête. Une tête différente impose de relire les ancrages.
- L’auteur de la PR. Il ne peut ni approuver ni demander des changements.
- Les droits du compte sur le dépôt. Approuver ou demander des changements exige un droit d’écriture. Des droits illisibles bloquent l’action.
- Pour chaque note, les lignes commentables du diff de la tête relue, par côté et par plage. Une ligne obsolète bloque sa note, qui reste éditable, et le motif s’affiche.
- Pour un fil : son identifiant exact, sa PR, son premier commentaire, son état, et `viewerCanReply`, `viewerCanResolve` ou `viewerCanUnresolve`.
- La session et le profil qui ont préparé l’intention.

Côté fiche, avant même l’accord : la PR, le compte, la révision et la base de l’aperçu doivent être ceux relus maintenant ; sinon l’aperçu est retiré. Une liaison retirée, un autre compte ou une autre tête referment la surface avec le motif.

## Résultat et reprise

- Après l’envoi, une lecture de contrôle retrouve l’effet. Elle écarte ce qui existait avant l’envoi et ce qu’une autre intention a déjà revendiqué. Seule une égalité exacte rapproche un contenu.
- Si l’accusé est perdu et l’effet retrouvé, l’action est confirmée une seule fois.
- Une publication partielle est rapprochée note par note. Les notes manquantes restent locales et ne sont jamais renvoyées automatiquement.
- Si l’effet ne peut pas être déterminé, l’action est « À vérifier », avec le lien de la forge. **Au retour sur la PR**, chaque action incertaine est relue une fois d’office, sans mutation. « Revérifier » relit sans rien envoyer. « Non publiée » n’est proposé qu’après deux relectures sans trace, comptées par le journal (`Journal::release_unverified`) : le brouillon est gardé et un nouvel aperçu devient possible.
- Un refus de la forge est confirmé par la lecture de contrôle et le brouillon reste éditable. Aucun commentaire public n’est supprimé pour simuler un retour arrière.
- Le résultat ne retire du brouillon que les notes publiées dans la version envoyée. Une édition faite pendant l’envoi est gardée.

## Commandes permises

Seules ces commandes passent (`pr_review::allowed`), quel que soit le lanceur :

- Lectures `gh api --method GET --hostname github.com --include` de `user`, du dépôt, de la PR, de ses fichiers, de ses revues et des commentaires d’une revue, avec des pages bornées.
- La requête de fil constante `THREAD_QUERY`.
- `POST` d’une revue (`commit_id`, `event`, `body`, `comments`) ou d’une réponse (`body`), avec un corps JSON validé sur l’entrée standard.
- Les mutations constantes `resolveReviewThread` et `unresolveReviewThread` sur un identifiant de fil validé.

## Transport

Le transport d’un profil est choisi à l’ouverture de son bureau (`default_port`) :

- **Harness simulé** (`INSER_HARNESS=mock`, ou sans cœur) : la recette si elle est permise, sinon aucune écriture (« harness simulé : la publication sur GitHub est coupée »). Le vrai transport n’est jamais choisi, et aucun journal n’est ouvert sans transport qui écrit.
- **Recette** : feature `automation`, `INSER_HARNESS=mock` et `INSER_MOCK_PUBLIC_REVIEW` réglée à `recette` (autre compte autorisé) ou `recette-auteur` (le compte est l’auteur). La première revue et la première résolution perdent leur accusé.
- **Machine** : `PublicForge::production()`. `execute` y refuse toujours ; seule `execute_consented` publie, avec l’accord exact et le journal du profil. Conditions d’I40-A02, sans assouplissement.
- L’ancien parcours D33 avec `INSER_MOCK_FORGE=review` ne change pas.

## Affichage dans la fiche

La fiche ouvre la revue publique dans une fenêtre au-dessus du fil. Le clic extérieur et Échap reviennent à l’étape précédente. Le formulaire de correction privée reste indépendant. Si la session ou le profil change, l’aperçu perd sa validité.

API (`pub(in crate::session_panel)`, dans `pr_discussions/public.rs` et `public/surface.rs`) :

| Fonction | Rôle |
|---|---|
| `public_review_surface(window, cx) -> Option<AnyElement>` | Crée ou met à jour les champs, prend le clavier à l’ouverture (focus piégé), le rend à la fermeture, dessine la surface (`deferred`, priorité 2). |
| `public_review_open() -> bool` | La surface a été dessinée au dernier rendu. |
| `public_review_holds_focus(window, cx) -> bool` | Le clavier est dans la surface. |
| `close_public_review(cx) -> bool` | Échap : la confirmation revient à la préparation, la préparation se referme. Vrai : absorbé. |
| `open_public_review(key, cx)` | Ouvre la surface d’une PR (appelée par l’entrée de la fiche). |

Clavier : la surface pose `key_context("AgentsOverlay")`, capte Échap, et arrête toute autre touche hors des champs de saisie. Aucun raccourci global n’est ajouté ni modifié. Le clic dehors est absorbé (retour d’une étape ou fermeture, sans rien perdre).

## Noms accessibles du parcours

| Identifiant | Rôle | Nom (EN · FR) |
|---|---|---|
| `agents-sp-<groupe>-pub-open` | Bouton | Prepare a review… · Préparer une revue… |
| `agents-sp-<groupe>-pub-status-<intention>` | Statut | état de la dernière action |
| `agents-sp-pub-surface` | Dialogue modal | Prepare a review · Préparer une revue ; Confirm the public review · Confirmer la revue publique ; Confirm the public reply · Confirmer la réponse publique ; Confirm the resolution · Confirmer la résolution ; Confirm the reopening · Confirmer la réouverture |
| `agents-sp-pub-title`, `agents-sp-pub-pr` | Titre, libellé | titre de l’étape ; PR et révision courte |
| `agents-sp-pub-verdicts` | Groupe radio | Verdict |
| `agents-sp-pub-verdict-comment`, `-approve`, `-request-changes` | Radio | Comment · Commenter ; Approve · Approuver ; Request changes · Demander des changements (description : effet du verdict) |
| `agents-sp-pub-field-body` | Zone de texte | Review message · Message de la revue |
| `agents-sp-pub-note-<id>` | Case à cocher | Included in the review · Incluse dans la revue / Left out of the review · Hors de la revue, puis l’emplacement |
| `agents-sp-pub-field-note:<id>`, `agents-sp-pub-note-remove-<id>` | Zone de texte, bouton | Note for GitHub · Note pour GitHub ; Remove this note · Retirer cette note |
| `agents-sp-pub-thread-<fil>` | Groupe | emplacement et état du fil |
| `agents-sp-pub-addnote-<fil>`, `-reply-<fil>`, `-resolve-<fil>`, `-reopen-<fil>` | Boutons | Add a note · Ajouter une note ; Reply… · Répondre… ; Resolve… · Résoudre… ; Reopen… · Rouvrir… |
| `agents-sp-pub-field-reply:<fil>`, `agents-sp-pub-reply-continue-<fil>` | Zone de texte, bouton | Public reply · Réponse publique ; Continue with this reply · Continuer avec cette réponse |
| `agents-sp-pub-outcome-text-<intention>` | Statut | état et motif |
| `agents-sp-pub-recheck-<intention>`, `-release-<intention>` | Boutons | Check again · Revérifier ; Not published · Non publiée |
| `agents-sp-pub-destination` | Libellé | Visible on GitHub to everyone with access to … · Visible sur GitHub par tous ceux qui ont accès à … |
| `agents-sp-pub-continue` | Bouton | Continue · Continuer (nombre de notes retenues) |
| `agents-sp-pub-confirm-destination`, `agents-sp-pub-content`, `agents-sp-pub-limits` | Libellés | destination complète ; contenu exact ; limite de GitHub |
| `agents-sp-pub-line` n° 0 (réponse, résolution, réouverture) | Libellé | Discussion · src/App.tsx:6 · synth-reviewer · “…” · Discussion · src/App.tsx:6 · synth-reviewer · « … » ; sans extrait : comment 701 · commentaire 701 ; fil absent : Discussion PRRT_… · not in the last read · absente de la dernière lecture |
| `agents-sp-pub-unavailable` | Statut | motif : This discussion is already resolved · Cette discussion est déjà résolue ; already open · déjà ouverte ; This discussion no longer exists · Cette discussion n’existe plus ; The original comment of this discussion is no longer available · Le commentaire d’origine de cette discussion n’est plus disponible ; not confirmed by the last read · pas confirmée par la dernière lecture |
| `agents-sp-pub-message` | Statut | au clic refusé : Nothing sent · motif · Rien n’est parti · motif |
| `agents-sp-pub-foot` | Libellé | Sent once to GitHub as … Nothing goes to the agent. · Envoyé une fois à GitHub sous le compte … Rien ne part vers l’agent. |
| `agents-sp-pub-cancel`, `agents-sp-pub-publish` | Boutons | Abandon · Abandonner ; Publish on GitHub · Publier sur GitHub (ou l’action du fil) ; Publishing… · Publication… pendant l’envoi |
| `agents-sp-pub-back`, `agents-sp-pub-close` | Outils | Back to the preparation (Esc) · Revenir à la préparation (Échap) ; Close (Esc) · Fermer (Échap) |

## Recette sur doubles (coordinateur)

La recette utilise un profil temporaire neuf, sans réseau ni compte réel.

```sh
INSER_DATA_DIR=<dossier temporaire neuf> INSER_HARNESS=mock INSER_MOCK_FORGE=review \
INSER_MOCK_PUBLIC_REVIEW=recette cargo run -p inser-app --features automation
```

1. Ouvrir la fiche de la session liée à acme/app#12 et lire les discussions. La fiche montre seulement « Préparer une revue… ».
2. Écrire une note privée dans le compositeur du fil, sans l’envoyer.
3. « Préparer une revue… » : la surface s’ouvre au centre, le clavier y est. Ajouter deux notes depuis le fil ouvert, les rédiger, choisir « Demander des changements », rédiger le message.
4. « Continuer » : vérifier la destination, le contenu exact et la limite. « Publier sur GitHub », puis cliquer deux fois de suite : un seul envoi. L’accusé est perdu : « À vérifier », puis la relecture confirme la revue une seule fois. La note privée reste dans le compositeur.
5. « Résoudre… » sur le fil ouvert, puis confirmer. L’accusé est perdu, la relecture confirme la résolution et les autres fils sont inchangés.
6. Fermer et relancer Inser sur le même dossier : au retour sur la PR, les actions sont relues, chacune apparaît une seule fois.
7. Relancer avec `INSER_MOCK_PUBLIC_REVIEW=recette-auteur`. « Approuver » est bloqué avec le motif, le commentaire reste éditable.
8. Sans `INSER_MOCK_PUBLIC_REVIEW` : la confirmation affiche « Publication indisponible : harness simulé… » et rien ne part.
9. Fil résolu entre l’affichage et le clic : ouvrir la confirmation de « Résoudre… » sur le fil ouvert, résoudre ce fil ailleurs (forge factice), actualiser la fiche, puis cliquer « Résoudre sur GitHub » : « Rien n’est parti · Cette discussion est déjà résolue », aucune lecture ni mutation de plus dans `recette_counts()`. Même essai avec un fil disparu (« Cette discussion n’existe plus », le fil reste nommé par son identifiant).
10. Refaire en français et au clavier seul : Tab dans la surface (verdicts, message, notes, fils, Continuer), Échap (retour puis fermeture), clic dehors ; fenêtre étroite (la surface garde 16 px de marge) ; thèmes clair et sombre.

`pr_review::recette_counts()` donne les lectures et les mutations reçues par la forge factice, sans aucun texte. Le journal se lit dans `<INSER_DATA_DIR>/local/public-review/kernel/public-review-journal/entries`.

## Ce qui reste à éprouver

- Captures de la surface (EN et FR, clair et sombre, fenêtre étroite et large), après le raccord : rien n’a été dessiné à l’écran ici, seules des sessions GPUI de test l’ont rendue.
- Lecteur d’écran : annonce du dialogue modal, des radios et des cases à cocher.
- Recette complète ci-dessus sur l’application, avec la forge factice du core (`INSER_MOCK_PUBLIC_REVIEW`).
- `execute_consented` et `recheck_consented` à travers le shell : les tests du shell et d’agents passent par un transport doublé en mémoire ; le journal, lui, est réel (dossier temporaire). Le chemin core est couvert par les tests d’I40-A02.
- Scénario E2E `D33-revue-github` étendu à US16 (réservé au coordinateur).

## Limites

- GitHub ne garantit ni que la tête consentie est encore celle de la PR au moment de l’effet, ni un effet unique quand la réponse se perd : la limite est montrée avant l’accord, l’unicité est garantie côté client (journal, verrou), pas côté forge.
- Le brouillon public reste en mémoire pour la durée du processus ; seul le journal des actions confirmées est durable.
- La relecture d’office au retour sur la PR lit GitHub une fois par action incertaine et par lancement.
- La page de fichiers est bornée à 3 000 fichiers. Au-delà, ou pour un fichier sans patch, les notes sont bloquées.
- Le dossier du profil est créé par `inser-agents` (`DirBuilder`, 0700) avant `Journal::open`, qui exige un dossier existant.
