# Régénère les icônes d'inser natif depuis le fichier maître design/logo/prisme.webp.
# Prérequis : ImageMagick 7 (`magick` dans le PATH ; winget install ImageMagick.ImageMagick).
# Usage, depuis n'importe où : powershell -NoProfile -File design/logo/update-icons.ps1
$ErrorActionPreference = 'Stop'

$root = Resolve-Path (Join-Path $PSScriptRoot '..\..')
$source = Join-Path $PSScriptRoot 'prisme.webp'
$icons = Join-Path $root 'assets\icons'

if (-not (Get-Command magick -ErrorAction SilentlyContinue)) {
    throw "ImageMagick 7 introuvable : installer 'magick' (winget install ImageMagick.ImageMagick)."
}

# Icône de l'exécutable (intégrée par crates/inser-app/build.rs) : 16, 24, 32, 48, 64 et 256 px.
magick $source -background none -define icon:auto-resize=256,64,48,32,24,16 (Join-Path $icons 'icon.ico')
if ($LASTEXITCODE) { throw 'icon.ico' }

# PNG de bureau.
foreach ($size in 64, 128) {
    magick $source -background none -resize "${size}x${size}" "PNG32:$(Join-Path $icons "${size}x${size}.png")"
    if ($LASTEXITCODE) { throw "${size}x${size}.png" }
}

# Logo de l'interface (barre de titre, accueil) : WebP sans perte de 96 px, embarqué par inser-ui.
magick $source -background none -resize 96x96 -define webp:lossless=true (Join-Path $icons 'prisme.webp')
if ($LASTEXITCODE) { throw 'prisme.webp' }

Write-Host "Icônes régénérées dans $icons"
