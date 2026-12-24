//! Iced renderer for validated declarative extension UI trees (`UiTree`).
//!
//! Extensions never draw freely or touch application state: they emit an
//! arena-indexed [`UiTree`] validated by [`nyawit_extensions::validate_ui_tree`],
//! and this module renders it using the application's theme tokens and
//! components. Any invalid tree falls back to a safe error card.

use iced::widget::{Space, column, container, row, text};
use iced::{Background, Border, Element, Length};
use nyawit_extensions::{UiDirection, UiNode, UiTree, validate_ui_tree};

use crate::ui::components::button as btn;
use crate::ui::components::hairline;
use crate::ui::theme::{
    LINE_MD, RADIUS_SM, SPACE_MD, SPACE_XS, TEXT_LG, TEXT_SM, Tokens, UI_FONT_MEDIUM, line,
};

/// Render a declarative [`UiTree`] using the active theme `Tokens`.
/// Interactive `button` nodes emit `on_action(action_id)`.
#[allow(dead_code)]
pub(crate) fn render_ui_tree<'a, M: Clone + 'a>(
    t: &'static Tokens,
    tree: &'a UiTree,
    on_action: &'a dyn Fn(String) -> M,
) -> Element<'a, M> {
    if let Err(error) = validate_ui_tree(tree) {
        return container(
            text(format!("Invalid extension UI tree: {error}"))
                .size(TEXT_SM)
                .color(t.error_fill),
        )
        .padding(SPACE_MD)
        .style(move |_| container::Style {
            background: Some(Background::Color(t.raised)),
            border: Border {
                radius: RADIUS_SM.into(),
                ..Default::default()
            },
            ..Default::default()
        })
        .into();
    }
    render_node(t, tree, tree.root, on_action)
}

fn render_node<'a, M: Clone + 'a>(
    t: &'static Tokens,
    tree: &'a UiTree,
    idx: u32,
    on_action: &'a dyn Fn(String) -> M,
) -> Element<'a, M> {
    let node: &UiNode = &tree.nodes[idx as usize];
    match node.kind.as_str() {
        "container" => {
            let children: Vec<Element<'a, M>> = node
                .children
                .iter()
                .map(|&child| render_node(t, tree, child, on_action))
                .collect();
            match node.direction {
                UiDirection::Row => row(children).spacing(SPACE_XS).into(),
                UiDirection::Column => column(children).spacing(SPACE_XS).into(),
            }
        }
        "heading" => text(node.text.as_deref().unwrap_or_default().to_owned())
            .size(TEXT_LG)
            .font(UI_FONT_MEDIUM)
            .line_height(line(LINE_MD))
            .color(t.text)
            .into(),
        "text" => text(node.text.as_deref().unwrap_or_default().to_owned())
            .size(TEXT_SM)
            .color(t.text_muted)
            .into(),
        "badge" => container(
            text(node.text.as_deref().unwrap_or_default().to_owned())
                .size(TEXT_SM)
                .color(t.text),
        )
        .padding([2, 8])
        .style(move |_| container::Style {
            background: Some(Background::Color(t.accent_soft)),
            border: Border {
                radius: RADIUS_SM.into(),
                ..Default::default()
            },
            ..Default::default()
        })
        .into(),
        "button" => {
            let label = node.text.as_deref().unwrap_or("Action").to_owned();
            let b = btn::button(t, label, btn::Variant::Secondary, btn::Size::Compact);
            match &node.action_id {
                Some(action_id) => b.on_press(on_action(action_id.clone())).into(),
                None => b.into(),
            }
        }
        "divider" => hairline(t),
        "spacer" => Space::new().width(Length::Fill).height(Length::Shrink).into(),
        _ => Space::new().into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renderer_builds_element_for_valid_and_invalid_trees() {
        let t = crate::ui::theme::Tokens::for_theme(0);
        let tree = UiTree {
            root: 0,
            nodes: vec![
                UiNode {
                    kind: "container".to_owned(),
                    text: None,
                    action_id: None,
                    direction: UiDirection::Column,
                    children: vec![1, 2],
                },
                UiNode {
                    kind: "heading".to_owned(),
                    text: Some("Panel".to_owned()),
                    action_id: None,
                    direction: UiDirection::Row,
                    children: vec![],
                },
                UiNode {
                    kind: "button".to_owned(),
                    text: Some("Run".to_owned()),
                    action_id: Some("run".to_owned()),
                    direction: UiDirection::Row,
                    children: vec![],
                },
            ],
        };
        let on_action = |action: String| action;
        let _el = render_ui_tree(t, &tree, &on_action);

        let bad = UiTree {
            root: 0,
            nodes: vec![],
        };
        let _fallback = render_ui_tree(t, &bad, &on_action);
    }
}
