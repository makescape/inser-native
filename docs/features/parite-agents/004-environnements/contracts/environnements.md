# Contrats · Préparer et vérifier les environnements

[Étude et références](../research.md) · [Données](../data-model.md) · [Règles communes](../../plan.md)

Les obligations décrites ici sont proposées pour Inser. Les appels existants sont identifiés par leur nom. Les autres opérations restent à concevoir.

- **K** — contrat déjà décrit par le Kernel, à négocier et à tester.
- **H** — garantie à valider ou à ajouter côté hôte.
- **L** — logique locale dans Inser.
- **E** — intégration à une plateforme ou à un outil tiers.

<a id="us19"></a>

## [US19](../spec.md#us19) · Racine de session · K+H

Au démarrage, vérifier `extraDirectoriesProtocol=1`. `extraDirectories` transporte des dossiers absolus validés par l’hôte. Vérifier les alias et les racines imbriquées. Montrer la liste réellement retenue et l’accès direct lorsqu’il existe. La sélection seule ne crée aucune isolation supplémentaire.

**Résultat et reprise** — Une autorisation, un diff et une publication liés à la seule tâche ne suffisent pas pour distinguer deux racines. Exiger une identité de racine vérifiée dans chaque résultat et chaque écriture ou neutraliser l’action concernée. L’absence d’un dossier secondaire ne donne aucun droit sur le principal.

[Tests de contrat](../quickstart.md#us19)

<a id="us20"></a>

## [US20](../spec.md#us20) · Action et exécution de projet · L+E

Proposer `.inser/actions.json` version 1 avec identifiant, libellé, exécutable et arguments, dossier relatif, durée maximale, dépendances et déclenchement. Reconnaître préparation, lancement, test et nettoyage. Refuser cycles, chemins hors racine et clés critiques inconnues. Sans accord lié au contenu exact, seule la lecture de la définition est permise.

**Résultat et reprise** — Le backend exécute dans le dossier vérifié et limite la sortie conservée. Un changement de commande, racine ou déclencheur annule l’accord. Journaliser le départ avant lancement et vérifier l’identité du processus avant arrêt. Après délai, annulation ou panne, invalider les dépendants et ne jamais redémarrer à l’aveugle.

[Tests de contrat](../quickstart.md#us20)

<a id="us21"></a>

## [US21](../spec.md#us21) · Aperçu de libération · K+H

Sur une tâche arrêtée, `harness_worktree_release_preview` puis `harness_worktree_release` utilisent `taskId`. Séparer fermeture explicite, arrêt des terminaux détenus, contrôle de l’état et confirmation. Distinguer une conservation motivée d’une libération effective.

**Résultat et reprise** — Le paramètre actuel ne transmet pas de version d’aperçu. Vérifier les garanties de contrôle exclusif et de conservation des changements à l’exécution. Si elles ne suffisent pas, exiger un jeton de version côté hôte et conserver le dossier entre-temps. Ne jamais substituer `harness_delete` ou une suppression directe.

[Tests de contrat](../quickstart.md#us21)

<a id="us22"></a>

## [US22](../spec.md#us22) · Adresse de serveur · L+E

Compléter `session_servers` par les observations locales macOS et conserver le chemin Windows existant. Limiter les observations aux serveurs du projet et de ses processus identifiés. Ne pas sonder de plage réseau. Une adresse d’écoute générique n’est pas à elle seule une URL de navigation.

**Résultat et reprise** — Revérifier l’appartenance au clic. Un port, un nom de dossier ou un numéro de processus réutilisé ne suffisent pas. Une attribution ambiguë reste manuelle. L’arrêt est réservé aux processus détenus par Inser, jamais à un service simplement observé.

[Tests de contrat](../quickstart.md#us22)

<a id="us23"></a>

## [US23](../spec.md#us23) · Onglet d’aperçu · E

Contrat à prototyper avec un moteur local géré hors processus. Entrées limitées à l’URL admise, aux dimensions et aux interactions de l’utilisateur dans la surface. Retour de trames, état, adresse, informations de focus et erreur qualifiés par la génération. GPUI assure le rendu du panneau sans webview.

**Résultat et reprise** — Écarter les images de navigations antérieures. Toute nouvelle origine requiert une décision. Sans isolation du profil, moteur compatible ou navigation utilisable au clavier, ouvrir uniquement le parcours externe identifié. Fermer l’onglet libère le moteur détenu, jamais le serveur de développement.

[Tests de contrat](../quickstart.md#us23)

<a id="us24"></a>

## [US24](../spec.md#us24) · Preuve web · E

Demander la sélection à la configuration de rendu de la session et vérifier la navigation avant et après acquisition. Retenir la description minimale de l’élément, les erreurs explicitement choisies et les médias revus. Proposition initiale pour une prise vidéo de 30 secondes au plus, arrêt visible et sans saisie clavier enregistrée.

**Résultat et reprise** — Masquer paramètres privés et valeurs sensibles avant conservation. Ne joindre ni cookies ni corps de requête par défaut. Si un fournisseur refuse la vidéo, proposer une image choisie et un extrait texte. Une cible disparue invalide sa géométrie. Une prise incomplète ne part jamais automatiquement.

[Tests de contrat](../quickstart.md#us24)

<a id="us25"></a>

## [US25](../spec.md#us25) · Capture de fenêtre · L+E

Ouvrir le sélecteur système après geste explicite. Exiger une identité de fenêtre valide à la capture. Appliquer recadrage et masques dans l’image finale avant de créer miniature et pièce. Le pilote de tests d’Inser reste indépendant du parcours produit.

**Résultat et reprise** — Refus, annulation ou disparition de la cible ferment la prise sans élargir la capture. Nettoyer les originaux et retirer les miniatures non référencées. Un changement de fil entre capture et ajout impose de confirmer de nouveau la destination.

[Tests de contrat](../quickstart.md#us25)

<a id="us26"></a>

## [US26](../spec.md#us26) · Réservation d’appareil virtuel · E

Déclarer séparément les adaptateurs de simulateur iOS et d’émulateur Android. Lister les outils disponibles, réserver exclusivement, démarrer si nécessaire après choix, ouvrir l’application sélectionnée, capturer et libérer. Le démarrage d’Inser ne déclenche aucune installation.

**Résultat et reprise** — Une réservation expirée impose la relecture du propriétaire et de l’état avant réemploi. Ne pas arrêter un appareil démarré par l’utilisateur, une autre session ou un autre outil. En cas d’incertitude, conserver l’appareil en fonctionnement et expliquer le blocage.

[Tests de contrat](../quickstart.md#us26)
