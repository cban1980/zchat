//! A network's TLS settings: trust mode, pinned fingerprints, client
//! certificate.

use std::cell::Cell;
use std::rc::Rc;

use gtk::glib;

use crate::config::{Config, TlsVerify, TlsVersion};

use super::*;

fn tls_verify_hint(mode: TlsVerify) -> &'static str {
    match mode {
        TlsVerify::System => "Verify the chain against the system CAs (and the CA file below)",
        TlsVerify::Tofu => "The first certificate seen is pinned automatically",
        TlsVerify::Pinned => "Only certificates whose SHA-256 fingerprint is pinned below",
        TlsVerify::Insecure => "Any certificate is accepted: no protection against interception",
    }
}

/// The "TLS / Certificates" and "Pinned fingerprints" groups.
/// Returns a closure that refreshes the groups' sensitivity from whether
/// any of the network's servers uses TLS; call it when the servers change.
pub(in crate::ui) fn tls_groups(
    ctx: &Rc<NetCtx>,
    idx: usize,
    prefs: &adw::PreferencesPage,
) -> Rc<dyn Fn()> {
    let cfg = &ctx.cfg;
    let tls = group("TLS / Certificates", None);

    // Trust mode, with a warning (and revert on cancel) for Insecure.
    let verify_acc = accessor(nf!(idx, tls_verify));
    let current = read(cfg, &verify_acc).unwrap_or_default();
    let labels: Vec<&str> = TlsVerify::ALL.iter().map(|m| m.label()).collect();
    let trust = adw::ComboRow::builder()
        .title("Certificate trust")
        .subtitle(tls_verify_hint(current))
        .model(&gtk::StringList::new(&labels))
        .selected(
            TlsVerify::ALL
                .iter()
                .position(|m| *m == current)
                .unwrap_or(0) as u32,
        )
        .build();
    tls.add(&trust);

    // Pinned fingerprints, in their own group so they can be emphasised.
    let fp_group = group("Pinned fingerprints", None);
    let fp_list = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .css_classes(["boxed-list"])
        .build();
    fp_group.add(&fp_list);
    let fp_state = Rc::new(FingerprintUi {
        cfg: cfg.clone(),
        idx,
        list: fp_list,
        group: fp_group.clone(),
    });
    fp_state.rebuild();

    let prev = Rc::new(Cell::new(current));
    let guard = Rc::new(Cell::new(false));
    {
        let cfg = cfg.clone();
        let dialog = ctx.dialog.clone();
        let fp_state = fp_state.clone();
        trust.connect_selected_notify(move |row| {
            if guard.get() {
                return;
            }
            let Some(&mode) = TlsVerify::ALL.get(row.selected() as usize) else {
                return;
            };
            let apply = {
                let cfg = cfg.clone();
                let row = row.clone();
                let prev = prev.clone();
                let fp_state = fp_state.clone();
                move || {
                    write(&cfg, &nf!(idx, tls_verify), mode);
                    prev.set(mode);
                    row.set_subtitle(tls_verify_hint(mode));
                    fp_state.rebuild();
                }
            };
            if mode == TlsVerify::Insecure && prev.get() != TlsVerify::Insecure {
                let revert = {
                    let row = row.clone();
                    let prev = prev.clone();
                    let guard = guard.clone();
                    move || {
                        let pos = TlsVerify::ALL
                            .iter()
                            .position(|m| *m == prev.get())
                            .unwrap_or(0);
                        guard.set(true);
                        row.set_selected(pos as u32);
                        guard.set(false);
                    }
                };
                confirm_or_cancel(
                    &dialog,
                    "Accept any certificate?",
                    "zchat will not verify the server's certificate. Anyone between you and the \
                     server can read and change your traffic, including passwords. Prefer \
                     “Trust on first use” or pinning a fingerprint for self-signed servers.",
                    "Accept Any Certificate",
                    apply,
                    revert,
                );
            } else {
                apply();
            }
        });
    }

    let ca = path_row(
        cfg,
        "CA file",
        Some("Extra PEM CA bundle to trust in addition to the system CAs"),
        PathKind::PemFile,
        nf!(idx, tls_ca_file),
    );
    let cert = path_row(
        cfg,
        "Client certificate",
        Some("PEM certificate for CertFP / SASL EXTERNAL (may include the key)"),
        PathKind::PemFile,
        nf!(idx, tls_client_cert),
    );
    let key = path_row(
        cfg,
        "Client key",
        Some("PEM private key; empty = taken from the certificate file"),
        PathKind::PemFile,
        nf!(idx, tls_client_key),
    );
    let min_ver = combo_row(
        cfg,
        "Minimum TLS version",
        None,
        &TlsVersion::ALL,
        TlsVersion::label,
        nf!(idx, tls_min_version),
    );
    let sni = switch_row(
        cfg,
        "Send SNI",
        Some("Send the server name in the TLS handshake"),
        nf!(idx, tls_sni),
    );
    let sts = switch_row(
        cfg,
        "Honor STS",
        Some("Upgrade to TLS when a server advertises a Strict Transport Security policy"),
        nf!(idx, sts),
    );
    tls.add(&ca);
    tls.add(&cert);
    tls.add(&key);
    tls.add(&min_ver);
    tls.add(&sni);
    tls.add(&sts);

    // Everything except STS only matters when some server uses TLS.
    let dependents: [gtk::Widget; 7] = [
        trust.upcast(),
        ca,
        cert,
        key,
        min_ver.upcast(),
        sni.upcast(),
        fp_group.clone().upcast(),
    ];
    let update: Rc<dyn Fn()> = {
        let cfg = cfg.clone();
        let tls = tls.clone();
        Rc::new(move || {
            let any_tls = cfg
                .borrow()
                .networks
                .get(idx)
                .is_some_and(|n| n.servers.iter().any(|s| s.tls));
            for w in &dependents {
                w.set_sensitive(any_tls);
            }
            tls.set_description(Some(if any_tls {
                "Applies to the servers that use TLS"
            } else {
                "No server uses TLS, so these settings are inactive"
            }));
        })
    };
    update();

    prefs.add(&tls);
    prefs.add(&fp_group);
    update
}

