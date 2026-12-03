//! Tiny UI helpers for the demo. Nothing here is part of inertia-gpui: the
//! library leaves widgets entirely to the application.

use gpui::{
    App, Context, ElementId, FocusHandle, Focusable, InteractiveElement, IntoElement, KeyDownEvent,
    ParentElement, Render, SharedString, StatefulInteractiveElement, Styled, Window, div,
    prelude::FluentBuilder, rgb,
};

pub const ACCENT: u32 = 0x4f46e5;
pub const MUTED: u32 = 0x6b7280;
pub const DANGER: u32 = 0xdc2626;
pub const BORDER: u32 = 0xd1d5db;

/// A clickable button.
pub fn button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    div()
        .id(id.into())
        .px_3()
        .py_1()
        .rounded_md()
        .bg(rgb(ACCENT))
        .text_color(rgb(0xffffff))
        .cursor_pointer()
        .hover(|style| style.opacity(0.85))
        .child(label.into())
        .on_click(on_click)
}

/// A page title.
pub fn title(text: impl Into<SharedString>) -> impl IntoElement {
    div()
        .text_2xl()
        .font_weight(gpui::FontWeight::BOLD)
        .child(text.into())
}

/// A validation message.
pub fn error_text(message: Option<&str>) -> impl IntoElement {
    div()
        .text_sm()
        .text_color(rgb(DANGER))
        .when_some(message.map(str::to_owned), |el, message| el.child(message))
}

/// A minimal single-line text field: printable keys append, backspace deletes.
pub struct TextField {
    value: String,
    placeholder: SharedString,
    focus: FocusHandle,
}

impl TextField {
    pub fn new(
        placeholder: impl Into<SharedString>,
        value: impl Into<String>,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            value: value.into(),
            placeholder: placeholder.into(),
            focus: cx.focus_handle(),
        }
    }

    pub fn value(&self) -> &str {
        &self.value
    }

    pub fn set_value(&mut self, value: impl Into<String>, cx: &mut Context<Self>) {
        self.value = value.into();
        cx.notify();
    }

    fn on_key(&mut self, event: &KeyDownEvent, _window: &mut Window, cx: &mut Context<Self>) {
        let keystroke = &event.keystroke;
        if keystroke.modifiers.control || keystroke.modifiers.platform {
            return;
        }
        match keystroke.key.as_str() {
            "backspace" => {
                self.value.pop();
            }
            _ => match &keystroke.key_char {
                Some(text) if !text.chars().any(char::is_control) => self.value.push_str(text),
                _ => return,
            },
        }
        cx.notify();
    }
}

impl Focusable for TextField {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for TextField {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let focused = self.focus.is_focused(window);
        let (text, color) = if self.value.is_empty() {
            (self.placeholder.to_string(), MUTED)
        } else {
            (self.value.clone(), 0x111827)
        };

        div()
            .id("text-field")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key))
            .on_click(cx.listener(|this, _, window, _| window.focus(&this.focus)))
            .w(gpui::px(320.))
            .px_2()
            .py_1()
            .rounded_md()
            .border_1()
            .border_color(rgb(if focused { ACCENT } else { BORDER }))
            .text_color(rgb(color))
            .child(text)
    }
}
