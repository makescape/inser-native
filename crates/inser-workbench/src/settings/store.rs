//! Tests des réglages (stores/settings.test.ts) ; le modèle vit dans `inser_ui::settings`.

#[cfg(test)]
mod tests {
    use inser_ui::settings::*;
    use serde_json::Value;
    use serde_json::json;

    #[test]
    fn valeurs_par_defaut_quand_rien_n_est_lu() {
        for v in [Value::Null, json!("texte"), json!([1, 2]), json!({})] {
            assert_eq!(parse_settings(&v), Settings::default());
        }
    }

    #[test]
    fn valeurs_valides_gardees_champs_inconnus_ignores() {
        let s = parse_settings(&json!({
            "iconTheme": "minimal", "editorFontSize": 16, "editorLineHeight": 1.8, "tabSize": 4,
            "insertSpaces": false, "wordWrap": true, "lineNumbers": false, "highlightActiveLine": false,
            "bracketMatching": false, "terminalFontSize": 11, "inconnu": 42
        }));
        assert_eq!(
            s,
            Settings {
                icon_theme: IconTheme::Minimal,
                editor_font_size: 16.0,
                editor_line_height: 1.8,
                tab_size: 4,
                insert_spaces: false,
                word_wrap: true,
                line_numbers: false,
                highlight_active_line: false,
                bracket_matching: false,
                terminal_font_size: 11.0,
            }
        );
        let saved = serde_json::to_value(s).unwrap();
        assert!(saved.get("inconnu").is_none());
    }

    #[test]
    fn valeurs_invalides_retour_au_defaut_champ_par_champ() {
        let s = parse_settings(&json!({
            "iconTheme": "neon", "editorFontSize": 99, "editorLineHeight": "1.5", "tabSize": 3,
            "insertSpaces": "oui", "wordWrap": 1, "lineNumbers": null, "bracketMatching": true
        }));
        assert_eq!(s, Settings { bracket_matching: true, ..Settings::default() });
        assert_eq!(parse_settings(&json!({ "editorFontSize": 9 })).editor_font_size, Settings::default().editor_font_size);
        assert_eq!(parse_settings(&json!({ "tabSize": "4" })).tab_size, 2);
    }

    #[test]
    fn nombres_ramenes_au_pas() {
        assert_eq!(parse_settings(&json!({ "editorFontSize": 13.4 })).editor_font_size, 13.0);
        assert_eq!(parse_settings(&json!({ "editorLineHeight": 1.35 })).editor_line_height, 1.35);
        assert_eq!(parse_settings(&json!({ "editorLineHeight": 1.53 })).editor_line_height, 1.55);
        assert_eq!(parse_settings(&json!({ "editorLineHeight": 1.7000000000000002 })).editor_line_height, 1.7);
        assert_eq!(parse_settings(&json!({ "editorLineHeight": 2.5 })).editor_line_height, 2.5);
    }

    #[test]
    fn saisie_bornee_invalide_garde_l_actuelle() {
        assert_eq!(coerce_number(NumberSetting::EditorFontSize, Some(40.0), 14.0), 24.0);
        assert_eq!(coerce_number(NumberSetting::EditorFontSize, Some(2.0), 14.0), 10.0);
        assert_eq!(coerce_number(NumberSetting::EditorLineHeight, Some(1.23), 1.5), 1.25);
        assert_eq!(format_number(1.35), "1.35");
        assert_eq!(coerce_number(NumberSetting::EditorFontSize, parse_number("quinze"), 14.0), 14.0);
        assert_eq!(parse_number(" 1,5 "), Some(1.5));
        assert_eq!(format_number(1.5), "1.5");
        inser_core::i18n::with_language(inser_core::i18n::Language::French, || assert_eq!(format_number(1.5), "1,5"));
        assert_eq!(format_number(13.0), "13");
    }

    #[test]
    fn hauteur_de_ligne_en_pixels() {
        let (size, line) = if cfg!(target_os = "macos") { (12.0, 18.0) } else { (14.0, 19.0) };
        assert_eq!(Settings::default().editor_font_size, size);
        assert_eq!(line_height_px(&Settings::default()), line);
        assert_eq!(line_height_px(&Settings { editor_font_size: 16.0, editor_line_height: 1.4, ..Settings::default() }), 22.0);
    }

    #[test]
    fn magasin_lecture_ecriture_et_reset() {
        let dir = std::env::temp_dir().join(format!("inser-workbench-settings-{}", std::process::id()));
        let path = dir.join("settings.json");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(&path, r#"{"iconTheme":"minimal","editorFontSize":200,"tabSize":8}"#).unwrap();
        let store = SettingsStore::load(Some(path.clone()));
        assert_eq!(store.settings.icon_theme, IconTheme::Minimal);
        assert_eq!(store.settings.editor_font_size, Settings::default().editor_font_size);
        assert_eq!(store.settings.tab_size, 8);
        assert_eq!(store.modified_count(), 2);
        let mut s = store.settings;
        s.word_wrap = true;
        save(&path, &s);
        let saved: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(saved["wordWrap"], json!(true));
        let mut keys: Vec<&String> = saved.as_object().unwrap().keys().collect();
        keys.sort();
        let d = serde_json::to_value(Settings::default()).unwrap();
        let mut dk: Vec<&String> = d.as_object().unwrap().keys().collect();
        dk.sort();
        assert_eq!(keys, dk);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
