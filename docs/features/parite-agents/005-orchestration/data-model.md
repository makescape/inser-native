# Données · Déléguer et comparer des solutions

[Spécification](spec.md) · [Plan](plan.md) · [Contrats](contracts/orchestration.md)

## Sources de vérité

Le journal de l’hôte identifie les enfants, travailleurs, contrôles et objectifs. Le groupe de comparaison et le favori relèvent du profil. Un choix de solution et une intégration de contributions complémentaires ont des identités séparées.

## Entités et invariants

### Enfant de tour · [US27](spec.md#us27)

Une délégation est identifiée par tâche parente, numéro de tour et identifiant d’agent. Un travailleur durable possède son propre identifiant de tâche et ne partage pas cette clé.

[Opérations et erreurs](contracts/orchestration.md#us27)

### Plan et travailleur · [US28](spec.md#us28)

Plan du coordinateur, état des départs, blocages, dépendances connues et tâches filles. Un travailleur possède identité durable, moteur, état, dossier et dernier point facultatif. Relier une tentative seulement sur preuve de l’hôte.

[Opérations et erreurs](contracts/orchestration.md#us28)

### Objectif et vérification · [US29](spec.md#us29)

Tâche, version d’objectif, critères, bornes effectivement appliquées et preuves horodatées associées à un point de fichiers. Distinguer continuations, durée, jetons et montant estimé.

[Opérations et erreurs](contracts/orchestration.md#us29)

### Groupe et tentative · [US30](spec.md#us30)

Groupe local, révision initiale résolue, empreinte du message et des pièces, liste ordonnée de deux à quatre variantes. Chaque variante référence une ou plusieurs tentatives avec un identifiant de tâche et une copie uniques.

[Opérations et erreurs](contracts/orchestration.md#us30)

### Preuve de comparaison · [US31](spec.md#us31)

Groupe, variante, tentative, moteur réellement observé, révision, commande et environnement de contrôle, résultat, durée, unité et origine du coût facultatif. Un indicateur inconnu ne participe pas aux totaux certains.

[Opérations et erreurs](contracts/orchestration.md#us31)

### Choix et application · [US32](spec.md#us32)

Identité du groupe, favori, point de l’essai, empreinte du projet cible, état de confirmation et reçu local. Une nouvelle sélection invalide la confirmation précédente.

[Opérations et erreurs](contracts/orchestration.md#us32)

### Proposition d’assemblage · [US33](spec.md#us33)

Mission, graphe sans cycle, dépendances, tentatives retenues, limites réservées, points vérifiés, copie intermédiaire et décisions. Une nouvelle tentative produit une nouvelle proposition.

[Opérations et erreurs](contracts/orchestration.md#us33)

## Relations

Un enfant dépend d’un tour. Un travailleur est une tâche durable. Un groupe réunit des variantes concurrentes sur une seule base. Une proposition d’assemblage retient précisément une tentative validée de chaque contribution compatible.

## Persistance et reprise

Persister le groupe avant tout lancement et les reçus indépendamment. Relire l’état de chaque tâche manquante. Ne jamais agréger deux fois un même usage après reprise. Une preuve ne s’applique plus après modification de la copie. Archiver un groupe ne libère aucune copie de travail.
