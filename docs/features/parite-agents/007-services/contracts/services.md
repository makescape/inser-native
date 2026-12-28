# Contrats · Continuer en arrière-plan et automatiser

[Étude et références](../research.md) · [Données](../data-model.md) · [Règles communes](../../plan.md)

Les obligations décrites ici sont proposées pour Inser. Les appels existants sont identifiés par leur nom. Les autres opérations restent à concevoir.

- **S** — service ou client supplémentaire à concevoir.
- **E** — intégration à une plateforme ou à un outil tiers.
- **L** — logique locale dans Inser.
- **K** — contrat déjà décrit par le Kernel, à négocier et à tester.

<a id="us39"></a>

## [US39](../spec.md#us39) · Propriétaire de profil · S

Contrat à créer pour choisir l’hôte lié à l’interface ou persistant, rattacher un client, reprendre le journal, détacher et arrêter explicitement. Décider du mode avant tout départ. Un changement de mode pendant un tour est différé tant qu’un transfert fiable n’est pas garanti.

**Résultat et reprise** — Un seul écrivain par profil. Une rupture invalide les capacités et suspend les mutations. Rattraper les événements manquants ou relire un instantané complet avant reprise. Un client ancien reste en consultation si possible. Une absence de service n’autorise pas à démarrer une seconde copie qui écrirait dans le même profil.

**Ouverture d’Inser** — Le mode persistant est un choix explicite : la première liaison d’un processus Inser démarre le service absent, ou attend et rejoint celui qu’une autre copie lance. Le verrou du profil garde un seul propriétaire. Trois limites : un arrêt demandé par l’utilisateur tient jusqu’à son prochain démarrage ou choix du mode (`ServiceView::stopped`), un état indéterminé ne lance rien, et une liaison perdue ensuite ne relance rien d’elle-même. Un échec est dit et n’est pas réessayé seul.

**Service arrêté (US65)** — Quand le cœur refuse le lien parce que le profil persistant n’a pas de service, le diagnostic ajoute « Ouvrir les réglages du service » à côté de « Réessayer ». Le clic ouvre seulement Réglages › Application, où se trouve « Démarrer » ; comme toute ouverture de cette page, il relit le paquet, ce qui peut rattacher le service s’il tourne de nouveau. « Relancer » et « Réessayer » gardent leur effet : ils rattachent la fenêtre dès que le service ou le mode a changé ailleurs. Juste après la mort du service, la raison est encore générique ; le bouton apparaît après un premier essai refusé.

[Tests de contrat](../quickstart.md#us39)

<a id="us40"></a>

## [US40](../spec.md#us40) · Règle et occurrence · S

Le service propose simulation, activation, suspension, historique et arrêt. Proposition initiale pour une heure absente au printemps, consigner une omission. Pour l’heure double d’automne, retenir la première occurrence. Expliquer ces règles avant activation. Sauter les échéances manquées hors service et tout créneau chevauchant une exécution active.

**Résultat et reprise** — Réserver le créneau avant admission, puis rattacher son reçu. Une version modifiée ne rejoue pas le même créneau. Après trois échecs consécutifs par défaut, suspendre jusqu’à intervention. Respecter les bornes plus strictes et conserver les décisions humaines en attente. Les anciennes règles sont présentées désactivées pour migration volontaire.

[Tests de contrat](../quickstart.md#us40)

<a id="us41"></a>

## [US41](../spec.md#us41) · Livraison d’événement · S+E

Définir un adaptateur par source et un format de webhook générique vérifié. Accepter uniquement les sources explicitement reliées et les événements prévus. Normaliser, filtrer, dédupliquer par installation, livraison et règle, puis enregistrer le résultat avant acquittement. Stocker le minimum retenu pour la reprise.

**Résultat et reprise** — Une origine inconnue, un événement non vérifiable, périmé, hors filtre ou issu de sa propre chaîne reste sans effet. Bloquer les étapes aval tant que la précédente n’a pas de reçu. Pour les sources sans identité stable, limiter le premier parcours au brouillon et à la revue manuelle. Révocation prioritaire sur les événements en attente.

[Tests de contrat](../quickstart.md#us41)

<a id="us42"></a>

## [US42](../spec.md#us42) · Autorisation de client MCP · L+E

Proposer un serveur MCP local limité à l’application ouverte pour le premier incrément. Exposer des outils de liste de projets autorisés, liste paginée de sessions et lecture de statut. Filtrer avant pagination. Retourner des identifiants opaques, une activité résumée et un indicateur de résultat incomplet.

**Résultat et reprise** — Refuser par défaut, vérifier l’autorisation à chaque lecture et invalider les pages après retrait. Aucune exposition brute du RPC, des chemins privés, des variables d’environnement ou d’un transcript entier. Le service persistant constitue une extension distincte. Un client désactivé n’obtient aucune donnée supplémentaire.

[Tests de contrat](../quickstart.md#us42)

<a id="us43"></a>

## [US43](../spec.md#us43) · Demande d’action externe · L+K+E

Proposer des outils distincts pour créer une session, envoyer un message, guider le tour observé et demander son arrêt. Avant admission, vérifier portée, identité de la cible, plafond disponible et accord local sur l’effet. Un outil de lecture rend l’état en attente, admis, terminé, refusé ou indéterminé.

**Résultat et reprise** — Une même clé et un contenu identique renvoient le reçu connu. Une clé réutilisée avec un autre contenu est refusée. Réévaluer les droits au moment de l’effet, interdire l’auto-approbation et refuser le guidage si le tour a changé. En cas de perte d’accusé, ne jamais répéter une mutation non réconciliée.

[Tests de contrat](../quickstart.md#us43)
