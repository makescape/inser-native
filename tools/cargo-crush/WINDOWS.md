# Portage Windows

Copie de [cargo-crush](https://gitlab.com/akanoa-test/cargo-crush) 0.2.0 (commit `76e77c7`),
licence MIT OR Apache-2.0 (fichiers `LICENSE-*` conservés), portée sous Windows pour inser :

- l'identité de fichier `(dev, ino)` d'Unix devient `(numéro de série du volume, index de
  fichier NTFS)` via `winapi-util` (`file_id`) : un binaire remonté par lien physique est
  reconnu comme sous Unix ;
- le test du bit exécutable (`is_executable`) ne s'applique qu'à Unix ; sous Windows les
  binaires ont une extension (`.exe`, `.dll`) que `classify` reconnaît déjà.

- `disk_usage` : nombre de liens physiques (`number_of_links`) et taille du fichier remplacent
  `nlink` et `blocks` d'Unix.

Le reste est inchangé. Installation : `make crush` (ou `cargo install --locked --path tools/cargo-crush`).
