//! Preferences → Interface and Notifications: everything about how zchat
//! looks and behaves on screen (chat view, nicks, events, buffer and nick
//! lists, status bar, input, window) and how it gets your attention.
//! A child module of `prefs`, so it shares its row helpers.

use super::*;
use crate::config::{BufGrouping, BufSort, Side, UiStyle};
use crate::interface::{Interface, NotifyLevel};

const SIDES: &[Side] = &[Side::Left, Side::Right];

fn side_label(s: Side) -> &'static str {
    match s {
        Side::Left => "Left",
        Side::Right => "Right",
    }
}

/// Bind a row's sensitivity to a switch row.
fn depends(on: &adw::SwitchRow, row: &impl IsA<gtk::Widget>) {
    on.bind_property("active", row.as_ref(), "sensitive")
        .sync_create()
        .build();
}

pub(in crate::ui) fn interface_page(cfg: &Cfg) -> adw::PreferencesPage {
    let page = page("Interface", "preferences-desktop-display-symbolic");

    page.add(&chat_view_group(cfg));

    page.add(&nicks_group(cfg));

    page.add(&events_group(cfg));

    page.add(&buffer_list_group(cfg));

    page.add(&nick_list_group(cfg));

    page.add(&status_bar_group(cfg));

    page.add(&input_group(cfg));

    page.add(&window_group(cfg));

    page
}

fn chat_view_group(cfg: &Cfg) -> adw::PreferencesGroup {
    let chat = group("Chat view", Some("Changes apply right away"));
    chat.add(&font_row(cfg, "Chat font", None, g!(appearance.chat_font)));
    chat.add(&spin_row(
        cfg,
        "Zoom",
        Some("Percent of the chat font size (Ctrl+Plus / Ctrl+Minus / Ctrl+0)"),
        (50.0, 300.0, 10.0),
        g!(interface.zoom_percent),
    ));
    chat.add(&switch_row(
        cfg,
        "Compact layout",
        Some("Tighter margins, rows and input bar"),
        g!(interface.compact),
    ));
    chat.add(&spin_row(
        cfg,
        "Line spacing",
        Some("Extra pixels between lines"),
        (0.0, 20.0, 1.0),
        g!(appearance.line_spacing),
    ));
    let ts = switch_row(cfg, "Show timestamps", None, g!(appearance.show_timestamps));
    let ts_fmt = text_row(
        cfg,
        "Timestamp format",
        Some("strftime-style, e.g. %H:%M, %H:%M:%S or [%d %b %H:%M]"),
        g!(appearance.timestamp_format),
    );
    depends(&ts, &ts_fmt);
    chat.add(&ts);
    chat.add(&ts_fmt);
    chat.add(&switch_row(
        cfg,
        "Day separators",
        Some("A divider line when the date changes"),
        g!(appearance.show_day_separators),
    ));
    chat.add(&switch_row(
        cfg,
        "Render mIRC formatting",
        Some("Show bold, colors, italics and underline; otherwise strip them"),
        g!(appearance.render_mirc_formatting),
    ));
    chat.add(&spin_row(
        cfg,
        "Emoji size",
        Some("Percent of the text size"),
        (100.0, 300.0, 10.0),
        g!(interface.emoji_size_percent),
    ));
    chat.add(&spin_row(
        cfg,
        "Scrollback lines",
        Some("Lines kept per buffer"),
        (100.0, 1_000_000.0, 100.0),
        g!(appearance.max_scrollback_lines),
    ));
    chat
}

fn nicks_group(cfg: &Cfg) -> adw::PreferencesGroup {
    let nicks = group("Nicks", None);
    nicks.add(&switch_row(
        cfg,
        "Colored nicks",
        Some("Each nick gets a color from the nick palette (Appearance)"),
        g!(appearance.colored_nicks),
    ));
    let align = switch_row(
        cfg,
        "Nick column",
        Some("Nicks in a column, messages aligned after it; off: <nick> message"),
        g!(appearance.align_nicks),
    );
    let width = spin_row(
        cfg,
        "Nick column width",
        Some("Characters; longer nicks are cut with …"),
        (4.0, 40.0, 1.0),
        g!(appearance.nick_column_width),
    );
    let right = switch_row(
        cfg,
        "Right-align nicks",
        Some("Against the message text (off: left-aligned)"),
        g!(interface.nick_align_right),
    );
    let max_width = spin_row(
        cfg,
        "Nick max width",
        Some("Without the column: cut nicks longer than this (0 = never)"),
        (0.0, 64.0, 1.0),
        g!(appearance.nick_max_width),
    );
    depends(&align, &width);
    depends(&align, &right);
    align
        .bind_property("active", &max_width, "sensitive")
        .invert_boolean()
        .sync_create()
        .build();
    nicks.add(&align);
    nicks.add(&width);
    nicks.add(&right);
    nicks.add(&max_width);
    nicks.add(&switch_row(
        cfg,
        "Show mode prefix",
        Some("@ / + in front of nicks in messages"),
        g!(appearance.show_nick_prefix_in_messages),
    ));
    nicks.add(&switch_row(
        cfg,
        "Avatars",
        Some("Initials next to nicks in the nick list and queries (Modern style)"),
        g!(appearance.show_avatars),
    ));
    nicks
}

