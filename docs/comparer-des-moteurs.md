# Comparer des moteurs

Dans **Nouvelle session**, sélectionne un dépôt et prépare la consigne et les
pièces. Ouvre **Comparer des moteurs** puis sélectionne de deux à quatre couples
moteur et modèle. **Préparer le départ** affiche la base Git, les changements
exclus, la consigne, les pièces, les comptes et les autorisations. Chaque essai
utilise le quota de son propre moteur. La préparation ne lance aucun essai.

Vérifie le récapitulatif puis confirme avec **Lancer les essais**. Le brouillon
reste disponible. Si la base ou les données ont changé, recommence la
préparation. Un moteur sans isolation suffisante bloque le départ commun.
Une pièce incompatible demande une correction explicite.

## Retrouver les essais

Dans la même rubrique et sur le même projet, **Comparaisons précédentes**
retrouve les groupes de ce profil. Sélectionne la comparaison pour relire les
identifiants de tâche. **Vérifier à nouveau** rapproche une tentative incertaine
du journal de l’hôte. **Relancer cet essai** réserve une nouvelle copie de la
base initiale et conserve la tentative précédente. Les essais déjà démarrés
gardent leur identité. **Ouvrir dans les volets** affiche les tâches disponibles.

## Emplacement et limites

Le Kernel local est identifié par le processus, sa version, le profil et les
méthodes RPC 4 requises. Inser crée des worktrees détachés dans son dossier
local de comparaison, vérifie leur provenance et leur état avant admission,
puis lance chaque tâche dans son propre dossier. Le point de sauvegarde
interne du Kernel peut avoir une autre empreinte que la révision Git de départ.
Aucune application des changements au projet source ne découle du lancement.

Le groupe est privé au profil. Son fichier conserve également la consigne et
les pièces requises pour la reprise. Un fichier incomplet, une réservation
concurrente ou un accusé incertain appelle une vérification. Il n’y a aucune
suppression automatique de copie. Les sessions Bash et les hôtes distants
restent hors de cette fonction tant que la garantie de départ y manque.

Pour déléguer des tâches à plusieurs sous-agents dans un seul fil, voir
[Plusieurs sous-agents](plusieurs-agents-par-fil.md). Le scénario D35 du
[lanceur E2E](../e2e/README.md) couvre la comparaison simulée.
