//! Familles système de l’interface et du code. L’éditeur utilise son propre
//! premier choix, comme le fait Monaco dans Grok Build. Hors macOS, Geist et
//! Geist Mono restent disponibles sans installation (SIL OFL 1.1).
//!
//! GPUI ne panique que si ni la famille demandée ni sa pile de secours (Helvetica, Arial…) ne
//! se chargent ; une famille absente est donc remplacée en silence par une autre. `load` sonde
//! chaque famille visée au démarrage et retient la première qui se résout vraiment, en
//! journalisant tout repli : `appearance::FONT_SANS` et `FONT_MONO` donnent ensuite ce choix.

use inser_core::i18n::tr;
use inser_core::tr_format;
use std::borrow::Cow;
use std::sync::OnceLock;

use gpui_kit::App;

/// Geist et Geist Mono 1.900 (release v1.9.2 de vercel/geist-font), Regular, Medium, SemiBold,
/// Bold : les graisses 400 à 700 des jetons typographiques. Inutiles sous macOS (polices système).
#[cfg(not(target_os = "macos"))]
const FONTS: &[&[u8]] = &[
    include_bytes!("../../../assets/fonts/Geist-Regular.ttf"),
    include_bytes!("../../../assets/fonts/Geist-Medium.ttf"),
    include_bytes!("../../../assets/fonts/Geist-SemiBold.ttf"),
    include_bytes!("../../../assets/fonts/Geist-Bold.ttf"),
    include_bytes!("../../../assets/fonts/GeistMono-Regular.ttf"),
    include_bytes!("../../../assets/fonts/GeistMono-Medium.ttf"),
    include_bytes!("../../../assets/fonts/GeistMono-SemiBold.ttf"),
    include_bytes!("../../../assets/fonts/GeistMono-Bold.ttf"),
];
#[cfg(target_os = "macos")]
const FONTS: &[&[u8]] = &[];

/// Logo d'inser (barre de titre, accueil) : `prisme.webp` de l'app d'origine.
pub const LOGO_WEBP: &[u8] = include_bytes!("../../../assets/icons/prisme.webp");

/// Le logo en image GPUI, décodée une fois.
pub fn logo() -> std::sync::Arc<gpui_kit::Image> {
    static LOGO: std::sync::OnceLock<std::sync::Arc<gpui_kit::Image>> = std::sync::OnceLock::new();
    LOGO.get_or_init(|| std::sync::Arc::new(gpui_kit::Image::from_bytes(gpui_kit::ImageFormat::Webp, LOGO_WEBP.to_vec())))
        .clone()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Platform {
    MacOs,
    Windows,
    Linux,
}

impl Platform {
    pub const CURRENT: Platform = if cfg!(target_os = "macos") {
        Platform::MacOs
    } else if cfg!(target_os = "windows") {
        Platform::Windows
    } else {
        Platform::Linux
    };

    /// Familles de l'interface, par ordre de préférence.
    /// `.SystemUIFont` est le nom virtuel que GPUI traduit en police système
    /// (`.AppleSystemUIFont`, SF Pro, sous macOS).
    pub fn sans_candidates(self) -> &'static [&'static str] {
        match self {
            Platform::MacOs => &[".SystemUIFont"],
            Platform::Windows => &["Segoe WPC", "Segoe UI", ".SystemUIFont", "Geist"],
            Platform::Linux => &[".SystemUIFont", "Ubuntu", "Droid Sans", "Geist"],
        }
    }

    /// Familles du code et du terminal, par ordre de préférence. Sous macOS, SF Mono n'est pas
    /// installée comme famille nommée (« SF Mono » ne se résout pas) : CoreText l'expose sous
    /// le nom caché `.AppleSystemUIFontMonospaced` (celui de `NSFont.monospacedSystemFont`).
    pub fn mono_candidates(self) -> &'static [&'static str] {
        match self {
            Platform::MacOs => &[".AppleSystemUIFontMonospaced", "Monaco", "Menlo", "Courier"],
            Platform::Windows => &["Consolas", "Courier New", "Geist Mono"],
            Platform::Linux => &["Ubuntu Mono", "Liberation Mono", "DejaVu Sans Mono", "Noto Sans Mono", "Geist Mono"],
        }
    }

    pub fn editor_candidates(self) -> &'static [&'static str] {
        match self {
            Platform::MacOs => &["Menlo", "Monaco", "Courier New", ".AppleSystemUIFontMonospaced"],
            Platform::Windows => self.mono_candidates(),
            Platform::Linux => &["Droid Sans Mono", "Ubuntu Mono", "Liberation Mono", "DejaVu Sans Mono", "Geist Mono"],
        }
    }
}

