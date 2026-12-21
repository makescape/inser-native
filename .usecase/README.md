# QA-AZ · Rejouer Inser de bout en bout

[DEV-INS-83](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-83) · [Parcours du poste et du harness](parcours.md) · [Mobile](mobile.md) · [Critères SDD](../docs/features/parite-agents/analyse.md) · [Lanceur E2E](../e2e/README.md) · [Prompt d’exécution](../docs/prompts/inser-opentrack.md)

Ouvrir une campagne pour la référence, puis une autre pour chaque candidate à vérifier. Le registre produit une liste de contrôles, conserve les résultats et détecte les preuves manquantes. Les tests applicatifs sont exécutés séparément. Le coordinateur est le seul rédacteur du registre. Les agents lui remettent leurs résultats et leurs pièces dans leurs dossiers de relais.

## Inventaire de départ

| Ensemble | Volume | Lecture du résultat |
|---|---|---|
| Poste et harness | 60 parcours, 112 entrées par cible | Mac et Windows selon la fonctionnalité, Ubuntu pour le harness Linux. |
| Mobile | 30 critères, 108 entrées par format | Les cas partagés visent quatre formats. MOB-03 vise iPhone et iPad, MOB-04 téléphone et tablette Android. Inclure les observations FR et EN dans la preuve. |
| Parité Agents | 144 AC et 48 SC | Les AC valident un comportement précis. Le SC demande une recette indépendante de l’US. Relire le périmètre et les plateformes du ticket. |
| E2E | 33 scénarios simulés et 12 réels lors de la préparation | L’inventaire réel est lu depuis le lanceur. Sa sélection dépend du contenu du worktree. |

Total initial de **457 entrées à qualifier**. Les mêmes gestes peuvent satisfaire plusieurs exigences. Dans ce cas, la preuve doit identifier et étayer chaque résultat. Les contrôles de régression de DEV-INS-4 ne rouvrent pas le ticket.

## Démarrer depuis la racine du dépôt

1. Vérifier la révision, les changements locaux, les scénarios non suivis et les paquets de test. Utiliser uniquement des profils jetables, des projets synthétiques et des hôtes de recette autorisés. Relire les [règles du dépôt](../CONTRACTS.md) et les [limites du produit](../PRODUCT.md).
2. Préparer hors du dépôt un manifeste texte expurgé de la candidate. Inclure les SHA des bases, les empreintes des patches et fichiers ajoutés, les cibles, versions et empreintes des binaires testés avec leurs configurations. Désigner ce fichier par la variable `manifeste`. Choisir un identifiant de campagne neuf dans `campagne`, par exemple `reference-01`. Le candidat transmis au registre est l’empreinte de ce manifeste. Conserver le manifeste original en lieu sûr.
3. Vérifier les sources et créer un registre vierge. Ces commandes sont destinées au shell du Mac.

```sh
bun test ./.usecase/registre.test.ts
bun .usecase/registre.ts plan
bun e2e/run.ts liste
empreinte=$(shasum -a 256 "${manifeste:?Indiquer le manifeste}" | awk '{print $1}')
bun .usecase/registre.ts nouveau "${campagne:?Choisir une campagne}" "$empreinte"
```

Le résultat est `.usecase/resultats/<campagne>/registre.json` avec toutes les entrées à `a_jouer` et un dossier `preuves/` vide. L’identifiant accepte lettres non accentuées, chiffres, tirets et traits de soulignement et commence par une lettre ou un chiffre. Une nouvelle création avec le même nom est refusée. Pour reprendre, rouvrir le registre existant et utiliser la commande `verifier`. Si le plan ou le manifeste a changé, conserver la campagne précédente et créer une nouvelle campagne.

## Exécuter

Commencer par le test précis du ticket et enregistrer le résultat de départ. Après correction, vérifier le refus, la reprise, l’effet unique, puis les régressions et la candidate intégrée. Réserver les écrans et le presse-papiers à une seule campagne à la fois.

