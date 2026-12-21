# Données · Continuer en arrière-plan et automatiser

[Spécification](spec.md) · [Plan](plan.md) · [Contrats](contracts/services.md)

## Sources de vérité

Le service détient le verrou de profil, les admissions et l’historique d’exécution. Le client garde les préférences et la dernière observation. Le serveur MCP, même local, possède une politique d’accès distincte des capacités de l’hôte.

## Entités et invariants

### Propriétaire de profil · [US39](spec.md#us39)

Profil et version de service, propriétaire unique, génération d’hôte, état de santé, clients rattachés, curseur par journal et intentions en attente. L’hôte reste la source de vérité des exécutions.

[Opérations et erreurs](contracts/services.md#us39)

### Règle et occurrence · [US40](spec.md#us40)

Identité de règle, révision, fuseau IANA, calendrier, destination, limites et état. Une occurrence est unique par règle et créneau civil logique, même si sa livraison ou son traitement se répète. La version appliquée est conservée séparément.

[Opérations et erreurs](contracts/services.md#us40)

### Livraison d’événement · [US41](spec.md#us41)

Connecteur et installation, identifiant stable de livraison, type, sujet, horodatage, empreinte du contenu retenu, origine, règle, version et éventuelle exécution. Une source et une règle peuvent lier plusieurs événements.

[Opérations et erreurs](contracts/services.md#us41)

### Autorisation de client MCP · [US42](spec.md#us42)

Client local, profil, projets admis, catégories de lecture, expiration, version d’autorisation et trace minimale des consultations. Les curseurs sont liés au client et à cette version.

[Opérations et erreurs](contracts/services.md#us42)

### Demande d’action externe · [US43](spec.md#us43)

Client, autorisation, opération, projet, tâche et tour attendus, identifiant de requête, empreinte, expiration, décision ponctuelle et reçu. L’identité de requête reste liée au client et à l’opération.

[Opérations et erreurs](contracts/services.md#us43)

## Relations

Une règle possède des versions immuables. Chaque occurrence ou événement admis référence une version et au plus une exécution active. Toute mutation externe doit aussi pointer sur son client et sa décision effective.

## Persistance et reprise

Après un arrêt, examiner d’abord les intentions réservées sans reçu. Si une admission ne peut pas être prouvée, la garder à vérifier et bloquer sa répétition. Une révocation invalide aussitôt les demandes en attente. L’ancien écran de planification ne fournit aucune autorité de programmation sur le nouveau service.
