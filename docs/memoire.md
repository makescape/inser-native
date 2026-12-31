# Mémoire entre les sessions (US104)

Une note est un fait que tu as écrit ou accepté. Elle part avec tes prochaines sessions, sous Kernel et sous Bash, quel que soit le moteur. Aucun modèle n’en garde une sans ton accord sur son texte exact.

Orcharness garde les notes et les compose ([`docs/agents/memory.md`](https://github.com/makescape/orcharness/blob/main/docs/agents/memory.md)). Inser les montre et transmet tes décisions. Il n’en garde aucune copie.

## Éteindre

La mémoire est **allumée par défaut**, et vide : rien n’est retenu sans ton accord. Sans note, un message part comme tu l’as écrit et aucun fichier n’est créé. Un choix déjà fait est gardé : éteinte exprès, elle le reste après une mise à jour.

**Réglages › Mémoire › Donner les notes aux sessions** l’éteint pour Kernel et pour Bash. Orcharness ne lit ce choix qu’à son démarrage : la page propose de le redémarrer.

Éteinte, rien n’est donné ni ajouté. Les notes déjà gardées se lisent et s’oublient encore.

## Écrire et décider

- **Une note de projet** vaut pour le dépôt et tous ses worktrees. **Une note pour tous tes projets** vaut partout, même dans une session sans projet.
- **Taille** : une ligne, 1 024 octets au plus. 6 144 octets donnés par projet, 2 048 pour toi. Chaque note compte comme l’agent la lit : son texte, plus 16 octets pour son identifiant et ses guillemets. Au-delà, l’accord est refusé avec la taille ; rien n’est coupé. Une mémoire remplie avant ce calcul reste donnée en entier : seul l’ajout suivant est refusé.
- **Note proposée** : un agent peut demander de retenir un fait. Le fil montre son texte, la source externe lue avant, et trois gestes : Enregistrer, Modifier, Refuser. Le tour continue sans attendre. Sans réponse, la proposition s’efface après 14 jours.
- **Correction** : une proposition peut remplacer une note. Les deux textes sont montrés.
- **Péremption** : une note que tu n’as pas confirmée depuis 90 jours n’est plus donnée. Un clic la relance.

La **puce du contexte** dit quelles notes la session a reçues et à quel tour. Reçue ne veut pas dire utilisée. Avec un moteur qui ne mesure pas son contexte, elle n’apparaît que si une note existe, ou si la session en a reçu une.

## Quand une note est suspendue

| Cause | Ce qu’il faut faire |
|---|---|
| Le fichier a été modifié hors d’Orcharness | relire et confirmer chaque note |
| Un autre dossier occupe le chemin du projet | relire et confirmer, ou refuser |
| Le projet a été déplacé | « Reprendre ici… », choisir le nouveau dossier, puis confirmer |
| Le disque ne distingue pas deux dossiers | confirmer à chaque lancement |

Une session ouverte n’est jamais coupée. Si la mémoire ne répond pas, le message part et le fil dit « Mémoire non relue pour ce message ».

## Oublier

Le texte quitte la mémoire tout de suite, et les sessions ouvertes sont prévenues à leur prochain message. Inser nomme les sessions qui ont pu le garder. Ces sessions, le fournisseur du moteur et tes sauvegardes conservent ce qu’ils ont reçu. Une session Kernel supprimée n’est plus nommée.

## Sécurité

- Une note est donnée comme un fait, jamais comme un ordre. Ton message et les règles du projet l’emportent.
- Un secret reconnu fait refuser la note, à la saisie comme à la proposition. Le motif ne répète pas le texte. Un secret de forme banale peut passer : n’en écris pas.
- Sous Bash, Orcharness ne sait pas ce que la session a lu. Le fil le dit à chaque proposition.
- L’accord porte sur une version. Si le texte change entre-temps, rien n’est enregistré et la note est relue.

## Dans le code

| Fichier | Rôle |
|---|---|
| `inser-agents/src/harness/memory.rs` | contrat et appels `harness_memory*` |
| `inser-agents/src/store/memory.rs` | lecture, décisions, rejeu d’une saisie sans doublon |
| `inser-agents/src/settings/memory.rs` | textes, refus, notes reçues |
| `inser-agents-settings/src/pages/memory.rs` | la page |
| `inser-agents-ui/src/thread/rows_view/memory_note.rs` | la note proposée dans le fil |

Sous Bash, Orcharness demande les notes au Kernel par Inser : la demande passe telle quelle par `HarnessState::serve_mcp`.

## Essais

`D104-memoire` joue le parcours sur le harness simulé. La recette réelle est la fiche `ME-01`.
