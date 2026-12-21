//! Texte brut sélectionnable à la souris (`select-text` de l'original) : un `TextView` de
//! gpui-kit qui rend le texte tel quel (Ctrl+C copie la sélection).

/// Texte brut sélectionnable à la souris (et copiable, Ctrl+C) : un `TextView` dont le Markdown
/// échappe toute ponctuation et garde lignes et retraits tels quels.
pub fn selectable_text(id: impl Into<gpui_kit::ElementId>, text: &str) -> gpui_kit::component::text::TextView {
    gpui_kit::component::text::TextView::markdown(id, plain_markdown(text)).selectable(true)
}

/// Le Markdown qui rend `text` tel quel : ponctuation échappée, retraits en espaces insécables,
/// une ligne par ligne (saut de ligne dur).
pub fn plain_markdown(text: &str) -> String {
    let lines: Vec<String> = text
        .lines()
        .map(|line| {
            let mut out = String::with_capacity(line.len() + 8);
            let mut leading = true;
            for c in line.chars() {
                if leading && c == ' ' {
                    out.push('\u{a0}');
                    continue;
                }
                if leading && c == '\t' {
                    out.push_str("\u{a0}\u{a0}\u{a0}\u{a0}");
                    continue;
                }
                leading = false;
                if c.is_ascii_punctuation() {
                    out.push('\\');
                }
                out.push(c);
            }
            out
        })
        .collect();
    lines.join("\\\n")
}

/// Une phrase qui se replie mot à mot avec des passages en police mono (`(texte, mono)` : nom de
/// drapeau, identifiant) : un seul `StyledText`, là où des enfants texte d'un `div` s'empilent
/// au lieu de couler en ligne. Taille et interligne viennent du parent ; le mono garde la même
/// taille (un `TextRun` ne porte pas de taille).
pub fn with_mono(parts: &[(&str, bool)], color: gpui_kit::Hsla) -> gpui_kit::StyledText {
    let (text, runs) = mono_runs(parts, color);
    gpui_kit::StyledText::new(text).with_runs(runs)
}

fn mono_runs(parts: &[(&str, bool)], color: gpui_kit::Hsla) -> (String, Vec<gpui_kit::TextRun>) {
    let (sans, mono) = (crate::typography::BODY.font(), crate::typography::CODE_INLINE.font());
    let mut text = String::new();
    let mut runs = Vec::with_capacity(parts.len());
    for (part, is_mono) in parts {
        text.push_str(part);
        runs.push(gpui_kit::TextRun {
            len: part.len(),
            font: if *is_mono { mono.clone() } else { sans.clone() },
            color,
            background_color: None,
            underline: None,
            strikethrough: None,
        });
    }
    (text, runs)
}

#[cfg(test)]
mod tests {
    use super::{mono_runs, plain_markdown};

    #[test]
    fn le_texte_brut_echappe_la_ponctuation_et_garde_les_lignes() {
        assert_eq!(plain_markdown("a *b*"), "a \\*b\\*");
        assert_eq!(plain_markdown("x\n  y"), "x\\\n\u{a0}\u{a0}y");
    }

    #[test]
    fn une_phrase_avec_du_mono_est_un_seul_texte_en_plusieurs_passages() {
        let (text, runs) = mono_runs(&[("Drapeau ", false), ("quota.wait", true), (", à part.", false)], gpui_kit::black());
        assert_eq!(text, "Drapeau quota.wait, à part.");
        assert_eq!(runs.iter().map(|r| r.len).collect::<Vec<_>>(), vec![8, 10, 10]);
        assert_eq!(runs[1].font, crate::typography::CODE_INLINE.font());
        assert_eq!(runs.iter().map(|r| r.len).sum::<usize>(), text.len());
    }
}
