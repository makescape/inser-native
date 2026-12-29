//! Le nom des langues que parlent les modèles, en anglais et en français.
const NAMES: [(&str, &str, &str); 104] = [
    ("af", "Afrikaans", "Afrikaans"), ("am", "Amharic", "Amharique"), ("ar", "Arabic", "Arabe"), ("as", "Assamese", "Assamais"),
    ("az", "Azerbaijani", "Azéri"), ("ba", "Bashkir", "Bachkir"), ("be", "Belarusian", "Biélorusse"), ("bg", "Bulgarian", "Bulgare"),
    ("bn", "Bangla", "Bengali"), ("bo", "Tibetan", "Tibétain"), ("br", "Breton", "Breton"), ("bs", "Bosnian", "Bosniaque"),
    ("ca", "Catalan", "Catalan"), ("cs", "Czech", "Tchèque"), ("cy", "Welsh", "Gallois"), ("da", "Danish", "Danois"),
    ("de", "German", "Allemand"), ("el", "Greek", "Grec"), ("en", "English", "Anglais"), ("es", "Spanish", "Espagnol"),
    ("et", "Estonian", "Estonien"), ("eu", "Basque", "Basque"), ("fa", "Persian", "Persan"), ("fi", "Finnish", "Finnois"),
    ("fil", "Filipino", "Filipino"), ("fo", "Faroese", "Féroïen"), ("fr", "French", "Français"), ("ga", "Irish", "Irlandais"),
    ("gl", "Galician", "Galicien"), ("gu", "Gujarati", "Goudjarati"), ("ha", "Hausa", "Haoussa"), ("haw", "Hawaiian", "Hawaïen"),
    ("he", "Hebrew", "Hébreu"), ("hi", "Hindi", "Hindi"), ("hr", "Croatian", "Croate"), ("ht", "Haitian Creole", "Créole haïtien"),
    ("hu", "Hungarian", "Hongrois"), ("hy", "Armenian", "Arménien"), ("id", "Indonesian", "Indonésien"), ("is", "Icelandic", "Islandais"),
    ("it", "Italian", "Italien"), ("ja", "Japanese", "Japonais"), ("jw", "Javanese", "Javanais"), ("ka", "Georgian", "Géorgien"),
    ("kk", "Kazakh", "Kazakh"), ("km", "Khmer", "Khmer"), ("kn", "Kannada", "Kannada"), ("ko", "Korean", "Coréen"),
    ("ky", "Kyrgyz", "Kirghize"), ("la", "Latin", "Latin"), ("lb", "Luxembourgish", "Luxembourgeois"), ("ln", "Lingala", "Lingala"),
    ("lo", "Lao", "Lao"), ("lt", "Lithuanian", "Lituanien"), ("lv", "Latvian", "Letton"), ("mg", "Malagasy", "Malgache"),
    ("mi", "Māori", "Maori"), ("mk", "Macedonian", "Macédonien"), ("ml", "Malayalam", "Malayalam"), ("mn", "Mongolian", "Mongol"),
    ("mr", "Marathi", "Marathi"), ("ms", "Malay", "Malais"), ("mt", "Maltese", "Maltais"), ("my", "Burmese", "Birman"),
    ("nb", "Norwegian Bokmål", "Norvégien bokmål"), ("ne", "Nepali", "Népalais"), ("nl", "Dutch", "Néerlandais"), ("nn", "Norwegian Nynorsk", "Norvégien nynorsk"),
    ("no", "Norwegian", "Norvégien"), ("oc", "Occitan", "Occitan"), ("pa", "Punjabi", "Pendjabi"), ("pl", "Polish", "Polonais"),
    ("ps", "Pashto", "Pachto"), ("pt", "Portuguese", "Portugais"), ("ro", "Romanian", "Roumain"), ("ru", "Russian", "Russe"),
    ("sa", "Sanskrit", "Sanskrit"), ("sd", "Sindhi", "Sindhi"), ("si", "Sinhala", "Cingalais"), ("sk", "Slovak", "Slovaque"),
    ("sl", "Slovenian", "Slovène"), ("sn", "Shona", "Shona"), ("so", "Somali", "Somali"), ("sq", "Albanian", "Albanais"),
    ("sr", "Serbian", "Serbe"), ("su", "Sundanese", "Soundanais"), ("sv", "Swedish", "Suédois"), ("sw", "Swahili", "Swahili"),
    ("ta", "Tamil", "Tamoul"), ("te", "Telugu", "Télougou"), ("tg", "Tajik", "Tadjik"), ("th", "Thai", "Thaï"),
    ("tk", "Turkmen", "Turkmène"), ("tl", "Tagalog", "Tagalog"), ("tr", "Turkish", "Turc"), ("tt", "Tatar", "Tatar"),
    ("uk", "Ukrainian", "Ukrainien"), ("ur", "Urdu", "Ourdou"), ("uz", "Uzbek", "Ouzbek"), ("vi", "Vietnamese", "Vietnamien"),
    ("yi", "Yiddish", "Yiddish"), ("yo", "Yoruba", "Yoruba"), ("yue", "Cantonese", "Cantonais"), ("zh", "Chinese", "Chinois"),
];

/// `(anglais, français)`. Un code inconnu se montre tel quel.
pub fn names(code: &str) -> (&str, &str) { NAMES.iter().find(|n| n.0 == code).map_or((code, code), |n| (n.1, n.2)) }

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_language_of_the_catalog_has_a_name() {
        let missing: Vec<_> = crate::catalog::models().iter().flat_map(|m| &m.languages).filter(|l| !NAMES.iter().any(|n| n.0 == l.as_str())).collect();
        assert!(missing.is_empty(), "{missing:?}");
        assert!(NAMES.windows(2).all(|w| w[0].0 < w[1].0), "dans l'ordre, sans double");
        assert_eq!((names("fr"), names("xx")), (("French", "Français"), ("xx", "xx")));
    }
}
