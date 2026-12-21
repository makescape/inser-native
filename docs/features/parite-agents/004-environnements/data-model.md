# Données · Préparer et vérifier les environnements

[Spécification](spec.md) · [Plan](plan.md) · [Contrats](contracts/environnements.md)

## Sources de vérité

Le backend de la machine propriétaire décrit les racines, processus, adresses et appareils. L’hôte de session confirme l’isolation des fichiers. Les définitions partagées appartiennent au dépôt, l’accord d’exécution reste une préférence locale liée à leur empreinte.

## Entités et invariants

### Racine de session · [US19](spec.md#us19)

Hôte, identité canonique du dossier et du dépôt, rôle principal ou supplémentaire, chemin effectif, accès, isolation, worktree et base éventuels. Une racine ne peut pas changer silencieusement de machine.

[Opérations et erreurs](contracts/environnements.md#us19)

### Action et exécution de projet · [US20](spec.md#us20)

Définition versionnée, projet, racine relative, événement, critères d’arrêt, dépendances et empreinte approuvée. Exécution liée à une copie, un déclenchement, une tentative, un propriétaire de processus et un reçu.

[Opérations et erreurs](contracts/environnements.md#us20)

### Aperçu de libération · [US21](spec.md#us21)

Tâche fermée, emplacement géré, dernière révision, modifications suivies ou non, activités, preuve de sauvegarde et empreinte de l’état examiné. Le fil reste indépendant du dossier.

[Opérations et erreurs](contracts/environnements.md#us21)

### Adresse de serveur · [US22](spec.md#us22)

Hôte, racine, tâche, identité du processus avec marque de création, adresse, port, protocole connu ou inconnu, mode manuel ou vérifié, date de dernière observation. La détection reste éphémère.

[Opérations et erreurs](contracts/environnements.md#us22)

### Onglet d’aperçu · [US23](spec.md#us23)

Tâche, onglet, origine locale admise, génération de navigation, dimensions, profil de rendu temporaire et statut. Les cookies et l’historique de navigation restent propres à la session.

[Opérations et erreurs](contracts/environnements.md#us23)

### Preuve web · [US24](spec.md#us24)

Onglet, navigation, URL expurgée, dimensions, cible éventuelle, géométrie, média choisi et diagnostics sélectionnés. Les fichiers non retenus sont temporaires. Une preuve validée devient une pièce versionnée.

[Opérations et erreurs](contracts/environnements.md#us24)

### Capture de fenêtre · [US25](spec.md#us25)

Sélection éphémère fournie par le système, session destinataire, rectangle, échelle et image finale. L’original non masqué ne fait pas partie du brouillon.

[Opérations et erreurs](contracts/environnements.md#us25)

### Réservation d’appareil virtuel · [US26](spec.md#us26)

Machine, plateforme, appareil stable, version système, session détentrice, application autorisée, état initial et échéance de réservation. Une preuve garde sa propre copie des métadonnées.

[Opérations et erreurs](contracts/environnements.md#us26)

## Relations

Une tâche possède une racine principale et éventuellement des racines supplémentaires. Une action s’exécute dans une seule racine. Une preuve provient d’une navigation ou d’une capture unique. Une réservation n’est détenue que par une session à la fois.

## Persistance et reprise

Le service d’observation ne persiste pas les adresses comme preuve d’activité. Rafraîchir processus et propriétaires après toute reconnexion. Nettoyer les originaux de capture non référencés. Conserver les journaux d’exécution expurgés avec leur version et les accords encore valides jusqu’à révocation.
