# Spec - Vérification des rendus

- **Slug :** orchestration-missions (vérification)
- **Date :** 2026-12-08
- **Statut :** Brouillon. Critères repris tels quels de la version d'ensemble relue par Codex le 2026-12-08 ; à reprendre une fois le [socle](spec-socle.md) approuvé.
- **Dépend de :** le [socle](spec-socle.md)
- **Numérotation :** celle de la version d'ensemble, citée par la [relecture](../../reviews/2026-12-08-codex-spec-orchestration-missions.md). Les renvois vers des critères AC-1, AC-2, AC-6, AC-7 et AC-8 visent cette ancienne version, que le socle remplace.
- **Revérification :** le 2026-12-10, contre orcharness 0.4.0 (`6d32bf80`), nouveau nom du harness alors nommé termorcharness : ce brouillon ne cite aucun chemin du harness ; rien de ce qu'il suppose du code n'a changé. La relecture de Codex porte sur la version antérieure, sous l'ancien nom.

## Objet

Faire du rendu d'un nœud un travail **vérifié** : des checks approuvés, exécutés par le harness dans un environnement isolé, et au besoin un relecteur indépendant. Sans cette spec, un nœud rendu porte « non vérifié ».

## Critères d'acceptation

- **AC-3.1** - Le harness n'exécute que des checks dont la définition est approuvée par l'utilisateur ou fournie par une politique de projet approuvée et épinglée. Un modèle ne fournit que leurs identifiants, jamais une commande.
- **AC-3.2** - Chaque check tourne sur le checkpoint figé, dans un environnement jetable : réseau coupé, secrets inaccessibles, limites de temps, de ressources et de sortie. Un refus, un délai dépassé ou une isolation indisponible retient le nœud « non vérifié ».
- **AC-3.3** - `verify: checks` exige que tous les checks nommés par le nœud soient verts. `verify: review` exige en plus un verdict conforme, rendu sur `done_when`. Chaque preuve porte le checkpoint et la révision du plan qu'elle concerne.
- **AC-3.4** - Le relecteur part d'une session neuve, en lecture seule. Il reçoit l'objectif approuvé, `done_when`, le diff figé et les preuves collectées par le harness, et non le fil ou les réponses du travailleur.
- **AC-3.5** - Le verdict passe par l'outil `verdict` : `pass` ou `fail`, avec des constats (fichier, ligne, gravité). Aucun texte libre n'est interprété. Le fournisseur et le modèle du relecteur sont journalisés.
- **AC-3.6** - Envoyer un diff à un autre fournisseur que celui du travailleur demande une autorisation de l'utilisateur, donnée par projet. La relecture croisée est une option, pas le défaut.
- **AC-3.7** - Un check rouge ou un verdict `fail` renvoie les constats au même travailleur : 2 corrections au plus, journalisées. La boucle s'arrête aussi quand une correction ne change pas le checkpoint.
- **AC-3.8** - Le relecteur est borné : 60 s pour démarrer, 5 minutes d'inactivité, 15 minutes au total, réglables. Un dépassement, ou un relecteur qui ne démarre pas, arrête son arbre de processus et retient le nœud « non vérifié ».
- **AC-3.9** - Quand tous les nœuds sont intégrés, une seule relecture indépendante confronte le candidat entier à l'objectif de la mission. Un verdict `fail` retient la mission avec ses constats, sans boucle automatique.

## Points connus à reprendre

- La politique de vérification entière doit être épinglée dans la révision du plan et jointe à chaque preuve (AC-3.3).
- `done_when` doit être relié à un check ou à un verdict nommé, pour qu'un critère ait un oracle (AC-3.3).
- Le contrôle final (AC-3.9) porte sur un candidat : il appartient à l'[intégration](spec-integration.md) et doit être borné comme le relecteur.
- Le résultat attendu de chaque sonde de check hostile reste à écrire.
- Où vivent les définitions de checks approuvées d'un projet : dans le dépôt, dans les réglages du harness, ou les deux ?
- L'état « rendu » du socle devient « en vérification », puis « accepté » : le tableau des transitions du socle est à étendre, pas à réécrire.