fn events_group(cfg: &Cfg) -> adw::PreferencesGroup {
    let events = group(
        "Joins, parts and quits",
        Some("Networks can override these in the Network List"),
    );
    events.add(&switch_row(
        cfg,
        "Show joins and parts",
        None,
        g!(behavior.show_joins_parts),
    ));
    events.add(&switch_row(
        cfg,
        "Show quits",
        None,
        g!(behavior.show_quits),
    ));
    events.add(&switch_row(
        cfg,
        "Show nick changes",
        None,
        g!(behavior.show_nick_changes),
    ));
    let smart = switch_row(
        cfg,
        "Smart filter",
        Some("Hide them for people who haven't spoken recently; /filter changes it per channel"),
        g!(interface.smart_filter),
    );
    let minutes = spin_row(
        cfg,
        "Recently means",
        Some("Minutes"),
        (1.0, 1440.0, 1.0),
        g!(interface.smart_filter_minutes),
    );
    depends(&smart, &minutes);
    events.add(&smart);
    events.add(&minutes);
    events.add(&switch_row(
        cfg,
        "Collapse netsplits",
        Some("One line per channel for a netsplit and for the netjoin after it"),
        g!(interface.collapse_netsplits),
    ));
    events.add(&switch_row(
        cfg,
        "Show who is typing",
        Some("“bob is typing…” in the status bar (IRCv3 typing notifications)"),
        g!(interface.show_typing),
    ));
    events.add(&switch_row(
        cfg,
        "Tell others when you type",
        Some("Send typing notifications to channels and queries while the input has text"),
        g!(interface.send_typing),
    ));
    events
}

fn buffer_list_group(cfg: &Cfg) -> adw::PreferencesGroup {
    let bufs = group(
        "Buffer list",
        Some("Drag the dividers in the main window to resize the lists"),
    );
    let show_bufs = switch_row(
        cfg,
        "Show buffer list",
        None,
        g!(appearance.layout.show_buflist),
    );
    bufs.add(&show_bufs);
    let rows: Vec<gtk::Widget> = vec![
        combo_row(
            cfg,
            "Style",
            Some("WeeChat: compact numbered text · Modern: icons and badges"),
            &UiStyle::ALL,
            UiStyle::label,
            g!(appearance.layout.style),
        )
        .upcast(),
        combo_row(cfg, "Position", None, SIDES, side_label, g!(appearance.layout.buflist_position)).upcast(),
        combo_row(
            cfg,
            "Grouping",
            Some("Tree puts channels and queries under their network"),
            &[BufGrouping::Tree, BufGrouping::Flat],
            |g| match g {
                BufGrouping::Tree => "Tree",
                BufGrouping::Flat => "Flat",
            },
            g!(appearance.layout.buflist_grouping),
        )
        .upcast(),
        combo_row(
            cfg,
            "Sort by",
            Some("Number keeps the opening order; /buffer move <n> reorders"),
            &[BufSort::Number, BufSort::Name, BufSort::Activity],
            |s| match s {
                BufSort::Number => "Number",
                BufSort::Name => "Name",
                BufSort::Activity => "Activity",
            },
            g!(appearance.layout.buflist_sort),
        )
        .upcast(),
        text_row(
            cfg,
            "Row format",
            Some("WeeChat style: ${number} ${indent} ${nick_prefix} ${name} ${short_name} ${network} ${type} ${hotlist}"),
            g!(appearance.layout.buflist_format),
        ),
        text_row(
            cfg,
            "Indent",
            Some("Inserted by ${indent} for channels under a network"),
            g!(appearance.layout.buflist_indent),
        ),
        spin_row(cfg, "Width", Some("Pixels"), (80.0, 800.0, 10.0), g!(appearance.layout.buflist_width)).upcast(),
        font_row(
            cfg,
            "List font",
            Some("Not set: the chat font in the WeeChat style, else the UI font"),
            g!(appearance.list_font),
        )
        .upcast(),
    ];
    for r in &rows {
        depends(&show_bufs, r);
        bufs.add(r);
    }
    bufs
}

