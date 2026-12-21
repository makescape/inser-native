# Retrouver son travail et connecter ses outils

Lot 06 · Spécification proposée le 15 décembre 2026 · [Périmètre et priorités](../spec.md)

Reprendre un historique, transformer un ticket en session et traiter les décisions du jour avec les bons outils.

[Étude](research.md) · [Plan](plan.md) · [Données](data-model.md) · [Contrats](contracts/activite.md) · [Tâches](tasks.md) · [Recette](quickstart.md)

## Parcours et dépendances

| Histoire | Priorité | Prérequis fonctionnels |
|---|---|---|
| [US34 · Importer un historique Codex ou Claude](spec.md#us34) | P1 | Aucun autre récit |
| [US35 · Préparer et déléguer une tâche avant le premier tour](spec.md#us35) | P1 | Aucun autre récit |
| [US36 · Traiter les décisions, rappels et notifications](spec.md#us36) | P1 | [US35](spec.md#us35) |
| [US37 · Choisir un connecteur MCP et voir son état réel](spec.md#us37) | P1 | Aucun autre récit |
| [US38 · Autoriser un connecteur et utiliser ses prompts](spec.md#us38) | P1 | [US37](spec.md#us37) |

Les dépendances concernent la livraison. Chaque scénario peut être testé isolément avec les données de la [recette](quickstart.md). Les limites et choix proposés sont précisés dans l’[étude](research.md).

<a id="us34"></a>

## US34 · Importer un historique Codex ou Claude · P1

En tant que développeuse qui arrive dans Inser, je veux retrouver mes conversations CLI par projet afin de poursuivre le travail sans réécrire les décisions passées.

**Pourquoi maintenant** — La migration des préférences et la liste des sessions de l’hôte ne couvrent pas les conversations externes.

**FR-034** — L’assistant doit permettre de choisir la source locale, le compte, les projets ou fils et le nouveau chemin. Il doit annoncer le volume, les ignorés et la différence entre archive consultable, nouveau fil et reprise native prouvée.

| Critère | Étant donné | Quand | Alors |
|---|---|---|---|
| AC-34.1 | deux conversations Codex, une Claude et un worktree existant sont sélectionnés | je remappe un projet déplacé et confirme l’import | chaque historique reste attribué à sa source et à son projet, le worktree adopté conserve ses fichiers et n’est pas considéré comme jetable |
| AC-34.2 | un enregistrement est illisible ou la reprise native est impossible | je consulte le bilan | le défaut est isolé et explicite, les autres fils restent lisibles et je peux créer un nouveau brouillon à partir d’un extrait choisi |
| AC-34.3 | une interruption survient après le premier fil | je relance deux fois le même import | les éléments déjà importés sont reconnus, la progression reprend et aucun original n’est déplacé, modifié ou effacé |

**SC-034 · Test indépendant** — Pour trois conversations valides et une entrée corrompue, deux imports donnent trois fils uniques et une erreur traçable, zéro tour démarré et des sources inchangées.

**Repères** — [T3 Code · Import de conversations et de projets](https://t3.codes/docs/welcome-page) · [Synara · Sélection et relocalisation](https://www.trysynara.com/docs/features/project-import) · [Paradev · Adoption de worktrees existants](https://docs.paradev.com/migrate-from-t3-code) · [Paradev · Reprise de sessions](https://docs.paradev.com/agent-sessions).

[Découpage](tasks.md#us34) · [Contrat](contracts/activite.md#us34) · [Recette](quickstart.md#us34)

<a id="us35"></a>

## US35 · Préparer et déléguer une tâche avant le premier tour · P1

En tant que responsable de projet, je veux créer une tâche locale ou reprendre un ticket GitHub ou Linear afin de planifier le travail avant de mobiliser un agent.

**Pourquoi maintenant** — Le Board suit des sessions déjà créées. Une tâche doit pouvoir attendre sans ouvrir de worktree ni consommer de quota.

**FR-035** — Une tâche indépendante doit porter titre, description, origine, projet, échéance, état et lien éventuel au fil. Je peux préparer un brouillon de délégation, choisir le moteur et confirmer le départ ou rattacher un fil existant.

| Critère | Étant donné | Quand | Alors |
|---|---|---|---|
| AC-35.1 | un ticket GitHub et une tâche locale sont dans le backlog | je date la seconde et délègue le premier après aperçu | une seule session est liée au ticket, la tâche datée ne lance rien et le ticket distant reste inchangé |
| AC-35.2 | un ticket Linear a changé, est déjà lié ou n’est plus lisible | je demande une nouvelle délégation | la divergence ou le rattachement existant est affiché et aucun deuxième fil ne part sans choix explicite |
| AC-35.3 | l’admission est incertaine après une coupure | je rouvre le Board | la tâche reste à vérifier jusqu’au rapprochement avec la session et la même demande n’est jamais répétée automatiquement |

**SC-035 · Test indépendant** — Trois sources alimentent une liste sans lancer de tour. Deux validations identiques d’une seule délégation produisent au plus une session et aucune écriture chez le fournisseur du ticket.

**Repères** — [T3 Code · Issues et liens aux fils](https://t3.codes/docs/source-control) · [Synara · Tâches datées et délégation](https://www.trysynara.com/docs/features/tasks-and-inbox) · [Paradev · Tâches natives, GitHub et Linear](https://docs.paradev.com/tasks).

[Découpage](tasks.md#us35) · [Contrat](contracts/activite.md#us35) · [Recette](quickstart.md#us35)

<a id="us36"></a>

## US36 · Traiter les décisions, rappels et notifications · P1

En tant que développeur qui suit plusieurs projets, je veux retrouver les éléments qui attendent mon attention et en reporter certains afin de ne manquer ni accord ni échéance.

**Pourquoi maintenant** — Le Board et la palette connaissent déjà les sessions en attente. Un même événement ne doit pas produire plusieurs files de décisions.

**FR-036** — Un filtre « À traiter » du Board doit réunir demandes, échecs, résultats à vérifier et tâches dues. Le report, le retour à échéance et les notifications système configurables utilisent les mêmes identifiants que la palette.

| Critère | Étant donné | Quand | Alors |
|---|---|---|---|
| AC-36.1 | une permission, une question et une échéance arrivent sur deux fenêtres | je reporte l’échéance et ouvre l’alerte de permission | le bon fil et la bonne demande s’ouvrent une seule fois, le report ne répond à aucune demande et une décision urgente reste visible |
| AC-36.2 | les notifications sont refusées ou la demande a déjà été traitée ailleurs | je clique une ancienne alerte | le Board reste utilisable et indique la décision actuelle sans représenter une approbation devenue caduque |
| AC-36.3 | la machine dort pendant le report ou le fuseau change | je reviens après l’échéance | un seul rappel revient à l’instant prévu, le badge se recalcule et la règle de confidentialité masque les extraits sensibles |

**SC-036 · Test indépendant** — Trois événements dupliqués sur deux fenêtres donnent trois entrées uniques. Un report produit au plus un rappel, et une décision résolue disparaît de toutes les vues actives.

**Repères** — [T3 Code · Rappels et report](https://t3.codes/docs/thread-sidebar) · [Synara · Inbox et tâches dues](https://www.trysynara.com/docs/features/tasks-and-inbox) · [Paradev · Alertes et badge système](https://docs.paradev.com/agent-status).

[Découpage](tasks.md#us36) · [Contrat](contracts/activite.md#us36) · [Recette](quickstart.md#us36)

<a id="us37"></a>

## US37 · Choisir un connecteur MCP et voir son état réel · P1

En tant qu’utilisatrice d’un projet, je veux parcourir un catalogue et connaître les outils disponibles dans le fil afin d’éviter des configurations manuelles inutiles.

**Pourquoi maintenant** — Un serveur configuré peut rester désactivé, en attente ou inaccessible à la session courante.

**FR-037** — Le catalogue doit présenter provenance, transport, configuration à examiner, portée et conditions de connexion. Il doit conserver l’ajout manuel et distinguer réglage global, projet et disponibilité réelle par session.

| Critère | Étant donné | Quand | Alors |
|---|---|---|---|
| AC-37.1 | un connecteur connu est proposé pour le projet A | je relis sa définition, l’ajoute et le connecte dans A | les outils réellement annoncés sont visibles, le projet B n’hérite pas d’une activation locale |
| AC-37.2 | un connecteur est déjà présent, sa définition change ou le moteur ne l’accepte pas | je tente de l’activer | l’origine, le conflit ou le blocage sont expliqués, aucune configuration existante n’est écrasée |
| AC-37.3 | le serveur cesse de répondre après le test | je déconnecte puis rouvre le fil | la dernière observation est datée, l’état de cette session est relu et le réglage de l’autre projet reste intact |

**SC-037 · Test indépendant** — Dans deux sessions utilisant le même catalogue, l’activation locale n’en modifie qu’une. Les états connecté, en attente, désactivé, en erreur et à autoriser sont distinguables.

**Repères** — [T3 Code · Serveurs et périmètre projet](https://t3.codes/docs/tools) · [Synara · Catalogue et connexions](https://www.trysynara.com/docs/features/connectors) · [Paradev · Distribution par plugins](https://docs.paradev.com/plugins/overview).

[Découpage](tasks.md#us37) · [Contrat](contracts/activite.md#us37) · [Recette](quickstart.md#us37)

<a id="us38"></a>

## US38 · Autoriser un connecteur et utiliser ses prompts · P1

En tant que développeur, je veux connecter un service dans le navigateur et prévisualiser ses modèles de message afin de les utiliser sans recopier de secret.

**Pourquoi maintenant** — Une connexion réussie et l’utilisation d’un prompt sont deux décisions séparées.

**FR-038** — Pour un serveur compatible, Inser doit suivre la connexion interactive, permettre annulation, reconnexion et déconnexion, puis afficher les prompts, arguments requis et texte rendu avant insertion dans le brouillon.

| Critère | Étant donné | Quand | Alors |
|---|---|---|---|
| AC-38.1 | un serveur demande une autorisation et propose un prompt à deux arguments | je termine la connexion et renseigne seulement l’argument obligatoire | le statut réel est relu, le texte est contrôlable et une insertion volontaire ne l’envoie pas |
| AC-38.2 | j’annule, la tentative expire ou un autre serveur répond | je reviens aux réglages | le serveur initial reste non connecté et le lien obsolète n’est pas réutilisé, aucun secret n’apparaît dans les journaux |
| AC-38.3 | le prompt échoue ou je révoque la connexion pendant sa préparation | je rouvre le fil | la liste est invalidée, la réponse tardive est écartée et mon brouillon initial reste intact |

**SC-038 · Test indépendant** — Une autorisation aboutie permet une insertion sans envoi. Annulation, expiration et révocation ne rendent aucun prompt utilisable avec la tentative passée.

**Repères** — [Synara · Autorisation dans le navigateur](https://www.trysynara.com/docs/features/connectors) · [T3 Code · Configuration des serveurs MCP](https://t3.codes/docs/tools) · [Paradev · Découverte de compétences, parcours voisin](https://docs.paradev.com/skills).

[Découpage](tasks.md#us38) · [Contrat](contracts/activite.md#us38) · [Recette](quickstart.md#us38)
