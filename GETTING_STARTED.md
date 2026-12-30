# Inser · Getting started / Premiers pas

## English

### Open a project on an Apple silicon Mac

1. Install Inser with the [signed catalog installer](docs/installation-commande.md). Stop
   if macOS cannot verify a downloaded app. To build a preview yourself, follow
   [Local preview](README.md#local-preview) and open the resulting `Inser.app` from its
   build folder. Leave any installed app in place.
2. Select **Editor → File → Open Folder…**. Pick a test folder and open a text file.
   Change one line, save with ⌘S, then reopen the file to check it. Local editing works
   without an AI account. Use **Settings → Appearance → Language** to change languages,
   then restart Inser.
3. If another program changed the file, select **Compare** in the alert. The read-only
   snapshot shows the disk version and your unsaved edits. Refresh to compare again.
   Select **Open file** to return to the alert. **Reload from disk**
   replaces your edits. **Keep my version** keeps the buffer. Save again to replace the
   version you reviewed or recreate a deleted file.

### Try one agent

1. Switch to **Agents**. The Mac preview bundles Kernel and Bash. Other builds
   verify a [specific Orcharness package](README.md#the-agents-harness) before use.
   For a manual installation, match the version, platform and checksum in the
   [package list](RELEASE.md#kernel-orcharness-épinglé).
   If you are upgrading, Inser keeps your existing working package. Older
   packages, Kernel and Bash can show different session lists. Before changing
   packages, finish active tasks, back up your profile and keep the previous
   package. If a conversation seems missing, check the selected package first.
2. Choose **Codex** in **Settings → Agents**. Install the command-line tool if needed,
   then sign in to the intended ChatGPT account. Check the engine, account, model,
   permissions and project before sending. A provider subscription or API usage may
   cost money. A missing program or signed-out account can prevent a new session
   from starting. Your draft stays in the composer while you finish setup.
   On macOS, the Bash host looks for tools in the inherited `PATH`, then in
   common installation folders such as `~/.local/bin` and `/opt/homebrew/bin`,
   even when you open Inser from Finder.
3. Start with a copy of a project you can share. Ask the agent to explain a file
   without changing it. Use **Plan** for a read-only first turn when available.
   **Auto can write ordinary project files without a prompt.** For actions that do
   require approval, review the proposed change and decline unwanted actions.
   Stopping a session leaves completed edits in place. If delivery is uncertain,
   check the thread before resending.
4. On a Mac you can dictate your message. Press the microphone next to Send or **⇧⌘D**.
   The first time, Inser helps you download a speech model (707 MB) and pick a
   microphone. macOS then asks whether **Inser Voice** may use it. The button becomes Stop while it
   listens: press it again, and the text lands in your draft for review. **Esc**
   discards the recording; the agent keeps working. Pressing Send while listening
   finishes, then sends. If you change the draft, its project or its engine before the
   text arrives, nothing is sent and the text waits for your review. Your voice is turned
   into text on your Mac and never leaves it. Inser Voice is a separate program: the commands your agents run don't get the
   microphone. Hold **⇧⌘D** to talk and let go to finish. **Settings → Voice** has the
   other choices: speech model (64, each with its measured accuracy and speed), language,
   translation to English, microphones in order of preference with a test, your
   dictionary and one per project, hardware and memory. **Clean up the text**, off at
   first, has Claude or Codex fix punctuation, lists and corrections: the text, never
   your voice, is sent to that model and uses that account's quota.
5. On a Mac, Inser can read replies aloud. Turn on **Settings → Voice → Read with**,
   then press the speaker beside Copy. A bar above your draft pauses, changes the speed
   or stops. The voices are those of your Mac; nothing is sent.

### Data, recovery and support

- The engine can send prompts, attachments and project context to its provider.
  Leave secrets out. Check any configured provider fallbacks. If Inser suggests a new
  account after a quota refusal, review the destination before confirming.
- The Mac preview stores data in `~/Library/Application Support/dev.inser.app.preview`.
  The installed app uses `~/Library/Application Support/dev.inser.app`.
  Drafts, attachments and queued messages are stored under `agents/compose`,
  Kernel data under `orcharness` and Bash data under `orcharness-bash`.
  Use the queue controls to remove pending messages. If Inser pauses a queue
  during recovery, review the thread and the destination before resuming.
  Before resetting the profile, quit Inser, back up your work and move the profile
  to a private location. Keep it until you have checked the new profile. This folder
  may be shared with a previous version. Moving it does not erase provider records
  or credentials managed by external tools.
- Build the next preview in a fresh directory. On a distribution build, use
  **Inser → Check for Updates…**. Save changes and finish running tasks before
  restarting. Keep the profile and any `Inser.app.swap.*` folders if interrupted.
- Some SSH servers cannot replace files safely. Save a separate local
  copy if a remote save is refused. Multi-file language server edits can be refused.
- **Help → Report an Issue…** opens the [public issue tracker](https://github.com/makescape/inser-native/issues/new).
  Include your Inser build, macOS version, channel, engine, steps, expected result and
  actual result. Review any copied diagnostic summary. Remove private names, paths,
  logs, screenshots of projects and credentials before posting.

## Français

### Ouvrir un projet sur un Mac avec puce Apple

1. Installez Inser par [le catalogue signé](docs/installation-commande.md). Si macOS ne peut
   pas vérifier une application téléchargée, arrêtez l’installation. Pour essayer votre
   propre compilation, [compilez la préversion](README.md#local-preview) et ouvrez
   `Inser.app` dans le dossier de compilation. Gardez l’application installée.
2. Pour passer en français, choisissez **Settings → Appearance → Language → Français**
   puis relancez Inser. Dans **Editor**, choisissez **Fichier → Ouvrir un dossier…**.
   Ouvrez un fichier texte de test, modifiez une ligne, enregistrez avec ⌘S et
   rouvrez-le pour vérifier. L’édition locale fonctionne sans compte d’IA.
3. Si le fichier change sur le disque, cliquez sur **Comparer** dans l’alerte.
   La capture en lecture seule montre la version du disque et vos modifications.
   Actualisez-la pour refaire la comparaison. Cliquez sur **Ouvrir le fichier**
   pour revenir à l’alerte.
   **Recharger depuis le disque** remplace vos modifications. **Garder ma version**
   conserve votre texte. Enregistrez à nouveau pour remplacer la version examinée ou
   recréer un fichier supprimé.

### Essayer un agent

1. Passez dans **Agents**. La préversion Mac embarque Kernel et Bash. Les autres
   distributions vérifient le paquet Orcharness avant de le lancer. Pour une installation
   manuelle, vérifiez la version, la plateforme et l’empreinte dans
   [la liste des paquets](RELEASE.md#kernel-orcharness-épinglé).
   Lors d’une mise à jour, Inser conserve votre paquet s’il fonctionne. Les
   anciens paquets, Kernel et Bash peuvent afficher des sessions différentes.
   Avant de changer de paquet, terminez les tâches, sauvegardez votre profil et
   gardez le paquet précédent. Si un fil semble manquer, vérifiez le paquet actif.
2. Dans **Réglages → Agents**, choisissez **Codex**. Installez l’outil en ligne
   de commande si nécessaire puis connectez le compte ChatGPT voulu. Vérifiez le
   moteur, le compte, le modèle, les permissions et le dossier avant l’envoi.
   Le fournisseur peut facturer un abonnement ou des frais d’API. Si le programme
   manque ou si le compte est déconnecté, le brouillon reste dans le champ de
   saisie pendant la configuration.
   Sous macOS, l’hôte Bash cherche les outils dans le `PATH` hérité, puis dans
   les dossiers d’installation habituels comme `~/.local/bin` et `/opt/homebrew/bin`,
   même quand vous ouvrez Inser depuis le Finder.
3. Travaillez sur une copie de projet que vous pouvez partager. Demandez une explication
   d’un fichier. Pour un premier tour en lecture seule, choisissez **Plan** si disponible.
   **Auto peut modifier des fichiers ordinaires sans confirmation.** Quand une action
   demande votre accord, relisez la proposition et refusez-la si nécessaire. Arrêter une session
   conserve les modifications déjà effectuées. Si un envoi est incertain, relisez le
   fil avant de renvoyer le message.
4. Sur Mac, vous pouvez dicter votre message. Cliquez sur le micro à côté d’Envoyer ou
   appuyez sur **⇧⌘D**. La première fois, Inser vous aide à télécharger un modèle
   d’écoute (707 Mo) et à choisir un micro. macOS demande ensuite si **Inser Voice**
   peut l’utiliser. Le bouton devient Stop pendant l’écoute : cliquez-le, et le texte arrive dans le
   brouillon, à relire. **Échap** jette l’enregistrement ; l’agent continue son
   travail. Envoyer pendant l’écoute termine, puis envoie. Votre voix devient du texte
   sur votre Mac et n’en sort jamais. Inser Voice est un programme à part : les
   commandes lancées par vos agents n’obtiennent pas le micro. La langue, le micro et le
   dictionnaire se règlent dans **Réglages → Voix**. Maintenez **⇧⌘D** pour parler,
   relâchez pour terminer. La même page propose 64 modèles d’écoute avec leur précision
   et leur vitesse mesurées, la traduction en anglais, l’ordre des micros et leur essai,
   un dictionnaire par projet, le matériel et la mémoire. **Nettoyer le texte**, éteint
   au départ, fait corriger la ponctuation, les listes et les reprises par Claude ou
   Codex : le texte, jamais votre voix, est envoyé à ce modèle et compte dans le quota
   de ce compte.
5. Sur Mac, Inser peut lire les réponses à voix haute. Choisissez les voix du système
   dans **Réglages → Voix → Lire avec**, puis cliquez sur le haut-parleur à côté de
   Copier. Une barre au-dessus de votre consigne met en pause, change la vitesse ou
   arrête. Les voix sont celles de votre Mac ; rien n’est envoyé.

### Données, reprise et assistance

- Le moteur peut transmettre vos consignes, pièces jointes et éléments du projet à
  son fournisseur. Écartez les secrets et vérifiez les éventuels relais configurés.
  Après un refus de quota, vérifiez le nouveau compte proposé avant de confirmer.
- La préversion Mac utilise `~/Library/Application Support/dev.inser.app.preview`.
  L’application installée conserve `~/Library/Application Support/dev.inser.app`.
  Le dossier `agents/compose` contient brouillons, pièces jointes et messages en attente.
  Le dossier `orcharness` contient les données du Kernel et `orcharness-bash` celles de
  Bash. Si Inser suspend la file à la reprise, vérifiez le fil et le destinataire
  avant de la relancer. Retirez les messages en attente
  depuis la file. Pour repartir de zéro, quittez Inser, sauvegardez votre travail et
  déplacez le profil dans un dossier privé. Gardez cette copie jusqu’à vérification.
  Le profil peut être partagé avec une ancienne version. Son déplacement conserve les
  données chez le fournisseur et les identifiants gérés par les outils externes.
- Compilez la prochaine préversion dans un nouveau dossier. Pour une version de
  distribution, utilisez **Inser → Rechercher une mise à jour…**. Enregistrez vos
  changements et terminez les tâches avant de redémarrer. En cas d’interruption,
  conservez le profil et les dossiers `Inser.app.swap.*`.
- Si le serveur SSH ne permet pas le remplacement sûr,
  conservez une copie locale séparée. Le serveur de langage peut proposer une
  modification multifichier qu’Inser refusera.
- **Aide → Signaler un problème…** ouvre le
  [suivi public](https://github.com/makescape/inser-native/issues/new). Indiquez
  la version d’Inser, celle de macOS, le canal, le moteur, les étapes, le résultat
  attendu et le résultat obtenu. Relisez le résumé du diagnostic. Retirez noms privés,
  chemins, journaux, captures du projet et identifiants avant de publier.
