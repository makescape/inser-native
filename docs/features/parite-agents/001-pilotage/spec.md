# Piloter un tour et reprendre le fil

Lot 01 · Spécification proposée le 15 décembre 2026 · [Périmètre et priorités](../spec.md)

Intervenir sur la bonne exécution, comprendre le contexte transmis et corriger une demande sans perdre son travail.

[Étude](research.md) · [Plan](plan.md) · [Données](data-model.md) · [Contrats](contracts/pilotage.md) · [Tâches](tasks.md) · [Recette](quickstart.md)

## Parcours et dépendances

| Histoire | Priorité | Prérequis fonctionnels |
|---|---|---|
| [US01 · Guider le tour en cours](spec.md#us01) | P0 | Aucun autre récit |
| [US02 · Décider sur la version exacte du plan](spec.md#us02) | P0 | Aucun autre récit |
| [US03 · Réduire le contexte à la demande](spec.md#us03) | P0 | Aucun autre récit |
| [US04 · Prévisualiser un relais entre moteurs ou comptes](spec.md#us04) | P1 | Aucun autre récit |
| [US05 · Annuler et rétablir un tour](spec.md#us05) | P1 | Aucun autre récit |
| [US06 · Modifier depuis un message choisi](spec.md#us06) | P1 | [US05](spec.md#us05) |

Les dépendances concernent la livraison. Chaque scénario peut être testé isolément avec les données de la [recette](quickstart.md). Les limites et choix proposés sont précisés dans l’[étude](research.md).

<a id="us01"></a>

## US01 · Guider le tour en cours · P0

En tant que développeuse qui voit l’agent partir dans la mauvaise direction, je veux le corriger pendant qu’il travaille afin de garder sa progression.

**Pourquoi maintenant** — Le bouton actuel interrompt le travail. La file d’attente arrive trop tard pour éviter une mauvaise modification.

**FR-001** — Le compositeur doit distinguer « Guider ce tour », « Mettre en file » et « Envoyer maintenant et interrompre ». Le guidage cible uniquement le tour visible, avec du texte seul.

| Critère | Étant donné | Quand | Alors |
|---|---|---|---|
| AC-01.1 | Codex traite le tour 7 et B attend dans la file | je guide avec « garde l’API publique » | le tour 7 reçoit une seule consigne, reste actif et B conserve sa place |
| AC-01.2 | le moteur ne sait pas guider ou le tour 8 a remplacé le 7 | j’ouvre ou valide la commande | Inser explique l’indisponibilité, garde le texte et me laisse choisir la file sans interrompre le 8 |
| AC-01.3 | la réponse se perd après l’envoi | je rouvre le fil puis clique deux fois | la consigne reste à vérifier, un doublon est bloqué et je peux consulter le journal avant toute nouvelle décision |

**SC-001 · Test indépendant** — Sur un tour pilotable et un tour non pilotable, une seule injection est reçue, aucun arrêt et aucun départ supplémentaire ne sont observés.

**Repères** — [T3 Code · Guidage et file](https://t3.codes/docs/composer) · [Synara · Disponibilité selon le moteur](https://www.trysynara.com/docs/providers) · [Paradev · Comportement des messages en cours de travail](https://docs.paradev.com/chat).

[Découpage](tasks.md#us01) · [Contrat](contracts/pilotage.md#us01) · [Recette](quickstart.md#us01)

<a id="us02"></a>

## US02 · Décider sur la version exacte du plan · P0

En tant que responsable de la modification, je veux approuver le plan que j’ai lu ou demander une révision afin de contrôler le passage à l’exécution.

**Pourquoi maintenant** — Un accord donné sur un plan remplacé peut déclencher des écritures inattendues.

**FR-002** — Chaque proposition doit afficher son contenu, sa version, le mode de destination et deux décisions exclusives. Seul un consentement explicite autorise le passage de Plan à Auto.

| Critère | Étant donné | Quand | Alors |
|---|---|---|---|
| AC-02.1 | un plan A est terminé et attend ma décision | je relis A et confirme « Approuver et passer en Auto » | un seul tour d’exécution démarre sur A et la décision est visible dans les deux fenêtres |
| AC-02.2 | je demande « préserve la migration » | je choisis « Continuer à planifier » | la note accompagne un nouveau tour en Plan, sans autorisation d’écrire |
| AC-02.3 | B remplace A dans une autre fenêtre ou ma connexion tombe | je valide A puis reviens | aucun accord n’est reporté sur B, la note reste récupérable et la décision enregistrée est relue |

**SC-002 · Test indépendant** — Deux décisions concurrentes sur une proposition produisent au plus une suite. Une révision conserve le mode Plan dans tous les cas de recette.

**Repères** — [Synara · Questions et mode Plan](https://www.trysynara.com/docs/features/composer) · [Synara · Mise en œuvre d’un plan lors du relais](https://www.trysynara.com/docs/workflows/handoffs) · [Paradev · Modes d’autorisation du chat](https://docs.paradev.com/chat).

[Découpage](tasks.md#us02) · [Contrat](contracts/pilotage.md#us02) · [Recette](quickstart.md#us02)

<a id="us03"></a>

## US03 · Réduire le contexte à la demande · P0

En tant que développeur dans un fil long, je veux libérer du contexte et mesurer l’effet afin de poursuivre sans perdre l’historique consultable.

**Pourquoi maintenant** — La jauge seule ne donne aucune action quand la limite approche.

**FR-003** — Le fil doit proposer une réduction explicite au repos, expliquer ce que le moteur peut résumer et distinguer valeurs mesurées, estimées et indisponibles.

| Critère | Étant donné | Quand | Alors |
|---|---|---|---|
| AC-03.1 | un fil inactif affiche 90 % et un brouillon non envoyé | je confirme la réduction | le brouillon, les messages consultables et les fichiers restent intacts, la dernière mesure et la nouvelle sont datées |
| AC-03.2 | un tour s’exécute ou le moteur ne sait pas résumer | je consulte la jauge | la raison apparaît, aucun tour n’est interrompu et je peux préparer une nouvelle session |
| AC-03.3 | le moteur échoue ou ne donne pas de mesure après la réduction | je reviens au fil | l’échec ou l’absence de mesure est explicite, aucun gain fictif ni deuxième réduction automatique |

**SC-003 · Test indépendant** — Sur trois essais avec mesure, sans mesure et en échec, les trois brouillons sont identiques avant et après. Le gain chiffré n’apparaît que pour des mesures comparables.

**Repères** — [T3 Code · Compactage et usage du contexte](https://t3.codes/docs/composer) · [Synara · Commandes de réduction et de statut](https://www.trysynara.com/docs/features/composer) · [Synara · Variations par fournisseur](https://www.trysynara.com/docs/providers).

[Découpage](tasks.md#us03) · [Contrat](contracts/pilotage.md#us03) · [Recette](quickstart.md#us03)

<a id="us04"></a>

## US04 · Prévisualiser un relais entre moteurs ou comptes · P1

En tant que développeuse bloquée par un quota, je veux voir ce que recevra le prochain moteur afin de décider si je lui confie la suite.

**Pourquoi maintenant** — Le changement existe déjà. Sa destination et ses omissions doivent être compréhensibles avant l’admission.

**FR-004** — Un aperçu doit identifier source, destination, compte masqué, dossier, mode, contexte inclus et omissions. Il doit différencier le texte préparé par Inser de la mémoire que le moteur ne décrit pas.

| Critère | Étant donné | Quand | Alors |
|---|---|---|---|
| AC-04.1 | deux messages attendent et le quota de A est épuisé | je prépare un relais vers B et l’annule | je vois les messages concernés et la limite annoncée, A reste courant et rien n’est transmis à B |
| AC-04.2 | le résumé dépasse la limite ou la mémoire native est opaque | j’inspecte le détail | les éléments omis sont signalés et je peux choisir un nouveau fil avec un résumé éditable et borné |
| AC-04.3 | le compte cible change ou un message rejoint la file pendant l’aperçu | je confirme l’ancien écran | l’aperçu est invalidé, puis une nouvelle confirmation et une admission effective sont nécessaires pour afficher B |

**SC-004 · Test indépendant** — Pour un changement de compte, un changement de moteur et un refus après quota, le destinataire observé correspond à celui confirmé ou aucun envoi ne part.

**Repères** — [T3 Code · Transfert borné de l’historique](https://t3.codes/docs/portable-handoffs) · [Synara · Résumé et même worktree](https://www.trysynara.com/docs/workflows/handoffs) · [Paradev · Relais par une nouvelle session](https://docs.paradev.com/agent-sessions).

[Découpage](tasks.md#us04) · [Contrat](contracts/pilotage.md#us04) · [Recette](quickstart.md#us04)

<a id="us05"></a>

## US05 · Annuler et rétablir un tour · P1

En tant qu’auteur d’une consigne, je veux récupérer mon dernier message et pouvoir le rétablir afin de corriger un essai sans confondre historique et fichiers.

**Pourquoi maintenant** — L’action de restauration actuelle concerne les fichiers. L’utilisateur doit connaître séparément l’effet sur le fil.

**FR-005** — Le fil doit indiquer quel tour sera retiré ou rétabli, montrer les conséquences connues et préserver le brouillon en place. Une nouvelle branche d’historique invalide le rétablissement incompatible.

| Critère | Étant donné | Quand | Alors |
|---|---|---|---|
| AC-05.1 | le dernier tour est terminé et un autre brouillon existe | j’annule le tour puis le rétablis | la consigne est récupérable à côté du brouillon, l’ordre initial revient une fois et le diff reste identique |
| AC-05.2 | un nouveau tour a été accepté depuis l’annulation | je demande le rétablissement | Inser explique pourquoi cette suite a expiré et conserve le texte récupéré |
| AC-05.3 | la connexion se ferme après l’annulation | je recharge la session | le fil est reconstruit avant toute autre action et le tour précédent n’est jamais annulé par erreur |

**SC-005 · Test indépendant** — Un aller-retour annuler puis rétablir restitue le même ordre de messages et la même empreinte des fichiers, sans écraser le brouillon existant.

**Repères** — [T3 Code · Retour dans l’historique avec conservation des changements](https://t3.codes/docs/composer) · [Synara · Indépendance d’une bifurcation](https://www.trysynara.com/docs/workflows/forks) · [Paradev · Duplication de session](https://docs.paradev.com/agent-sessions).

[Découpage](tasks.md#us05) · [Contrat](contracts/pilotage.md#us05) · [Recette](quickstart.md#us05)

<a id="us06"></a>

## US06 · Modifier depuis un message choisi · P1

En tant que développeur qui veut explorer une autre piste, je veux reprendre une ancienne consigne avec ou sans les fichiers de l’époque afin de repartir du bon état.

**Pourquoi maintenant** — Revenir plusieurs tours en arrière peut effacer un travail local ou laisser croire qu’une publication externe sera annulée.

**FR-006** — L’aperçu doit montrer la frontière juste avant le message, la liste des tours affectés, les fichiers et les effets externes irréversibles. Par défaut, la variante conserve l’original.

| Critère | Étant donné | Quand | Alors |
|---|---|---|---|
| AC-06.1 | je sélectionne le deuxième message sur quatre | je choisis « Conserver mes fichiers » | le nouveau brouillon reprend le deuxième texte avec le contexte antérieur, les fichiers courants et la source restent intacts |
| AC-06.2 | un point antérieur est disponible et le dossier a changé | je choisis « Repartir des fichiers de ce point » | les écarts sont visibles, la variante isolée demande confirmation et la source conserve les modifications locales |
| AC-06.3 | le point manque, une copie est incomplète ou la reprise échoue | j’ouvre la variante | aucune suite automatique ne part, la source reste accessible et je peux reprendre la copie ou garder le brouillon seul |

**SC-006 · Test indépendant** — Sur quatre messages et deux états de fichiers différents, chaque choix restitue le texte du deuxième message et le bon état de fichiers. La session initiale reste accessible.

**Repères** — [T3 Code · Réécriture avec ou sans les fichiers](https://t3.codes/docs/composer) · [Synara · Bifurcation depuis un tour](https://www.trysynara.com/docs/workflows/forks) · [Paradev · Fork et relais de session](https://docs.paradev.com/agent-sessions).

[Découpage](tasks.md#us06) · [Contrat](contracts/pilotage.md#us06) · [Recette](quickstart.md#us06)
