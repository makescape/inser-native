# Continuer en arrière-plan sur Mac

Dans **Réglages › Application**, section **Continuer après la fermeture**, choisis **Continuer**. Le service local garde alors les tours du profil Kernel en cours après la fermeture d’Inser. Les demandes de décision attendent ton retour.

Si le Kernel est encore lié à la fenêtre, le choix prend effet après son arrêt : attends la fin des tours, quitte Inser puis rouvre-le. À son ouverture, Inser démarre le service, ou rejoint celui qui tourne. Après un redémarrage du Mac, il faut donc ouvrir Inser une fois, en mode Agents : aucun élément n'est ajouté à l'ouverture de session de macOS.

Si tu arrêtes le service toi-même, il reste arrêté, même après une relance d'Inser. Choisis **Démarrer le service en arrière-plan** dans la même section, ou **Démarrer** dans Réglages › Planifications. Choisir de nouveau **Continuer** rend aussi le démarrage à l'ouverture. **S'arrêter avec Inser** relance aussitôt le harness de la fenêtre.

## Utiliser deux fenêtres

Une seule fenêtre a la main sur le profil. En **Consultation seule**, tu peux suivre les fils et lire les plans. Quand l’autre fenêtre libère le profil, choisis **Prendre la main**. Inser relit les droits et la file avant de permettre un envoi. Pour une correction de PR retenue, choisis **Préparer de nouveau**, puis vérifie la révision et confirme l’envoi.

Si le même plan est ouvert dans les deux fenêtres, seule celle qui a la main enregistre la note et décide. Après une prise de main, la note enregistrée par l’autre fenêtre est relue et peut partir avec ta décision. Si l’autre fenêtre avait déjà décidé, tu peux renvoyer la même décision avec la même note sans risque : le Kernel ne démarre qu’un tour. Il refuse une décision différente. La carte affiche alors **Décision non confirmée**, puis suit le journal.

## Reprendre après un arrêt

1. Si le service s’arrête pendant qu’Inser est ouvert, la barre de titre affiche **Harness arrêté**. **Relancer** tente de se reconnecter. Si le service ne tourne plus, l’essai est refusé : ouvre **Réglages › Application**, ou choisis **Ouvrir les réglages du service** dans le diagnostic, puis **Démarrer le service en arrière-plan**. Une fenêtre en consultation seule ne démarre pas le service à ta place.
2. Reconnecte chaque fenêtre avec **Relancer** ou **Réessayer** et attends la fin de la relecture. Si elle échoue, corrige le problème indiqué puis réessaie. Une fenêtre en consultation seule garde ce rôle.
3. Si une commande était en cours, la section du service indique qu’elle a peut-être pris effet. Elle n’est pas renvoyée. Compare-la aux fils et à leurs journaux pour savoir ce qui a déjà été exécuté. Tant que cette vérification reste en attente, Inser refuse d’envoyer dans un fil existant, de mettre un message en file et de supprimer une session avec des messages en file, y compris dans un projet. Les files d’attente ne sont pas affichées pendant ce temps.
4. Dans la fenêtre qui a la main, choisis **J’ai vérifié ces commandes**. Inser relit la file sans renvoyer les commandes incertaines. Les files reviennent, suspendues : **Reprendre** les relance. Vérifie le résultat dans le fil avant de décider d’un nouvel envoi.

## Limites connues

- Une fenêtre en consultation seule ne voit une session créée par l’autre fenêtre qu’après s’être reconnectée.
- En consultation seule, épingler, renommer ou archiver une session réécrit le catalogue des sessions depuis la copie de la fenêtre et peut effacer un changement enregistré entre-temps par l’autre. Prends d’abord la main.
- En consultation seule, la page **Réglages › Application** garde l’état lu à son ouverture, y compris l’avis **Consultation seule** après une prise de main : **Actualiser l’état de l’hôte** la met à jour.
- En consultation seule, un plan proposé dans un fil passé en mode Plan après son ouverture peut ne pas s’afficher avant une reconnexion.
- Après un arrêt du service, reconnecte la fenêtre qui a la main et retrouve le plan en attente. Si le Kernel permet de décider en veille, sa carte permet d’approuver le plan ou de demander une révision sans consigne préalable. En consultation seule, la carte reste en lecture seule.
- Une fenêtre ouverte alors que le service était arrêté, et qui ne s’y est jamais rattachée, n’est pas en consultation seule : si une autre fenêtre démarre ensuite le service, la première peut encore enregistrer des réglages partagés jusqu’à son propre rattachement.
- Tant qu’une fenêtre a perdu sa liaison avec le service, elle n’enregistre ni la préférence du moteur d’aperçu ni la file. Reconnecte-la, ou reviens au mode lié.
- Une file laissée sous Bash par une version antérieure à la marque `bash` peut bloquer le rattachement. Reviens en mode lié, choisis Bash et récupère les messages par **Modifier** avant de te rattacher.
- La révocation du droit d’écriture au moment où une écriture locale est déjà engagée ne garantit pas son interruption.
- Si un fichier de plan est illisible au changement de rôle, la reprise reste bloquée. Rétablis le fichier puis réessaie.
- Une note de plan nettoyée après une décision peut réapparaître à une prise de main si le journal de la session a dépassé 500 événements depuis.
- Le service garde les tours, pas l’[accès d’une autre copie d’Inser](rattachement-agents.md#transport-local) : celui-ci s’arrête avec la fenêtre et reprend à sa réouverture. Une fenêtre en consultation seule laisse lire ses fils, mais pas répondre à ses demandes.