fn nick_list_group(cfg: &Cfg) -> adw::PreferencesGroup {
    let nl = group(
        "Nick list",
        Some("Shown in channels; away users are greyed out"),
    );
    let show_nl = switch_row(cfg, "Show nick list", None, g!(appearance.show_user_list));
    nl.add(&show_nl);
    for r in [
        combo_row(
            cfg,
            "Position",
            None,
            SIDES,
            side_label,
            g!(appearance.layout.nicklist_position),
        )
        .upcast::<gtk::Widget>(),
        spin_row(
            cfg,
            "Width",
            Some("Pixels"),
            (80.0, 800.0, 10.0),
            g!(appearance.layout.nicklist_width),
        )
        .upcast(),
    ] {
        depends(&show_nl, &r);
        nl.add(&r);
    }
    nl
}

fn status_bar_group(cfg: &Cfg) -> adw::PreferencesGroup {
    let bar = group("Header and status bar", None);
    bar.add(&switch_row(
        cfg,
        "Topic in the header",
        Some("The channel topic as the window subtitle"),
        g!(appearance.show_topic_bar),
    ));
    let show_bar = switch_row(
        cfg,
        "Show status bar",
        None,
        g!(appearance.layout.show_status_bar),
    );
    let bar_fmt = text_row(
        cfg,
        "Status bar format",
        Some("${time} ${network} ${nick} ${usermodes} ${number} ${buffer} ${modes} ${users} ${away} ${lag} ${hotlist}"),
        g!(appearance.layout.status_format),
    );
    depends(&show_bar, &bar_fmt);
    bar.add(&show_bar);
    bar.add(&bar_fmt);
    bar
}

fn input_group(cfg: &Cfg) -> adw::PreferencesGroup {
    let input = group("Input", None);
    input.add(&font_row(
        cfg,
        "Input font",
        Some("Not set: same as the chat font"),
        g!(appearance.input_font),
    ));
    input.add(&text_row(
        cfg,
        "Nick completion suffix",
        Some("Added after a nick completed at the start of the line, e.g. “: ”"),
        g!(behavior.completion_suffix),
    ));
    input.add(&switch_row(
        cfg,
        "Replace emoji shortcodes",
        Some("Turn :shortcodes: such as :thumbsup: into emoji as you type and when sending"),
        g!(behavior.replace_emoji_shortcodes),
    ));
    input.add(&switch_row(
        cfg,
        "Suggest emoji",
        Some("List matching emoji while you type a name such as :smi"),
        g!(behavior.suggest_emoji),
    ));
    input.add(&switch_row(
        cfg,
        "Emoji button",
        Some("Emoji picker in the input line (Ctrl+. also opens it)"),
        g!(behavior.show_emoji_button),
    ));
    input.add(&spin_row(
        cfg,
        "Paste protection",
        Some("Ask before sending a paste of this many lines or more (0 = never ask)"),
        (0.0, 1000.0, 1.0),
        g!(interface.paste_confirm_lines),
    ));
    input.add(&switch_row(
        cfg,
        "History per buffer",
        Some("Up/Down recall lines sent in this buffer; Ctrl+Up/Down: all buffers"),
        g!(interface.history_per_buffer),
    ));
    input.add(&spin_row(
        cfg,
        "History size",
        Some("Lines remembered"),
        (1.0, 100_000.0, 50.0),
        g!(behavior.input_history_size),
    ));
    input.add(&switch_row(
        cfg,
        "Keep drafts",
        Some("Unsent text stays with its buffer when you switch"),
        g!(interface.keep_drafts),
    ));
    input
}

fn window_group(cfg: &Cfg) -> adw::PreferencesGroup {
    let win = group("Window", None);
    win.add(&switch_row(
        cfg,
        "Remember window size",
        Some("Restore the size and maximized state at startup"),
        g!(interface.remember_window_size),
    ));
    win.add(&switch_row(
        cfg,
        "Unread count in the title",
        Some("“(2) #channel — zchat” for highlights and private messages"),
        g!(interface.title_unread_count),
    ));
    let tray = switch_row(
        cfg,
        "Tray icon",
        Some("Unread and highlight counts in your desktop bar; restart to apply"),
        g!(behavior.tray_icon),
    );
    let close = switch_row(
        cfg,
        "Close to tray",
        Some("Closing the window keeps zchat running in the tray"),
        g!(behavior.close_to_tray),
    );
    let hidden = switch_row(
        cfg,
        "Start hidden in the tray",
        Some("Open the window from the tray icon"),
        g!(interface.start_hidden),
    );
    depends(&tray, &close);
    depends(&tray, &hidden);
    win.add(&tray);
    win.add(&close);
    win.add(&hidden);
    win
}