```sh
make check-mvp
cargo clippy --workspace --all-targets --locked
bun e2e/run.ts lance --harness simulé --filtre '^(?:B(?!07)|M|D(?!05)|T|P)[0-9]'
```

- Le filtre retire B07 et D05 qui utilisent le presse-papiers. Les rejouer séparément sur une session de test dédiée avec `bun e2e/run.ts lance --harness simulé --filtre '^(B07|D05)-'`. Revoir la liste des actions d’hôte à chaque ajout. Employer le lanceur du projet sur son instance de recette. Aucune saisie injectée sur le bureau personnel.
- Relire `e2e/results/<horodatage>/resume.md`, `resultats.json` et les captures. Un échec attendu, un filtre vide, un arrêt incertain ou une erreur du lanceur restent à qualifier. Une sortie de processus réussie ne valide pas tous les scénarios.
- Sur Mac Apple Silicon, `make check-kernel` utilise le paquet réel avec un moteur local déterministe. Suivre la [recette des paquets](../docs/reviews/2026-12-15-revue-opentrack-inser.md#recette-paquets-mac), la [procédure de distribution](../RELEASE.md) et la [stratégie Kernel et Bash](../docs/features/parite-agents/plan.md#decision-harness). Ne jamais remplacer le paquet de l’utilisateur.
- Avant `bun e2e/run.ts lance --harness réel`, vérifier chaque scénario, le profil effectif, le compte de recette, les accès et le quota autorisés. Cibler les parcours autorisés avec `--filtre` si nécessaire. Aucun essai fournisseur, message extérieur, déploiement, publication ou achat implicite.
- Exécuter les parcours du poste, les essais indépendants des `quickstart.md` et les cas mobiles. Inclure vues, clavier, accessibilité, refus, erreurs, pannes simulées puis réelles si requises, concurrence et restauration. Noter toute cible non accessible comme bloquée. Préserver les données de départ jusqu’à la fin des vérifications.

## Renseigner et vérifier

Dans chaque ligne du JSON, modifier uniquement `etat`, `observation` et `preuve`.

| Champ | Valeurs et exigences |
|---|---|
| `etat` | `a_jouer`, `reussi`, `echec` ou `bloque`. Une cible non vérifiée reste ouverte. |
| `observation` | Obligatoire dès qu’un résultat est renseigné. Préciser le comportement vu, l’écart ou le blocage, son identifiant et la prochaine action si nécessaire. |
| `preuve` | Nom simple d’un fichier local non vide de `preuves/` au format .md, .txt ou .json, jusqu’à 2 Mo. Obligatoire pour un succès. Exemple de nom, `editeur-mac.md`. |

Chaque fichier de preuve mentionne le SHA-256 du manifeste et chaque clé exacte `id@cible` comme mot isolé, par exemple `EDT-03@Mac`, `MOB-07.2@iPad`, `AC-01.1@US01` ou `E2E-B01@simulé`. Inscrire aussi le système, la version, les préconditions, l’heure, les commandes, les observations, les mesures et les références locales aux captures expurgées. Distinguer une simulation, un vrai daemon, un fournisseur réel, un émulateur et un appareil physique. Les données sous `resultats/` ne sont pas destinées à Git.

```sh
empreinte=$(shasum -a 256 "${manifeste:?Indiquer le manifeste}" | awk '{print $1}')
bun .usecase/registre.ts verifier "${campagne:?Indiquer la campagne}" "$empreinte"
```

- **Code 0** — Registre complet pour cette empreinte, avec références de preuves présentes. Examiner aussi leur contenu. Le programme ne peut pas attester à lui seul le comportement de l’application.
- **Code 1** — Campagne incomplète, bloquée ou en échec. Conserver les résultats, corriger ou documenter les écarts et reprendre.
- **Code 2** — Commande, identifiant, fichier, source ou preuve invalide. Examiner le diagnostic avant toute reprise.

Rapprocher le bilan des AC, SC, tickets et livrables par cible. Signaler les limites et les observations impossibles à reproduire. Le registre ne contacte pas OpenTrack et ne clôture aucun ticket.
