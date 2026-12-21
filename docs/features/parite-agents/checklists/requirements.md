# Checklist de qualité du programme Agents

[Spécifications](../spec.md) · [Analyse de traçabilité](../analyse.md)

## Relecture des exigences

- [x] Les 20 écarts ont une correspondance explicite avec les lignes numérotées du comparatif.
- [x] Les compléments de la synthèse sont séparés du décompte orange et rouge.
- [x] Les histoires indiquent le bénéficiaire, le besoin, l’enjeu et la priorité proposée.
- [x] Chaque histoire possède un parcours nominal, des cas limites et une reprise ou un refus vérifiable.
- [x] Chaque résultat mesurable s’observe sans présupposer une méthode technique particulière.
- [x] Les références pointent sur des guides officiels et les limitations importantes sont précisées dans les études.
- [x] Les types de données, contrats existants et opérations proposées sont distingués.
- [x] Chaque lot identifie son premier résultat autonome, ses contraintes de plateforme, sa désactivation et ses tests.
- [x] Aucune dépendance fonctionnelle ne requiert un récit moins prioritaire que celui qu’elle débloque.
- [x] Chaque US est associée à un test initial, des tâches d’intégration et une recette. Les tâches d’implémentation restent ouvertes.

## Définition de fini à appliquer à chaque US

La checklist suivante est à reprendre sur chaque ticket avant sa clôture. Un critère non applicable demande une justification sur ce ticket.

- [ ] Les trois AC et le SC ont une preuve datée avec plateforme, version, profil et capacités effectives.
- [ ] Le test ciblé détecte le défaut ou le comportement absent, puis passe avec le changement.
- [ ] Les refus, délais, doublons, réponses hors ordre et reprises pertinents sont exercés sans perte du travail local.
- [ ] L’action indisponible sur un autre moteur, une autre machine ou un profil ancien est correctement expliquée.
- [ ] La migration et la désactivation préservent les données, le brouillon et les reçus utiles.
- [ ] Une action publique ou destructive comporte une cible, un consentement et une preuve d’effet. Les permissions ne sont pas étendues implicitement.
- [ ] La navigation au clavier, le focus, les langues anglaise et française et les fenêtres pertinentes sont vérifiés sur l’interface rendue.
- [ ] Les journaux, captures et exports de recette sont expurgés. Les services de test et fichiers temporaires sont libérés.
- [ ] Les limites non vérifiées et le moyen de retour arrière sont documentés. Les contrôles de diffusion restent distincts.
