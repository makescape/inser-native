# Recette mobile · US45

[DEV-INS-69](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-69) · [Spécification mobile](../docs/features/parite-agents/008-distance-partage/spec.md#us45) · [Contrat](../docs/features/parite-agents/008-distance-partage/contracts/partage.md#us45) · [Campagne complète](README.md)

L’hôte distant [DEV-INS-68](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-68) et les décisions [DEV-INS-60](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-60) restent les deux prérequis du méga-ticket. Les trente cas ci-dessous rendent les sous-tickets vérifiables. Utiliser les mêmes données synthétiques sur tous les formats. Les instructions et les résultats attendus correspondent aux critères enregistrés dans OpenTrack.

| Code | Ticket | Livrable | Dépend de |
|---|---|---|---|
| MOB-01 | [DEV-INS-73](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-73) | Versionner le contrat mobile et simuler deux hôtes | Contrat simulé |
| MOB-02 | [DEV-INS-74](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-74) | Associer un appareil et gérer ses droits depuis le poste | MOB-01, [DEV-INS-68](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-68) |
| MOB-03 | [DEV-INS-75](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-75) | Livrer le client installable iPhone et iPad | MOB-01 |
| MOB-04 | [DEV-INS-76](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-76) | Livrer le client Android sur téléphone et tablette | MOB-01 |
| MOB-05 | [DEV-INS-77](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-77) | Retrouver les sessions et suivre le fil du bon hôte | MOB-02, MOB-03, MOB-04 |
| MOB-06 | [DEV-INS-78](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-78) | Écrire, conserver un brouillon et réconcilier un envoi incertain | MOB-05 |
| MOB-07 | [DEV-INS-79](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-79) | Relire le diff et répondre une seule fois à une demande | MOB-05, [DEV-INS-60](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-60) |
| MOB-08 | [DEV-INS-80](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-80) | Ouvrir des notifications confidentielles sur la bonne demande | MOB-05, [DEV-INS-60](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-60) |
| MOB-09 | [DEV-INS-81](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-81) | Reprendre après coupure et appliquer la révocation sur tous les appareils | MOB-06, MOB-07, MOB-08 |
| MOB-10 | [DEV-INS-82](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-82) | Valider le parcours complet sur iPhone, iPad et Android | MOB-09 |

## Préparation

- Créer deux hôtes de test A et B de même nom, un projet et un fil homonymes sur chacun, un compte distinct et deux appareils associés avec des droits différents. Choisir deux textes témoins inoffensifs pour détecter les mélanges. Consigner le nombre de tours et de décisions avant chaque cas.
- Préparer une demande ouverte sur B avec un diff court, une autre expirée et une troisième dont la révision change. Prévoir des états reproductibles de retard, répétition, coupure, redémarrage, refus de notification et révocation. Réinitialiser les données de test entre les variantes.
- Exécuter les cas communs sur iPhone, iPad, téléphone Android et tablette Android. MOB-03 cible les deux formats Apple, MOB-04 les deux formats Android. Documenter les résultats FR et EN pour chaque ligne. Pour chaque preuve, indiquer matériel ou simulateur, version du système, versions du client et de l’hôte, instant et périmètre de l’autorisation. Qualifier séparément les notifications livrées sur appareil et les événements injectés en test.
- Utiliser exclusivement des cibles et comptes de recette autorisés. Retirer les inscriptions et associations de test après contrôle. Ne pas modifier les appareils personnels, diffuser de build ni exposer de traces privées.

## Parcours à vérifier

### MOB-01 · Versionner le contrat mobile et simuler deux hôtes

[DEV-INS-73](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-73) · AC-45.1 à AC-45.3 · T234 et T235

En tant que développeur des clients mobiles, je veux un contrat commun stable pour tester téléphone et tablette avant de leur confier une décision réelle.

Définir l’identité hôte, projet, session, tour, demande et révision, le curseur du journal, les capacités et les erreurs. Prévoir une lecture bornée et un reçu consultable après perte de réponse. Le poste reste la source de vérité. Les appareils consomment une projection limitée au périmètre accordé.

| Identifiant | Situation, action et résultat attendu |
|---|---|
| MOB-01.1 | Étant donné deux hôtes A et B aux noms identiques, quand le client ouvre le fil de B, alors seules les données de B autorisées pour cet appareil sont présentes. |
| MOB-01.2 | Étant donné une version incompatible ou une capacité absente, quand le client demande une action, alors l’état dégradé est explicite et aucune écriture ne part. |
| MOB-01.3 | Étant donné une page répétée ou un trou de journal, quand le client reprend son curseur, alors il déduplique ou relit un instantané et retrouve une seule demande active. |

**Preuve de sortie** — Les deux clients décodent le même jeu de données et retrouvent les mêmes identités et décisions après coupure, sans croisement d’hôtes.

### MOB-02 · Associer un appareil et gérer ses droits depuis le poste

[DEV-INS-74](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-74) · AC-45.1 et AC-45.3 · T235 et T239

En tant que propriétaire du poste, je veux choisir à quels hôtes, projets et actions chaque appareil a accès et pouvoir le retirer sans arrêter mon travail.

Réutiliser l’identité et les autorisations de l’hôte US44. Afficher l’appareil, la portée, la dernière synchronisation et la révocation. L’association mobile n’accorde aucune extension automatique des droits.

| Identifiant | Situation, action et résultat attendu |
|---|---|
| MOB-02.1 | Étant donné deux projets et deux appareils, quand j’associe le premier en lecture seule au projet B, alors B seul est visible et les commandes de mutation sont refusées par l’hôte. |
| MOB-02.2 | Étant donné une invitation expirée, déjà consommée ou annulée, quand un client tente de la réutiliser, alors le rattachement échoue et aucun appareil supplémentaire n’apparaît. |
| MOB-02.3 | Étant donné deux appareils associés, quand je retire l’un depuis le poste, alors ses requêtes sont refusées, l’autre reste actif et les sessions de l’hôte continuent. |

**Preuve de sortie** — Après révocation, l’appareil retiré ne reçoit plus aucune donnée de l’hôte. L’autre retrouve la même session en cours.

### MOB-03 · Livrer le client installable iPhone et iPad

[DEV-INS-75](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-75) · FR-045 et AC-45.3 · T237

En tant qu’utilisatrice iPhone ou iPad, je veux lancer le compagnon Inser, choisir un hôte et retrouver mes sessions dans une interface adaptée à la taille de l’écran.

Préparer le client iOS et iPadOS, son démarrage et le raccordement des vues au contrat simulé. Distinguer appareil non associé, chargement, liste vide, contenu disponible, refus et hôte indisponible. L’association réelle reste couverte par MOB-02.

| Identifiant | Situation, action et résultat attendu |
|---|---|
| MOB-03.1 | Étant donné une installation vierge sur iPhone puis iPad, quand j’ouvre le compagnon, alors l’état d’association proposé est explicite et aucun projet privé n’apparaît. |
| MOB-03.2 | Étant donné une session sélectionnée, quand je pivote la tablette, passe en fenêtre étroite ou reviens du second plan, alors je retrouve le bon hôte et le même fil sans dupliquer l’écran. |
| MOB-03.3 | Étant donné la taille de texte agrandie et VoiceOver, quand je parcours les vues en français puis en anglais, alors titres, actions et erreurs sont lisibles et le focus suit l’ordre attendu. |

**Preuve de sortie** — Une installation et une relance sur iPhone et iPad préservent la sélection autorisée, avec une preuve visuelle sur chaque format.

### MOB-04 · Livrer le client Android sur téléphone et tablette

[DEV-INS-76](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-76) · FR-045 et AC-45.3 · T238

En tant qu’utilisateur Android, je veux retrouver le compagnon Inser sur téléphone et tablette et conserver ma position quand le système recrée l’écran.

Préparer le client Android, la navigation et la reprise d’activité avec le même jeu de données qu’Apple. Prévoir retour système, changement de configuration, mémoire libérée et reprise après interruption.

| Identifiant | Situation, action et résultat attendu |
|---|---|
| MOB-04.1 | Étant donné une installation vierge sur téléphone puis tablette, quand je lance l’application sans association, alors l’écran de départ ne contient aucune donnée d’un autre profil. |
| MOB-04.2 | Étant donné un fil actif sur B, quand je pivote, passe en multi-fenêtre puis relance après recréation de l’activité, alors le fil de B est relu sans déclencher de tour et le retour système reste cohérent. |
| MOB-04.3 | Étant donné TalkBack et une grande taille de police, quand je parcours la liste et les erreurs en français puis en anglais, alors les commandes restent lisibles, ordonnées et identifiables. |

**Preuve de sortie** — Les deux formats Android présentent les mêmes destinations autorisées après recréation de l’activité, sans requête d’écriture spontanée.

### MOB-05 · Retrouver les sessions et suivre le fil du bon hôte

[DEV-INS-77](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-77) · FR-045 et AC-45.1 à AC-45.3 · T235, T237 et T238

En tant que responsable en déplacement, je veux distinguer mes machines, lire un fil long et suivre l’activité sans mélanger deux sessions homonymes.

Afficher la liste filtrée, l’activité, la date de synchronisation et le fil paginé. Rattraper le journal après veille, dédupliquer les événements et revalider la permission de lecture. L’historique incomplet doit être visible.

| Identifiant | Situation, action et résultat attendu |
|---|---|
| MOB-05.1 | Étant donné deux projets au même nom, quand j’ouvre B pendant que la réponse de A arrive en retard, alors le fil, les indicateurs et le compteur restent ceux de B. |
| MOB-05.2 | Étant donné un fil de plusieurs pages, quand deux événements sont répétés puis un curseur devient invalide, alors une resynchronisation bornée retrouve le bon ordre et aucune ligne en double. |
| MOB-05.3 | Étant donné un hôte devenu inaccessible, quand je rouvre l’application, alors l’état hors ligne et la date du dernier état autorisé sont visibles, sans bascule vers une autre machine. |

**Preuve de sortie** — Les deux clients et le poste convergent vers le même fil sur l’hôte voulu, sans fuite de contenu d’une autre session.

### MOB-06 · Écrire, conserver un brouillon et réconcilier un envoi incertain

[DEV-INS-78](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-78) · FR-045 et AC-45.2 · T234, T235, T237 et T238

En tant que développeuse en déplacement, je veux préparer une réponse sans réseau puis choisir de l’envoyer au bon fil, sans provoquer de tour en double.

Séparer texte de brouillon, envoi de message et décision d’autorisation. Qualifier le brouillon par compte, appareil, hôte, projet et session. Revalider la cible et les droits en ligne. Relire le reçu ou le journal avant de permettre une nouvelle tentative.

| Identifiant | Situation, action et résultat attendu |
|---|---|
| MOB-06.1 | Étant donné un brouillon hors ligne sur B, quand je ferme puis rouvre l’application et retrouve le réseau, alors le texte appartient toujours à B et rien ne part sans mon action. |
| MOB-06.2 | Étant donné un double appui puis une perte de réponse après admission, quand je retrouve le fil, alors le reçu existant est reconnu et un seul tour apparaît sur le poste. |
| MOB-06.3 | Étant donné un changement de compte, de session ou de droit pendant la rédaction, quand je tente d’envoyer, alors l’action est refusée ou revalidée explicitement et le texte reste inaccessible à l’autre compte. |

**Preuve de sortie** — Après interruption, une seule admission est constatée pour l’envoi confirmé et zéro pour le brouillon hors ligne.

### MOB-07 · Relire le diff et répondre une seule fois à une demande

[DEV-INS-79](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-79) · AC-45.1 et AC-45.2 · T234 à T238

En tant que responsable, je veux relire la modification demandée et autoriser ou refuser une action ponctuelle en connaissant son contexte exact.

Afficher le projet, l’hôte, la session, le tour, l’effet, la portée et la révision. Conditionner la réponse à la demande encore ouverte côté hôte. Aucun accord en file hors ligne. Un diff incomplet pour une décision sensible interdit de confirmer.

| Identifiant | Situation, action et résultat attendu |
|---|---|
| MOB-07.1 | Étant donné un diff complet et une demande valide sur B, quand je relis puis confirme une réponse ponctuelle, alors un reçu relie l’effet à la révision relue et la demande disparaît aussi du Board. |
| MOB-07.2 | Étant donné une révision changée, un diff tronqué ou une demande déjà résolue sur le poste, quand je confirme, alors l’hôte n’applique aucun nouvel accord et le client présente l’état actualisé. |
| MOB-07.3 | Étant donné deux appareils répondant simultanément ou un accusé perdu, quand les clients se reconnectent, alors une seule décision est appliquée, les deux appareils affichent le résultat et rien ne se rejoue. |

**Preuve de sortie** — Une demande possède un résultat unique visible sur tous les clients. Aucune confirmation périmée ou hors connexion ne produit d’effet.

### MOB-08 · Ouvrir des notifications confidentielles sur la bonne demande

[DEV-INS-80](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-80) · AC-45.1 et AC-45.3 · T235 à T239

En tant qu’utilisatrice, je veux être prévenue d’une décision en attente sans exposer de code ni de nom de projet sur mon écran verrouillé.

Notifier l’appareil autorisé avec une référence opaque. Recharger la demande depuis l’hôte à l’ouverture. Gérer refus de permission, répétitions, alertes tardives, déconnexion, retrait et renouvellement d’inscription. Prévoir un chemin complet depuis la liste sans notification.

| Identifiant | Situation, action et résultat attendu |
|---|---|
| MOB-08.1 | Étant donné un appareil verrouillé, quand une alerte est livrée, alors le contenu affiché et le message de transport ne contiennent ni chemin, texte du fil, extrait du diff, intitulé privé ni secret. |
| MOB-08.2 | Étant donné une alerte dupliquée ou ancienne, quand je l’ouvre, alors le client relit la demande et montre sa résolution ou son expiration sans exécuter d’action. |
| MOB-08.3 | Étant donné un appareil ayant refusé les notifications ou perdu son autorisation, quand une demande arrive, alors un client toujours autorisé peut la consulter par la liste et un client révoqué ne reçoit plus de nouvelle alerte. |

**Preuve de sortie** — Aucun extrait privé dans les alertes et aucune action à leur ouverture. La liste reste fonctionnelle sans notification.

### MOB-09 · Reprendre après coupure et appliquer la révocation sur tous les appareils

[DEV-INS-81](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-81) · AC-45.1 à AC-45.3 · T234 à T239

En tant que propriétaire d’un appareil perdu, je veux arrêter son accès au prochain contact et maintenir la continuité du travail sur mes autres appareils.

Réconcilier le compte, les droits et le curseur avant de reprendre une session. Fermer les flux révoqués, annuler les abonnements et retirer les données privées du client à la prochaine communication. Une copie entièrement déconnectée ne peut pas être effacée à distance de façon garantie.

| Identifiant | Situation, action et résultat attendu |
|---|---|
| MOB-09.1 | Étant donné un téléphone en veille et une réponse faite sur le poste, quand l’application revient en ligne, alors la demande disparaît et aucune ancienne intention ne repart. |
| MOB-09.2 | Étant donné un appareil révoqué pendant une coupure, quand le client retrouve le réseau, alors les données privées sont purgées au contact, les flux et notifications privés cessent et les requêtes sont refusées. |
| MOB-09.3 | Étant donné une interruption pendant le retrait puis une nouvelle association avec un autre compte, quand les clients redémarrent, alors aucun brouillon, reçu ou extrait du premier compte ne réapparaît et l’appareil resté autorisé continue. |

**Preuve de sortie** — Zéro action rejouée, zéro nouvelle donnée délivrée à l’appareil révoqué et aucune interruption du travail des autres appareils.

### MOB-10 · Valider le parcours complet sur iPhone, iPad et Android

[DEV-INS-82](https://opentrack.pulseview.app/o/kilwir/tracker/issue/DEV-INS-82) · SC-045 et AC-45.1 à AC-45.3 · T234 à T239

En tant que responsable de la livraison mobile, je veux des preuves comparables sur chaque format pour décider si le parcours complet peut être proposé.

Exécuter le parcours association, liste, fil, saisie, diff, décision, notification, reconnexion et révocation sur iPhone, iPad, téléphone Android et tablette Android. Distinguer simulateur, émulateur, appareil physique et service de notification de test.

| Identifiant | Situation, action et résultat attendu |
|---|---|
| MOB-10.1 | Étant donné une candidate identifiée par plateforme et un hôte identifié, quand je rejoue les parcours MOB-01 à MOB-09 dans les deux langues, alors chaque cas a un résultat et une preuve par format, y compris les refus. |
| MOB-10.2 | Étant donné la taille de texte agrandie et l’assistance vocale, quand je parcours liste, fil, diff et décision en portrait et paysage, alors aucune action essentielle n’est inaccessible et le focus revient à l’élément attendu. |
| MOB-10.3 | Étant donné une course poste contre mobile, un réseau perdu et un appareil révoqué, quand je rapproche les journaux, alors je vérifie une seule décision, zéro ordre différé, zéro extrait privé sur écran verrouillé et aucune nouvelle donnée après retrait. |

**Preuve de sortie** — Le parent US45 n’est éligible à la clôture qu’avec les preuves de ses trois critères sur tous les formats requis et aucune régression ouverte sur ces parcours.

## Rapprochement final

Relire le reçu sur l’hôte puis sur les deux appareils. Réconcilier la dernière révision affichée, l’unicité des effets et les dates de perte de droits. Joindre une synthèse expurgée à la recette de l’US45. Maintenir le parent ouvert si une plateforme manque, si une action hors ligne est rejouée ou si le même effet est admis deux fois. Une preuve peut couvrir plusieurs cas si elle permet d’identifier précisément chaque observation.

**Repères du comparatif** — [T3 Code](https://t3.codes/docs/mobile-notifications) · [Synara](https://www.trysynara.com/docs/features/remote-connections) · [Paradev](https://docs.paradev.com/mobile).
