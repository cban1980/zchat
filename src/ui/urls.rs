//! `/urls`: the links posted in the current buffer, newest first, with
//! open and copy buttons and a filter.

use adw::prelude::*;
use gtk::gdk;

use super::window::{open_url, Shared};

/// Links in `text`, newest first, without duplicates.
fn collect(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for line in text.lines().rev() {
        let mut found: Vec<String> = zchat::format::find_urls(line)
            .into_iter()
            .map(|(s, e)| line[s..e].to_string())
            .collect();
        found.reverse();
        for u in found {
            if !out.contains(&u) {
                out.push(u);
            }
        }
    }
    out
}

pub(super) fn open(state: &Shared) {
    let (window, text, title) = {
        let st = state.borrow();
        let Some(b) = st.cur() else { return };
        let (s, e) = b.text.bounds();
        (
            st.w.window.clone(),
            b.text.text(&s, &e, false).to_string(),
            b.name.clone(),
        )
    };
    let urls = collect(&text);

    let list = gtk::ListBox::new();
    list.add_css_class("boxed-list");
    list.set_selection_mode(gtk::SelectionMode::None);
    if urls.is_empty() {
        let row = adw::ActionRow::builder()
            .title("No links in this buffer")
            .build();
        list.append(&row);
    }
    for u in &urls {
        let row = adw::ActionRow::builder()
            .title(glib_escape(u))
            .title_lines(2)
            .activatable(true)
            .build();
        row.set_widget_name(u);
        let copy = gtk::Button::builder()
            .icon_name("edit-copy-symbolic")
            .tooltip_text("Copy link")
            .valign(gtk::Align::Center)
            .css_classes(["flat"])
            .build();
        {
            let u = u.clone();
            copy.connect_clicked(move |_| {
                if let Some(d) = gdk::Display::default() {
                    d.clipboard().set_text(&u);
                }
            });
        }
        row.add_suffix(&copy);
        row.add_suffix(&gtk::Image::from_icon_name("adw-external-link-symbolic"));
        {
            let state = state.clone();
            let u = u.clone();
            row.connect_activated(move |_| open_url(&state, &u));
        }
        list.append(&row);
    }

    let filter = gtk::SearchEntry::builder()
        .placeholder_text("Filter links")
        .build();
    {
        let list = list.clone();
        filter.connect_search_changed(move |e| {
            let needle = e.text().to_lowercase();
            let mut child = list.first_child();
            while let Some(c) = child {
                let name = c.widget_name().to_lowercase();
                c.set_visible(needle.is_empty() || name.contains(&needle));
                child = c.next_sibling();
            }
        });
    }
    let content = gtk::Box::new(gtk::Orientation::Vertical, 12);
    content.set_margin_top(6);
    content.set_margin_bottom(18);
    content.set_margin_start(18);
    content.set_margin_end(18);
    content.append(&filter);
    content.append(&list);
    let scroller = gtk::ScrolledWindow::builder()
        .child(&content)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .propagate_natural_height(true)
        .build();
    let tv = adw::ToolbarView::new();
    tv.add_top_bar(&adw::HeaderBar::new());
    tv.set_content(Some(&scroller));
    let dialog = adw::Dialog::builder()
        .title(format!("Links in {title} ({})", urls.len()))
        .content_width(620)
        .content_height(480)
        .child(&tv)
        .build();
    dialog.present(Some(&window));
}

fn glib_escape(s: &str) -> String {
    gtk::glib::markup_escape_text(s).to_string()
}

#[cfg(test)]
mod tests {
    #[test]
    fn newest_first_unique() {
        let t = "12:00 a https://a.example\n12:01 b see https://b.example and https://a.example";
        assert_eq!(
            super::collect(t),
            vec!["https://a.example", "https://b.example"]
        );
    }
}
