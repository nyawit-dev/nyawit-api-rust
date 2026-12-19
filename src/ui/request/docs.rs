//! The Docs tab, as Bruno opens it: a rendered markdown preview with
//! an Edit button; editing swaps in the markdown editor (Nyawit's own
//! editor, markdown highlighting) and the button reads Preview.
//! Bruno also offers a Rich Text mode; this is Markdown only, and the
//! header says so rather than pretending otherwise.

use iced::widget::{Space, column, container, row, text};
use iced::{Alignment, Element, Length};

use crate::message::{Message, RequestMsg};
use crate::state::tabs::RequestTabState;
use crate::ui::components::button::{Size, Variant, button};
use crate::ui::components::scroll;
use crate::ui::theme::{
    MONO, Palette, SPACE_LG, SPACE_MD, TEXT_LG, TEXT_MD, TEXT_SM, TEXT_XL, Tokens, UI_FONT_MEDIUM,
};

pub fn view<'a>(tab: &'a RequestTabState, t: &'a Tokens) -> Element<'a, Message> {
    let header = container(
        row![
            text(if tab.docs_editing {
                "Markdown"
            } else {
                "Documentation"
            })
            .size(TEXT_SM)
            .color(Palette::text_muted()),
            Space::new().width(Length::Fill),
            button(
                t,
                if tab.docs_editing { "Preview" } else { "Edit" },
                Variant::Ghost,
                Size::Compact,
            )
            .on_press(Message::Request(RequestMsg::DocsEditToggled)),
        ]
        .align_y(Alignment::Center)
        .padding([4, 12]),
    )
    .style(crate::ui::styles::section_header)
    .width(Length::Fill);
    let body: Element<Message> = if tab.docs_editing {
        container(
            tab.docs_editor
                .view()
                .map(|m| Message::Request(RequestMsg::DocsEdited(m))),
        )
        .height(Length::Fill)
        .into()
    } else {
        scroll::vertical(t, preview(tab))
            .width(Length::Fill)
            .height(Length::Fill)
            .into()
    };
    column![header, body].height(Length::Fill).into()
}

/// The preview: markdown blocks as text — headings sized, lists
/// bulleted, code fenced in mono, inline markers stripped (bold and
/// code keep their words; the editor is where formatting is exact).
fn preview(tab: &RequestTabState) -> Element<'_, Message> {
    let mut col = column![].spacing(SPACE_MD).padding(SPACE_LG);
    if !tab.description.trim().is_empty() {
        col = col.push(
            text(tab.description.clone())
                .size(TEXT_MD)
                .color(Palette::text_muted()),
        );
    }
    if tab.docs.trim().is_empty() {
        col = col.push(
            text("No documentation yet. Edit writes markdown for this request, as in Bruno's Docs tab.")
                .size(TEXT_SM)
                .color(Palette::text_muted()),
        );
        return col.into();
    }
    let mut code: Option<Vec<String>> = None;
    let mut paragraph: Vec<String> = Vec::new();
    macro_rules! flush {
        () => {
            if !paragraph.is_empty() {
                col = col.push(text(inline(&paragraph.join(" "))).size(TEXT_MD));
                paragraph.clear();
            }
        };
    }
    for line in tab.docs.lines() {
        let trimmed = line.trim();
        if let Some(lines) = &mut code {
            if trimmed.starts_with("```") {
                let body = lines.join("\n");
                col = col.push(
                    container(text(body).size(TEXT_SM).font(MONO))
                        .padding(SPACE_MD)
                        .width(Length::Fill),
                );
                code = None;
            } else {
                lines.push(line.to_owned());
            }
            continue;
        }
        if trimmed.starts_with("```") {
            flush!();
            code = Some(Vec::new());
            continue;
        }
        if trimmed.is_empty() {
            flush!();
            continue;
        }
        let hashes = trimmed.bytes().take_while(|b| *b == b'#').count();
        if (1..=4).contains(&hashes) && trimmed[hashes..].starts_with(' ') {
            flush!();
            let size = match hashes {
                1 => TEXT_XL,
                2 => TEXT_LG,
                _ => TEXT_MD,
            };
            col = col.push(
                text(inline(trimmed[hashes..].trim()))
                    .size(size)
                    .font(UI_FONT_MEDIUM),
            );
            continue;
        }
        if let Some(item) = trimmed
            .strip_prefix("- ")
            .or_else(|| trimmed.strip_prefix("* "))
            .or_else(|| trimmed.strip_prefix("+ "))
        {
            flush!();
            col = col.push(
                row![
                    text("•").size(TEXT_MD).color(Palette::text_muted()),
                    text(inline(item)).size(TEXT_MD),
                ]
                .spacing(SPACE_MD),
            );
            continue;
        }
        if let Some(quote) = trimmed.strip_prefix('>') {
            flush!();
            col = col.push(
                text(inline(quote.trim()))
                    .size(TEXT_MD)
                    .color(Palette::text_muted()),
            );
            continue;
        }
        paragraph.push(trimmed.to_owned());
    }
    if let Some(lines) = code {
        col = col.push(
            container(text(lines.join("\n")).size(TEXT_SM).font(MONO))
                .padding(SPACE_MD)
                .width(Length::Fill),
        );
    }
    flush!();
    col.into()
}

/// Inline markers stripped for the preview: `**bold**`, `*italic*`,
/// `` `code` `` and `[label](url)` keep their words.
fn inline(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while !rest.is_empty() {
        if let Some(after) = rest.strip_prefix("**")
            && let Some(end) = after.find("**")
        {
            out.push_str(&inline(&after[..end]));
            rest = &after[end + 2..];
            continue;
        }
        if (rest.starts_with('*') || rest.starts_with('_') || rest.starts_with('`'))
            && let Some(end) = rest[1..].find(rest.as_bytes()[0] as char)
            && end > 0
        {
            out.push_str(&inline(&rest[1..1 + end]));
            rest = &rest[end + 2..];
            continue;
        }
        if rest.starts_with('[')
            && let Some(close) = rest.find("](")
            && let Some(end) = rest[close + 2..].find(')')
        {
            out.push_str(&inline(&rest[1..close]));
            rest = &rest[close + 2 + end + 1..];
            continue;
        }
        let mut chars = rest.chars();
        out.push(chars.next().expect("non-empty"));
        rest = chars.as_str();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::inline;

    #[test]
    fn inline_markers_keep_their_words() {
        assert_eq!(inline("a **bold** and `code`"), "a bold and code");
        assert_eq!(inline("[docs](https://x.io) *now*"), "docs now");
        assert_eq!(inline("plain"), "plain");
    }
}