/// The editable list of pinned certificate fingerprints for one network.
struct FingerprintUi {
    pub(in crate::ui::prefs) cfg: Cfg,
    pub(in crate::ui::prefs) idx: usize,
    pub(in crate::ui::prefs) list: gtk::ListBox,
    pub(in crate::ui::prefs) group: adw::PreferencesGroup,
}

impl FingerprintUi {
    fn rebuild(self: &Rc<Self>) {
        let idx = self.idx;
        let (fps, mode) = {
            let c = self.cfg.borrow();
            c.networks
                .get(idx)
                .map(|n| (n.tls_fingerprints.clone(), n.tls_verify))
                .unwrap_or_default()
        };
        let pinned = mode == TlsVerify::Pinned;

        let desc = match (pinned, fps.is_empty()) {
            (true, true) => {
                "Required in this mode. No fingerprints are pinned yet, so connecting will fail"
            }
            (true, false) => "Required in this mode: only these certificates are accepted",
            (false, _) => "SHA-256 certificate fingerprints that are always accepted",
        };
        self.group.set_description(Some(desc));
        if pinned {
            self.list.add_css_class("accent");
        } else {
            self.list.remove_css_class("accent");
        }

        self.list.remove_all();
        for (i, fp) in fps.iter().enumerate() {
            let row = adw::ActionRow::builder()
                .title(fp.as_str())
                .use_markup(false)
                .title_selectable(true)
                .css_classes(["monospace", "property"])
                .build();
            if pinned {
                row.add_prefix(&gtk::Image::from_icon_name("channel-secure-symbolic"));
            }
            let remove = gtk::Button::builder()
                .icon_name("list-remove-symbolic")
                .tooltip_text("Remove fingerprint")
                .valign(gtk::Align::Center)
                .css_classes(["flat"])
                .build();
            let me = self.clone();
            remove.connect_clicked(move |_| {
                {
                    let mut c = me.cfg.borrow_mut();
                    if let Some(n) = c.networks.get_mut(me.idx) {
                        if i < n.tls_fingerprints.len() {
                            n.tls_fingerprints.remove(i);
                        }
                    }
                }
                me.rebuild();
            });
            row.add_suffix(&remove);
            self.list.append(&row);
        }

        let add = adw::EntryRow::builder()
            .title("Add fingerprint (SHA-256, hex)")
            .show_apply_button(true)
            .build();
        let me = self.clone();
        add.connect_apply(move |e| {
            let fp = e.text().trim().to_string();
            if fp.is_empty() {
                return;
            }
            {
                let mut c = me.cfg.borrow_mut();
                if let Some(n) = c.networks.get_mut(me.idx) {
                    if !n
                        .tls_fingerprints
                        .iter()
                        .any(|x| x.eq_ignore_ascii_case(&fp))
                    {
                        n.tls_fingerprints.push(fp);
                    }
                }
            }
            // Rebuilding destroys this row; do it once the signal has returned.
            let me = me.clone();
            glib::idle_add_local_once(move || me.rebuild());
        });
        self.list.append(&add);
    }
}
