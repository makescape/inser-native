# Données · Continuer ailleurs et partager un résultat

[Spécification](spec.md) · [Plan](plan.md) · [Contrats](contracts/partage.md)

## Sources de vérité

L’hôte contrôle les sessions et décisions. Le propriétaire du projet contrôle les versions partagées. L’appareil conserve un cache local minimal. Un invité ne devient jamais un appareil associé par l’intermédiaire d’un lien.

## Entités et invariants

### Appareil associé et hôte · [US44](spec.md#us44)

Identité stable de l’hôte, profil, appareil, version d’autorisation, projets, opérations autorisées, état de connexion et dernier curseur par journal. Toutes les clés de tâches incluent l’hôte d’origine.

[Opérations et erreurs](contracts/partage.md#us44)

### Décision mobile · [US45](spec.md#us45)

Appareil autorisé, identifiant opaque d’alerte, hôte, demande, version, échéance, brouillon privé et reçu de décision. Le contenu de la notification ne fait jamais autorité.

[Opérations et erreurs](contracts/partage.md#us45)

### Document et révision · [US46](spec.md#us46)

Projet, document, numéro et identité immuable de version, parent, auteur, provenance, liste de contenus par empreinte, accès et date. Une restauration produit une révision supplémentaire.

[Opérations et erreurs](contracts/partage.md#us46)

### Vue de document · [US47](spec.md#us47)

Révision immuable, version de format, blocs identifiés, données locales de présentation et état privé de filtre par lecteur. Un commentaire ou une action n’altère pas le contenu d’origine.

[Opérations et erreurs](contracts/partage.md#us47)

### Partage et annotation · [US48](spec.md#us48)

Version immuable autorisée, droit lecture ou commentaire, expiration, état révoqué et accès distinct de l’association d’un appareil. Une annotation possède sa propre identité, version, zone, auteur invité et statut.

[Opérations et erreurs](contracts/partage.md#us48)

## Relations

Une version publiée est immuable et rattachée à un seul document. Les états de vue sont propres au lecteur. Une annotation et un lien désignent une seule version. Révoquer un appareil et révoquer un partage sont deux opérations indépendantes.

## Persistance et reprise

Filtrer avant toute synchronisation. Après coupure, recharger les droits et la version avant de réafficher un contenu privé ou une décision. Purger les caches à la révocation dès que le client en est informé. Une copie déjà exportée ou téléchargée échappe à cette révocation.