pub(in crate::ui) fn notifications_page(cfg: &Cfg) -> adw::PreferencesPage {
    let page = page("Notifications", "preferences-system-notifications-symbolic");

    page.add(&highlights_group(cfg));

    let rx = group(
        "Highlight patterns",
        Some("Regular expressions, one per line, case-insensitive, e.g. \\bdeploy(ed|ing)?\\b"),
    );
    let initial = cfg.borrow().interface.highlight_regex.join("\n");
    let c = cfg.clone();
    rx.add(&multiline_editor(&initial, move |text| {
        c.borrow_mut().interface.highlight_regex = text
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .map(String::from)
            .collect();
    }));
    page.add(&rx);

    page.add(&desktop_group(cfg));

    let sound = group("Sound", None);
    sound.add(&switch_row(
        cfg,
        "Beep",
        Some("The system bell on highlights"),
        g!(behavior.beep_on_highlight),
    ));
    let play = switch_row(
        cfg,
        "Play a sound",
        Some("On highlights and private messages (canberra-gtk-play, pw-play or paplay)"),
        g!(interface.sound),
    );
    let file = text_row(
        cfg,
        "Sound file",
        Some("Empty: the desktop's “new message” sound"),
        g!(interface.sound_file),
    );
    depends(&play, &file);
    let test = adw::ActionRow::builder().title("Test sound").build();
    let test_btn = gtk::Button::builder()
        .icon_name("media-playback-start-symbolic")
        .valign(gtk::Align::Center)
        .css_classes(["flat"])
        .build();
    {
        let cfg = cfg.clone();
        test_btn.connect_clicked(move |_| {
            let mut i: Interface = cfg.borrow().interface.clone();
            i.sound = true;
            crate::ui::activity::play_sound(&i);
        });
    }
    test.add_suffix(&test_btn);
    test.set_activatable_widget(Some(&test_btn));
    sound.add(&play);
    sound.add(&file);
    sound.add(&test);
    page.add(&sound);

    // Per-buffer levels set with /buffer notify, /mute or the buffer menu.
    let levels = group(
        "Per-buffer levels",
        Some("Set from a buffer's right-click menu, /mute or /buffer notify"),
    );
    let entries: Vec<(String, NotifyLevel)> = cfg
        .borrow()
        .interface
        .buffers
        .iter()
        .filter(|(_, p)| p.notify != NotifyLevel::All)
        .map(|(k, p)| (k.clone(), p.notify))
        .collect();
    if entries.is_empty() {
        levels.add(
            &adw::ActionRow::builder()
                .title("Every buffer notifies normally")
                .build(),
        );
    }
    for (key, lvl) in entries {
        let labels: Vec<&str> = NotifyLevel::ALL.iter().map(|l| l.label()).collect();
        let row = adw::ComboRow::builder()
            .title(esc(&key))
            .model(&gtk::StringList::new(&labels))
            .selected(NotifyLevel::ALL.iter().position(|l| *l == lvl).unwrap_or(0) as u32)
            .build();
        let c = cfg.clone();
        row.connect_selected_notify(move |r| {
            if let Some(l) = NotifyLevel::ALL.get(r.selected() as usize).copied() {
                let mut cfg = c.borrow_mut();
                let mut p = cfg.interface.buffers.get(&key).cloned().unwrap_or_default();
                p.notify = l;
                if p.is_default() {
                    cfg.interface.buffers.remove(&key);
                } else {
                    cfg.interface.buffers.insert(key.clone(), p);
                }
            }
        });
        levels.add(&row);
    }
    page.add(&levels);

    page
}

fn highlights_group(cfg: &Cfg) -> adw::PreferencesGroup {
    let hl = group(
        "Highlights",
        Some("Your nick always counts. Networks can override these in the Network List"),
    );
    hl.add(&list_row(
        cfg,
        "Highlight words",
        Some("Comma-separated; whole-word, case-insensitive"),
        g!(behavior.highlight_words),
    ));
    hl.add(&list_row(
        cfg,
        "Never highlight from",
        Some("Comma-separated nicks (e.g. bots)"),
        g!(behavior.highlight_ignore_nicks),
    ));
    hl
}

fn desktop_group(cfg: &Cfg) -> adw::PreferencesGroup {
    let desk = group(
        "Desktop notifications",
        Some("Clicking one opens its buffer"),
    );
    desk.add(&switch_row(
        cfg,
        "On highlights",
        None,
        g!(behavior.notify_on_highlight),
    ));
    desk.add(&switch_row(
        cfg,
        "On private messages",
        None,
        g!(behavior.notify_on_private),
    ));
    desk.add(&switch_row(
        cfg,
        "Also while zchat is focused",
        Some("For buffers other than the one you are reading"),
        g!(interface.notify_when_focused),
    ));
    desk.add(&switch_row(
        cfg,
        "Show message text",
        Some("Off: only who and where"),
        g!(interface.notify_show_text),
    ));
    desk
}
