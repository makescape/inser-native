//! Une page de texte pour la projection de l’auteur et celle du lecteur.

use super::*;

const LINES: usize = 40;
const BYTES: usize = 8192;

/// Au plus une page conservée par pièce. Le décompte et le découpage se
/// font en arrière-plan, sur les octets déjà autorisés par le magasin.
#[derive(Clone, Debug)]
pub(super) struct Page {
    pub(super) content: String,
    pub(super) index: usize,
    count: usize,
}

impl Page {
    pub(super) fn read(bytes: &[u8], index: usize) -> Result<Self, Refusal> {
        let text = std::str::from_utf8(bytes).map_err(|_| Refusal::Invalid)?;
        let mut rest = text;
        let mut count = 0;
        let mut content = None;
        loop {
            let mut end = rest.floor_char_boundary(BYTES.min(rest.len()));
            if rest[..end].ends_with('\r') && rest[end..].starts_with('\n') {
                end -= 1;
            }
            if let Some((at, _)) = rest[..end].match_indices('\n').nth(LINES - 1) {
                end = at + 1;
            }
            if count == index {
                content = Some(rest[..end].to_owned());
            }
            count += 1;
            rest = &rest[end..];
            if rest.is_empty() {
                break;
            }
        }
        Ok(Self { content: content.ok_or(Refusal::Invalid)?, index, count })
    }

    pub(super) fn render(
        &self,
        id: String,
        title: String,
        busy: bool,
        turn: impl Fn(usize, &mut App) + Clone + 'static,
        cx: &App,
    ) -> AnyElement {
        let t = *cx.tokens();
        let mut body = div()
            .id(SharedString::from(id.clone()))
            .role(gpui_kit::Role::Group)
            .aria_label(SharedString::from(title.clone()))
            .flex().flex_col().flex_none().min_w_0()
            .mx(px(6.)).my(px(2.)).p(px(6.)).rounded(px(6.)).border_1().border_color(t.hairline)
            .text_role(typography::CAPTION, cx).text_color(t.fg_soft)
            .child(div().text_color(t.fg_muted).child(title))
            .children(self.content.lines().map(|line| {
                div().min_w_0().whitespace_normal().child(if line.is_empty() { " " } else { line }.to_owned())
            }));
        if self.count > 1 {
            let (number, count) = (self.index + 1, self.count);
            let label = SharedString::from(tr_format!("Page {number} of {count}", "Page {number} sur {count}"));
            let controls = div()
                .flex().flex_wrap().items_center().gap(px(4.)).pt(px(4.))
                .child(div().id(SharedString::from(format!("{id}-page"))).test_support()
                    .role(gpui_kit::Role::Label).aria_label(label.clone()).child(label));
            let step = |kind: &str, label: &'static str, page: usize| {
                let turn = turn.clone();
                gpui_kit::base::Button::new(SharedString::from(format!("{id}-{kind}")))
                    .accessibility_label(label).cursor_pointer().rounded(px(5.)).px(px(6.)).py(px(3.))
                    .text_color(t.fg).hover(move |d| d.bg(t.chrome_hover))
                    .focus_visible(move |d| d.shadow(vec![inser_ui::primitives::focus_ring(t.accent)]))
                    .on_click(move |_, _, cx| turn(page, cx)).child(label)
            };
            body = body.child(controls
                .when(!busy && self.index > 0, |d| d.child(step("prev", tr("Previous page", "Page précédente"), self.index - 1)))
                .when(!busy && number < count, |d| d.child(step("next", tr("Next page", "Page suivante"), number))));
        }
        body.into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guest_pagination_handles_crlf_blank_lines_long_utf8_and_exact_boundaries() {
        for text in [
            String::new(),
            "a\n".repeat(LINES),
            "\r\n".repeat(LINES + 1),
            format!("{}\r\nfin", "a".repeat(BYTES - 1)),
            format!("{}fin", "é茶".repeat(BYTES)),
        ] {
            let count = Page::read(text.as_bytes(), 0).unwrap().count;
            let mut all = String::new();
            for index in 0..count {
                let page = Page::read(text.as_bytes(), index).unwrap();
                assert!(page.content.len() <= BYTES && page.content.lines().count() <= LINES);
                assert!(!page.content.ends_with('\r'));
                all.push_str(&page.content);
            }
            assert_eq!(all, text);
            assert!(Page::read(text.as_bytes(), count).is_err());
        }
        assert_eq!(Page::read("a\n".repeat(LINES).as_bytes(), 0).unwrap().count, 1);
        assert!(Page::read(&[0xff], 0).is_err());
    }
}
