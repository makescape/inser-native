# Données · Piloter un tour et reprendre le fil

[Spécification](spec.md) · [Plan](plan.md) · [Contrats](contracts/pilotage.md)

## Sources de vérité

Le journal de la tâche fait foi pour le tour, le plan et le moteur effectif. La file, le brouillon et les intentions non résolues appartiennent au profil Inser. Une fenêtre détachée affiche le même état que la fenêtre principale.

## Entités et invariants

### Intention de guidage · [US01](spec.md#us01)

Profil, tâche, numéro du tour et identifiant local de tentative. Conserver texte et ordre de file dans le brouillon privé. Un accusé ne supprime que la version envoyée.

[Opérations et erreurs](contracts/pilotage.md#us01)

### Proposition de plan · [US02](spec.md#us02)

Tâche et identifiant opaque du plan définissent une version. Conserver le texte affiché et la note locale séparément. Une nouvelle proposition invalide l’ancienne décision.

[Opérations et erreurs](contracts/pilotage.md#us02)

### Échantillon de contexte · [US03](spec.md#us03)

Tâche, moteur, horodatage, origine de mesure, occupation et capacité facultatives. Garder la référence avant demande et la première observation valide après traitement. Les compteurs cumulés restent distincts.

[Opérations et erreurs](contracts/pilotage.md#us03)

### Aperçu de relais · [US04](spec.md#us04)

Version du choix, ancien et nouveau moteur, alias du compte, mode, empreintes des éléments de la file, contexte préparé et omissions. L’aperçu expire à toute modification de cet ensemble.

[Opérations et erreurs](contracts/pilotage.md#us04)

### Sommet de conversation · [US05](spec.md#us05)

Tâche, dernière séquence connue, numéro du tour réversible et texte récupéré. Garder séparément le brouillon existant. Un départ accepté clôt la possibilité de rétablir une ancienne suite.

[Opérations et erreurs](contracts/pilotage.md#us05)

### Variante de reprise · [US06](spec.md#us06)

Source, message choisi, tour précédent, ancre des fichiers et nouvelle tâche. Conserver la filiation, l’intégrité de la copie et la consigne avant de rendre la variante modifiable.

[Opérations et erreurs](contracts/pilotage.md#us06)

## Relations

Le guidage et la proposition sont exclusifs à leur tour ou plan. Toute notification plus récente invalide le choix antérieur. Un relais ne change pas le propriétaire d’un message admis. Une variante référence sa source sans pouvoir la modifier.

## Persistance et reprise

Restaurer d’abord le brouillon, puis la session et ses capacités. Reconstituer le dernier tour admis avant de débloquer la file. Ne pas confondre absence d’événement et preuve de refus. Effacer l’intention une fois résolue, conserver la trace minimale dans l’historique.
