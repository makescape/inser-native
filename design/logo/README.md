# Logo d'inser

Le prisme : deux facettes métalliques autour d'un curseur ambre (voir « Logo » dans
[DESIGN.md](../../DESIGN.md)). Fichiers repris de `../inser/design/logo/` (sans `ancien/`, les
icônes Tauri d'avant).

| Fichier | Rôle |
|---|---|
| `prisme.webp` | **Fichier maître** : WebP transparent de 1254 × 1254 px. |
| `logo.svg`, `logo-small.svg` | Versions vectorielles. |
| `logo.webp`, `logo-imagegen.webp` | Rendus de travail. |
| `variante-1.png` … `variante-4-fusion.png` | Pistes générées à partir de `brief.md`. |
| `brief.md` | Le brief de génération des variantes. |
| `update-icons.ps1` | Régénère les icônes de l'application (ci-dessous). |

## Régénérer les icônes

Prérequis : ImageMagick 7 (`magick` dans le PATH ; `winget install ImageMagick.ImageMagick`).
Depuis la racine du dépôt :

```powershell
powershell -NoProfile -File design/logo/update-icons.ps1
```

Le script lit `design/logo/prisme.webp` et réécrit `assets/icons/` :

| Sortie | Contenu | Utilisée par |
|---|---|---|
| `icon.ico` | 16, 24, 32, 48, 64 et 256 px | icône de `inser.exe` (`crates/inser-app/build.rs`) |
| `64x64.png`, `128x128.png` | PNG transparents | paquets (`packaging/Packager.toml`) |
| `prisme.webp` | WebP sans perte de 96 px | logo de la barre de titre (18 px) et de l'accueil (30 px) : `inser_ui::fonts::LOGO_WEBP` |

Les mêmes commandes à la main :

```powershell
magick design/logo/prisme.webp -background none -define icon:auto-resize=256,64,48,32,24,16 assets/icons/icon.ico
magick design/logo/prisme.webp -background none -resize 64x64 PNG32:assets/icons/64x64.png
magick design/logo/prisme.webp -background none -resize 128x128 PNG32:assets/icons/128x128.png
magick design/logo/prisme.webp -background none -resize 96x96 -define webp:lossless=true assets/icons/prisme.webp
```

Puis `cargo build -p inser-app` : `build.rs` réintègre `icon.ico` dans l'exécutable.

L'app d'origine faisait la même chose avec `bun design/logo/update-icons.ts` (sharp et
`tauri icon`), qui produisait en plus les icônes ICNS et Windows Store de Tauri, inutiles ici.