/// Les familles retenues pour l'interface et pour le code.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Families {
    pub sans: &'static str,
    pub mono: &'static str,
}

static RESOLVED: OnceLock<Families> = OnceLock::new();
static EDITOR: OnceLock<&'static str> = OnceLock::new();

pub fn editor_family() -> &'static str {
    EDITOR.get().copied().unwrap_or_else(|| Platform::CURRENT.editor_candidates()[0])
}

/// Les familles retenues par `load` ; avant (tests, outils sans fenêtre), les préférées de la
/// plateforme.
pub fn families() -> Families {
    RESOLVED.get().copied().unwrap_or_else(|| preferred(Platform::CURRENT))
}

fn preferred(platform: Platform) -> Families {
    Families { sans: platform.sans_candidates()[0], mono: platform.mono_candidates()[0] }
}

/// Le choix parmi `candidates` : la première famille qui se résout, et si l'on a dû se replier.
/// Aucune ne se résout : la dernière, que GPUI remplacera par sa propre pile de secours.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pick {
    pub family: &'static str,
    pub fell_back: bool,
    pub none_resolved: bool,
}

pub fn pick(candidates: &[&'static str], resolves: impl Fn(&str) -> bool) -> Pick {
    match candidates.iter().position(|c| resolves(c)) {
        Some(i) => Pick { family: candidates[i], fell_back: i > 0, none_resolved: false },
        None => Pick { family: candidates[candidates.len() - 1], fell_back: true, none_resolved: true },
    }
}

/// Graisse à demander à GPUI pour rendre `weight` dans `family`. GPUI choisit la face par
/// l'algorithme CSS (font-kit `find_best_match`) ; sous macOS, la face Medium de la police
/// système et de la mono système déclare une graisse CoreText de 0,23, que font-kit traduit en
/// 530. Une demande à 500 retombe alors sur Regular (pour 400 à 500, la règle CSS cherche sous
/// la cible avant d'aller au-dessus de 500) : on demande 530. Geist Medium déclare 500 tout rond.
pub fn rendered_weight(family: &str, weight: gpui_kit::FontWeight) -> gpui_kit::FontWeight {
    if weight == gpui_kit::FontWeight::MEDIUM && is_apple_system(family) { APPLE_SYSTEM_MEDIUM } else { weight }
}

/// La graisse CSS que font-kit donne à la face Medium de SF Pro et de SF Mono.
const APPLE_SYSTEM_MEDIUM: gpui_kit::FontWeight = gpui_kit::FontWeight(530.0);

fn is_apple_system(family: &str) -> bool {
    family == ".SystemUIFont" || family.starts_with(".AppleSystemUIFont")
}

/// Vrai si GPUI charge `family` elle-même, et non une police de sa pile de secours.
fn resolves(cx: &App, family: &str) -> bool {
    let text = cx.text_system();
    let id = text.resolve_font(&gpui_kit::font(family.to_string()));
    text.get_font_for_id(id).is_some_and(|f| f.family.as_ref() == family)
}

fn choose(cx: &App, role: &str, candidates: &[&'static str]) -> &'static str {
    let p = pick(candidates, |f| resolves(cx, f));
    if p.none_resolved {
        eprintln!("{}", tr_format!(
            "inser: {role} font not found ({}), GPUI will use its fallback font",
            "inser : police {role} introuvable ({}), GPUI prendra sa police de secours", candidates.join(", ")));
    } else if p.fell_back {
        eprintln!("{}", tr_format!("inser: {role} font “{}” not found, using “{}”", "inser : police {role} « {} » introuvable, repli sur « {} »", candidates[0], p.family));
    }
    p.family
}

/// Charge les polices embarquées puis retient, par sonde, les familles d'interface et de code.
/// À appeler une fois au démarrage, avant le premier texte.
pub fn load(cx: &mut App) {
    if !FONTS.is_empty() {
        let fonts = FONTS.iter().map(|f| Cow::Borrowed(*f)).collect();
        if let Err(e) = cx.text_system().add_fonts(fonts) {
            eprintln!("{}", tr_format!("inser: fonts could not be loaded ({e})", "inser : polices non chargées ({e})"));
        }
    }
    let platform = Platform::CURRENT;
    let chosen = Families {
        sans: choose(cx, "d'interface", platform.sans_candidates()),
        mono: choose(cx, "mono", platform.mono_candidates()),
    };
    if RESOLVED.set(chosen).is_err() && RESOLVED.get() != Some(&chosen) {
        eprintln!("{}", tr_format!(
            "inser: font families already set ({:?}), ignoring {chosen:?}",
            "inser : familles déjà fixées ({:?}), {chosen:?} ignoré", RESOLVED.get()));
    }
    let editor = EDITOR.get_or_init(|| choose(cx, tr("editor", "éditeur"), platform.editor_candidates()));
    eprintln!("{}", tr_format!(
        "inser: fonts: interface “{}”, monospace “{}”, editor “{editor}”",
        "inser : polices : interface « {} », mono « {} », éditeur « {editor} »", chosen.sans, chosen.mono));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn familles_preferees_par_plateforme() {
        assert_eq!(preferred(Platform::MacOs), Families { sans: ".SystemUIFont", mono: ".AppleSystemUIFontMonospaced" });
        assert_eq!(preferred(Platform::Windows), Families { sans: "Segoe WPC", mono: "Consolas" });
        assert_eq!(preferred(Platform::Linux), Families { sans: ".SystemUIFont", mono: "Ubuntu Mono" });
        assert_eq!(Platform::MacOs.editor_candidates()[0], "Menlo");
        assert_eq!(Platform::Windows.editor_candidates()[0], "Consolas");
        assert_eq!(Platform::Linux.editor_candidates()[0], "Droid Sans Mono");
        for platform in [Platform::Windows, Platform::Linux] {
            assert_eq!(pick(platform.sans_candidates(), |s| s == "Geist").family, "Geist");
            assert_eq!(pick(platform.mono_candidates(), |s| s == "Geist Mono").family, "Geist Mono");
        }
    }

    #[test]
    fn medium_de_la_police_systeme_demande_a_530() {
        use gpui_kit::FontWeight as W;
        assert_eq!(rendered_weight(".SystemUIFont", W::MEDIUM), W(530.0));
        assert_eq!(rendered_weight(".AppleSystemUIFontMonospaced", W::MEDIUM), W(530.0));
        assert_eq!(rendered_weight(".SystemUIFont", W::SEMIBOLD), W::SEMIBOLD);
        assert_eq!(rendered_weight(".SystemUIFont", W::NORMAL), W::NORMAL);
        assert_eq!(rendered_weight("Geist", W::MEDIUM), W::MEDIUM);
        assert_eq!(rendered_weight("Menlo", W::MEDIUM), W::MEDIUM);
    }

    #[test]
    fn premiere_famille_resolue_sans_repli() {
        let p = pick(Platform::MacOs.mono_candidates(), |_| true);
        assert_eq!(p, Pick { family: ".AppleSystemUIFontMonospaced", fell_back: false, none_resolved: false });
    }

    #[test]
    fn repli_sur_menlo_quand_la_mono_systeme_manque() {
        let p = pick(Platform::MacOs.mono_candidates(), |f| f == "Menlo");
        assert_eq!(p, Pick { family: "Menlo", fell_back: true, none_resolved: false });
    }

    #[test]
    fn aucune_famille_resolue_garde_la_derniere_et_le_dit() {
        let p = pick(Platform::Linux.mono_candidates(), |_| false);
        assert_eq!(p, Pick { family: "Geist Mono", fell_back: true, none_resolved: true });
    }

    /// Les fichiers Geist embarqués hors macOS sont là et sont des TrueType plausibles (sous macOS,
    /// `include_bytes!` ne les lit pas : ce test garde la compilation Windows et Linux).
    #[test]
    fn polices_geist_presentes() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/fonts");
        for name in [
            "Geist-Regular", "Geist-Medium", "Geist-SemiBold", "Geist-Bold",
            "GeistMono-Regular", "GeistMono-Medium", "GeistMono-SemiBold", "GeistMono-Bold",
        ] {
            let bytes = std::fs::read(dir.join(format!("{name}.ttf"))).unwrap_or_else(|e| panic!("{name} : {e}"));
            assert_eq!(&bytes[..4], &[0, 1, 0, 0], "{name} n'est pas un TrueType");
            assert!(bytes.len() > 100_000, "{name} trop petit");
        }
        assert!(dir.join("Geist-OFL.txt").is_file());
    }
}
