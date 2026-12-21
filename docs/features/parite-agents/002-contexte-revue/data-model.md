# Données · Du code au brouillon de revue

[Spécification](spec.md) · [Plan](plan.md) · [Contrats](contracts/references.md)

## Sources de vérité

Le brouillon contient du texte ordonné et des références indépendantes. Le tampon Editor ou le terminal fournit une copie choisie au moment de la sélection. Git ou l’hôte de la session fournit les bornes du diff.

## Entités et invariants

### Extrait de travail · [US07](spec.md#us07)

Identifiant de pièce, version du brouillon, propriétaire, chemin relatif ou terminal, plage inclusive, état du tampon, texte retenu et empreinte. La copie de l’extrait est privée et indépendante du fichier vivant.

[Opérations et erreurs](contracts/references.md#us07)

### Référence consultable · [US08](spec.md#us08)

Type, profil, origine, projet, identifiant stable de fil et de message ou dépôt et numéro de PR, version, extrait relu. Le titre reste un libellé et ne sert jamais de clé.

[Opérations et erreurs](contracts/references.md#us08)

### Comparaison de révisions · [US09](spec.md#us09)

Hôte, dépôt, type de portée, deux bornes résolues, empreinte éventuelle du tampon local et génération de lecture. Chaque ligne retient son numéro avant, après, les deux ou aucun selon sa nature.

[Opérations et erreurs](contracts/references.md#us09)

### Note de revue · [US10](spec.md#us10)

Identifiant local, ordre, racine, ancien et nouveau chemins, côté, lignes de début et fin incluses, révisions, extrait, commentaire et état de rattachement. Plusieurs notes peuvent viser la même plage.

[Opérations et erreurs](contracts/references.md#us10)

## Relations

Une référence peut être utilisée par plusieurs notes. Une note possède un seul côté et deux bornes dans la même version. L’affichage en colonnes ne change ni l’identité ni les coordonnées d’une note.

## Persistance et reprise

Lire les anciens brouillons sans réinterpréter leurs mentions textuelles. Ajouter une version de format et préserver la copie antérieure jusqu’à relecture réussie. Enlever une pièce ne libère son contenu local qu’après disparition de la dernière référence. Conserver un brouillon non envoyé si le disque est plein.
