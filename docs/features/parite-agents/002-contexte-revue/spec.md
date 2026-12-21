# Du code au brouillon de revue

Lot 02 · Spécification proposée le 15 décembre 2026 · [Périmètre et priorités](../spec.md)

Préparer un retour précis depuis Editor, le terminal, une conversation ou un diff, puis le vérifier avant l’envoi.

[Étude](research.md) · [Plan](plan.md) · [Données](data-model.md) · [Contrats](contracts/references.md) · [Tâches](tasks.md) · [Recette](quickstart.md)

## Parcours et dépendances

| Histoire | Priorité | Prérequis fonctionnels |
|---|---|---|
| [US07 · Joindre du code et une sortie de terminal](spec.md#us07) | P0 | Aucun autre récit |
| [US08 · Citer une réponse, un fil ou une PR](spec.md#us08) | P0 | Aucun autre récit |
| [US09 · Choisir la base et la présentation du diff](spec.md#us09) | P0 | Aucun autre récit |
| [US10 · Envoyer un lot de remarques multi-lignes](spec.md#us10) | P0 | [US07](spec.md#us07) |

Les dépendances concernent la livraison. Chaque scénario peut être testé isolément avec les données de la [recette](quickstart.md). Les limites et choix proposés sont précisés dans l’[étude](research.md).

<a id="us07"></a>

## US07 · Joindre du code et une sortie de terminal · P0

En tant que développeuse dans Editor, je veux envoyer les lignes sélectionnées et l’erreur observée au fil choisi afin de reproduire un défaut sans copier tout le terminal.

**Pourquoi maintenant** — Le fichier entier noie les quelques lignes qui expliquent le problème.

**FR-007** — Depuis une sélection, « Ajouter au message » doit proposer le fil cible, montrer l’extrait exact, sa provenance, son poids et permettre de le modifier ou de le retirer avant l’envoi.

| Critère | Étant donné | Quand | Alors |
|---|---|---|---|
| AC-07.1 | le fichier non sauvegardé de A et un terminal de A contiennent les extraits utiles | je sélectionne les lignes 8 à 12 puis deux lignes de sortie | le brouillon de A reçoit deux pièces distinctes avec chemin relatif, plage, état non sauvegardé et commande si connue |
| AC-07.2 | un extrait est trop long ou contient une valeur marquée sensible | je l’ouvre avant envoi | le dépassement ou le masquage est explicite et je peux réduire la sélection sans inclure le reste de la sortie |
| AC-07.3 | je passe à B puis ferme Inser avant l’envoi | je rouvre A après modification du fichier | les deux extraits relus sont conservés dans A, le décalage est visible et l’actualisation reste volontaire |

**SC-007 · Test indépendant** — Deux extraits prévisualisés puis rouverts sont identiques au texte transmis. Zéro ligne hors sélection et zéro pièce dans le fil B.

**Repères** — [T3 Code · Fichiers et extraits du terminal](https://t3.codes/docs/composer) · [Synara · Sélection et ajout au chat](https://www.trysynara.com/docs/features/composer) · [Paradev · Sélection de texte](https://docs.paradev.com/diff-viewer).

[Découpage](tasks.md#us07) · [Contrat](contracts/references.md#us07) · [Recette](quickstart.md#us07)

<a id="us08"></a>

## US08 · Citer une réponse, un fil ou une PR · P0

En tant que relecteur, je veux référencer un passage vérifiable dans une autre conversation ou une PR afin que l’agent reçoive le bon extrait.

**Pourquoi maintenant** — Deux fils peuvent porter le même titre. Un titre seul ne transmet ni la décision ni sa provenance.

**FR-008** — Le sélecteur doit désambiguïser projet, fil, message ou PR, permettre la citation partielle et détailler ce qui part. Il doit préserver les raccourcis de la palette et les mentions existantes.

| Critère | Étant donné | Quand | Alors |
|---|---|---|---|
| AC-08.1 | deux fils homonymes existent dans deux projets | je cite trois mots du second et ajoute une PR par URL | chaque pièce s’ouvre sur la bonne source et seul le passage choisi ainsi que les informations de PR approuvées sont préparés |
| AC-08.2 | la source est interprojet, archivée ou devenue privée | je choisis la référence | un accord de transfert est demandé entre projets, une source inaccessible est bloquée et aucune lecture étendue implicite ne part |
| AC-08.3 | la PR change de tête ou le message disparaît | je rouvre le brouillon | la référence est signalée comme ancienne, je peux la remplacer ou la retirer et conserver le reste du texte |

**SC-008 · Test indépendant** — Trois pièces de types différents se rouvrent sur leurs sources exactes. Un retrait avant envoi exclut intégralement le contenu concerné.

**Repères** — [T3 Code · Mentions de fils et de pull requests](https://t3.codes/docs/composer) · [Synara · Mentions de chat et citations](https://www.trysynara.com/docs/features/composer) · [Paradev · Citation d’une réponse](https://docs.paradev.com/chat).

[Découpage](tasks.md#us08) · [Contrat](contracts/references.md#us08) · [Recette](quickstart.md#us08)

<a id="us09"></a>

## US09 · Choisir la base et la présentation du diff · P0

En tant que relectrice sur un changement long, je veux isoler le dernier tour, une branche ou un commit et comparer les deux versions afin de repérer une régression.

**Pourquoi maintenant** — Le diff cumulé ne suffit pas pour décider si le dernier correctif a résolu le problème.

**FR-009** — Le panneau doit nommer les deux révisions réelles, proposer session, dernier tour, modifications locales, branche et commit puis laisser basculer entre vue unifiée et côte à côte.

| Critère | Étant donné | Quand | Alors |
|---|---|---|---|
| AC-09.1 | une session comporte trois tours et une modification locale ultérieure | je passe du dernier tour à la branche de référence puis à un commit | chaque en-tête indique les bornes retenues, les modifications locales restent distinguables et les numéros correspondent à chaque côté |
| AC-09.2 | une révision manque ou le fichier est binaire, renommé ou tronqué | j’ouvre le détail | l’état est explicite, un renommage garde les deux chemins et une portion absente ne devient jamais un diff vide |
| AC-09.3 | je change la base pendant un chargement lent | la première réponse arrive en dernier et je change de vue | seule la dernière base demandée est affichée et la sélection reste sur la même ligne logique si elle existe |

**SC-009 · Test indépendant** — Sur quatre couples de révisions et un état local connus, les deux présentations retrouvent les mêmes lignes modifiées. Aucune réponse obsolète n’est affichée.

**Repères** — [T3 Code · Portées et vues du diff](https://t3.codes/docs/diffs) · [Synara · Comparaison depuis l’éditeur](https://www.trysynara.com/docs/features/workspace-editor) · [Paradev · Vue unifiée ou divisée](https://docs.paradev.com/diff-viewer).

[Découpage](tasks.md#us09) · [Contrat](contracts/references.md#us09) · [Recette](quickstart.md#us09)

<a id="us10"></a>

## US10 · Envoyer un lot de remarques multi-lignes · P0

En tant que relecteur de plusieurs fichiers, je veux annoter des plages et les gérer séparément afin d’envoyer une seule demande de correction cohérente.

**Pourquoi maintenant** — La note actuelle est intégrée au texte. Elle perd son ancrage dès que le fichier ou le diff bouge.

**FR-010** — Chaque note doit conserver dépôt, fichier, côté, plage, version, extrait et commentaire. Elle peut être modifiée, réordonnée ou supprimée seule dans le brouillon de la session.

| Critère | Étant donné | Quand | Alors |
|---|---|---|---|
| AC-10.1 | deux fichiers sont ouverts dans le diff de session | je note les lignes 8 à 12 ajoutées et 20 à 22 supprimées, puis j’ajoute une erreur de test | deux notes et un extrait distincts apparaissent dans l’ordre choisi, avec les bons côtés |
| AC-10.2 | une sélection traverse deux côtés ou contient un bloc omis | je tente de l’annoter | la note est refusée avec la possibilité de scinder la sélection ou de charger le bloc, les autres notes restent intactes |
| AC-10.3 | je retire la première note, relance Inser et le fichier restant a bougé | je revalide l’ancrage puis j’envoie une fois | la note retirée ne revient pas, l’autre exige un rattachement explicite et un seul message contient la note et l’erreur |

**SC-010 · Test indépendant** — Une recette sur deux fichiers et une relance produit exactement une note conservée et un extrait, dans un seul envoi à l’agent, sans publication GitHub.

**Repères** — [T3 Code · Commentaires collectés sur plusieurs fichiers](https://t3.codes/docs/diffs) · [Synara · Commentaires et citations](https://www.trysynara.com/docs/features/composer) · [Paradev · Plage et côté sélectionnés](https://docs.paradev.com/diff-viewer).

[Découpage](tasks.md#us10) · [Contrat](contracts/references.md#us10) · [Recette](quickstart.md#us10)
