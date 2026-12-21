# Données · Retrouver son travail et connecter ses outils

[Spécification](spec.md) · [Plan](plan.md) · [Contrats](contracts/activite.md)

## Sources de vérité

Les sources d’import et tickets restent propriétaires de leur contenu. Inser conserve un index local de provenance, des tâches indépendantes, les reports et les liens de délégation. Les statuts et prompts MCP sont relus sur l’hôte concerné.

## Entités et invariants

### Lot d’import · [US34](spec.md#us34)

Profil, fournisseur, compte référencé sans secret, identifiant externe de conversation, empreinte de révision, projet de destination et état de lecture. Les versions d’une même conversation ne deviennent pas des doublons.

[Opérations et erreurs](contracts/activite.md#us34)

### Tâche avant session · [US35](spec.md#us35)

Identifiant local, projet, titre, description, échéance, zone horaire, état, source et version du ticket, lien à la session éventuelle. Un compte et une organisation qualifient les identifiants GitHub ou Linear.

[Opérations et erreurs](contracts/activite.md#us35)

### Élément à traiter · [US36](spec.md#us36)

Profil, hôte, projet, source et génération de demande, motif, date effective, fuseau d’origine, état de lecture, éventuel report et dernier avis délivré. Une décision reste détenue par sa source.

[Opérations et erreurs](contracts/activite.md#us36)

### Connecteur et présence · [US37](spec.md#us37)

Entrée de catalogue avec version et provenance, configuration effective par portée, serveur actif par hôte et tâche, dernier statut et outils effectivement observés. Conserver les réglages manuels existants.

[Opérations et erreurs](contracts/activite.md#us37)

### Tentative de connexion et prompt · [US38](spec.md#us38)

Serveur, origine ou tâche, tentative en mémoire et état. Un prompt associe serveur, nom et définitions des arguments. Le texte final ne devient une pièce qu’après insertion. Aucune URL de retour n’entre dans les journaux.

[Opérations et erreurs](contracts/activite.md#us38)

## Relations

Plusieurs tâches peuvent référencer un même fil par choix explicite. Une décision présente dans deux fenêtres ne compte qu’une fois. Un même serveur peut avoir des états distincts par tâche et ne possède jamais un état global déduit d’une seule session.

## Persistance et reprise

Conserver le point de progression après chaque conversation validée. Relire les anciennes données sans changer de profil ni dupliquer les sessions natives. Recalculer les éléments à traiter à partir des sources, puis appliquer les reports. Ne conserver ni lien de connexion ni arguments privés après fermeture du formulaire.
