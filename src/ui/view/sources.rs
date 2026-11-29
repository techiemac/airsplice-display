//! The sources found, down the side.

use gpui::prelude::*;
use gpui::{AnyElement, Context, div, px};

use super::super::icons::Icon;
use super::super::station::Station;
use super::super::theme::Theme;
use super::super::widgets::{heading, icon, one_line};

impl Station {
    /// NDI's terms: a link to ndi.video where its sources are listed, and the
    /// trademark notice; and where to get the runtime when it is missing.
    fn render_ndi_notice(&self) -> AnyElement {
        let problem = self.catalog.ndi_problem().map(str::to_string);
        div()
            .flex_none()
            .px(px(12.))
            .py(px(10.))
            .flex()
            .flex_col()
            .gap(px(4.))
            .border_t_1()
            .border_color(Theme::border())
            .text_xs()
            .text_color(Theme::text_placeholder())
            .children(problem.map(|p| {
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(6.))
                    .child(div().text_color(Theme::warning()).child(p))
                    .child(
                        div()
                            .id("ndi-download")
                            .debug_selector(|| "ndi-download".into())
                            .text_color(Theme::accent())
                            .cursor_pointer()
                            .on_click(|_, _, cx| cx.open_url(crate::source::ndi::DOWNLOAD))
                            .child("Get the NDI Runtime"),
                    )
            }))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(4.))
                    .child("NDI® is a registered trademark of Vizrt NDI AB.")
                    .child(div().id("ndi-link").text_color(Theme::accent()).cursor_pointer().on_click(|_, _, cx| cx.open_url("https://ndi.video")).child("ndi.video")),
            )
            .into_any_element()
    }

    pub(super) fn render_sources(&self, _cx: &mut Context<Self>) -> AnyElement {
        let rows = self.listings.iter().enumerate().map(|(i, l)| {
            let receiving = self.feeds.get(&l.id).is_some_and(|f| f.connected());
            let selector = format!("source {i}");
            div()
                .id(("source", i))
                .debug_selector(move || selector.clone())
                .h(px(30.))
                .px(px(10.))
                .flex()
                .items_center()
                .gap(px(8.))
                .text_sm()
                .child(div().size(px(6.)).flex_none().rounded_full().bg(if receiving { Theme::success() } else { Theme::border() }))
                .child(one_line(div().text_color(Theme::text())).child(l.label.clone()))
                .child(div().flex_none().text_xs().text_color(Theme::text_placeholder()).child(l.kind.label()))
        });
        div()
            .w(px(260.))
            .flex_none()
            .flex()
            .flex_col()
            .bg(Theme::panel_bg())
            .border_r_1()
            .border_color(Theme::border())
            .child(div().px(px(12.)).pt(px(12.)).pb(px(6.)).child(heading(format!("SOURCES  {}", self.listings.len()))))
            .child(if self.listings.is_empty() {
                div()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap(px(8.))
                    .px(px(20.))
                    .text_sm()
                    .text_color(Theme::text_placeholder())
                    .child(icon(Icon::Remote, px(24.), Theme::text_placeholder()))
                    .child(div().text_center().child("Looking for sources"))
                    .child(div().text_xs().text_center().child("OMT and NDI senders on the network, and Syphon or Spout apps on this computer, appear here."))
                    .into_any_element()
            } else {
                div().id("sources").flex_1().overflow_y_scroll().children(rows).into_any_element()
            })
            .child(self.render_ndi_notice())
            .into_any_element()
    }
}
