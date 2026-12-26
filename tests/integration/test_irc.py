"""zchat's IRC engine (src/irc/client.rs — shared by the GUI and the core),
driven headless through zchat-core against fakeircd.

Spec items: 3 (IPv6 / bind host / TLS trust), 4 (multi-network), 6 (WHOIS
numerics), 7 (encodings, emoji, long lines), 10 (per-network overrides),
15 (WHO hostnames, ban list), plus modern-IRC features (SASL, STS, CAP).
"""

import base64
import socket
import time
import unittest

from harness import (CoreProcess, FakeIrcd, Sandbox, config_toml, fake_network, make_cert,
                     wait_until)
from fakeircd import DEFAULT_CAPS, Member, make_ca_and_leaf

IDENT = {"nick": "zq", "username": "zqu", "realname": "Zed Q"}
CHANS = [{"name": "#test", "topic": "Fake topic", "members": ["@ChanServ", "alice", "+bob"]}]


def has_ipv6() -> bool:
    try:
        s = socket.socket(socket.AF_INET6)
        s.bind(("::1", 0))
        s.close()
        return True
    except OSError:
        return False


class IrcBase(unittest.TestCase):
    def setUp(self):
        self.sb = Sandbox()
        self.irc = FakeIrcd()
        self.core = None
        self.clients = []

    def tearDown(self):
        for c in self.clients:
            c.close()
        if self.core:
            self.core.stop()
        self.irc.stop()
        self.sb.cleanup()

    def network(self, name="alpha", listen=(("127.0.0.1", 0, False),), **kw):
        kw.setdefault("channels", CHANS)
        return self.irc.add_network(name, list(listen), **kw)

    def run_core(self, networks, identity=IDENT, behavior=None, identd_port=0):
        behavior = behavior or {"away_on_detach": False}
        self.irc.start()
        nets = [n(self) if callable(n) else n for n in networks]
        self.core = CoreProcess(self.sb, config_toml(identity=identity, behavior=behavior, networks=nets,
                                                     identd_port=identd_port))
        self.core.start()
        return self.core

    def attach(self, backlog=0):
        c = self.core.attach(backlog=backlog)
        self.clients.append(c)
        c.backlog_done()
        return c

    def cert(self):
        return make_cert(str(self.sb.root / "certs"))


class TestRegistrationAndCaps(IrcBase):
    def test_cap_negotiation(self):
        net = self.network()
        self.run_core([lambda t: fake_network("alpha", net.ports[0], autojoin=["#test"])])
        net.wait_registered()
        req = net.wait_sent(r"^CAP REQ :")
        for cap in ("multi-prefix", "server-time", "away-notify", "extended-join", "userhost-in-names"):
            self.assertIn(cap, req)
        self.assertNotIn("sasl", req, "SASL requested though not configured")
        net.wait_sent(r"^CAP END$")

    def test_multiline_cap_ls(self):
        net = self.network(cap_ls_multiline=True)
        self.run_core([lambda t: fake_network("alpha", net.ports[0])])
        net.wait_registered()
        req = net.wait_sent(r"^CAP REQ :")
        self.assertIn("multi-prefix", req)
        self.assertIn("message-tags", req)

    def test_server_password(self):
        net = self.network(require_pass="s3cret")
        self.irc.start()
        cfg = fake_network("alpha", net.ports[0])
        cfg["servers"][0]["password"] = "s3cret"
        self.core = CoreProcess(self.sb, config_toml(identity=IDENT, networks=[cfg])).start()
        net.wait_sent(r"^PASS s3cret$")
        net.wait_registered()

    def test_user_modes_after_connect(self):
        net = self.network()
        self.run_core([lambda t: fake_network("alpha", net.ports[0], user_modes="+iw")])
        net.wait_sent(r"^MODE zq \+iw$")

    def test_per_network_identity_overrides(self):
        """Spec 10: per-network values win; unset ones fall back to global."""
        net = self.network()
        self.run_core([lambda t: fake_network("alpha", net.ports[0], nick="zalpha", realname="Alpha Real")])
        net.wait_sent(r"^NICK zalpha$")
        net.wait_sent(r"^USER zqu \S+ \S+ :Alpha Real$")  # username from [identity]

    def test_alt_nicks_then_underscore(self):
        net = self.network(taken_nicks=["zq", "zq2"])
        self.run_core([lambda t: fake_network("alpha", net.ports[0], alt_nicks=["zq2"])])
        net.wait_sent(r"^NICK zq2$")
        net.wait_sent(r"^NICK zq(?!2$)\S+$")  # generated fallback after the list
        net.wait_registered()


class TestSasl(IrcBase):
    def tls(self, **kw):
        cert = self.cert()
        return self.network(listen=[("127.0.0.1", 0, True)], cert=cert, **kw)

    def test_sasl_plain_refused_over_plaintext(self):
        net = self.network(sasl_accounts={"acct": "pw"})
        self.run_core([lambda t: fake_network("alpha", net.ports[0], sasl="plain", sasl_account="acct",
                                              sasl_password="pw")])
        net.wait_registered()
        net.assert_not_sent(r"^AUTHENTICATE", within=1.0)

    def test_sasl_plain_success(self):
        net = self.tls(sasl_accounts={"acct": "pässword"})
        self.run_core([lambda t: fake_network("alpha", net.ports[0], tls=True, tls_verify="insecure",
                                              sasl="plain", sasl_account="acct", sasl_password="pässword")])
        net.wait_sent(r"^CAP REQ :.*\bsasl\b")
        net.wait_sent(r"^AUTHENTICATE PLAIN$")
        payload = net.wait_sent(r"^AUTHENTICATE [A-Za-z0-9+/=]{8,}$").split()[1]
        self.assertEqual(base64.b64decode(payload), "acct\0acct\0pässword".encode())
        net.wait_sent(r"903 zq", direction="out")
        net.wait_registered()
        c = self.attach(backlog=50)  # Sasl event is not stored in backlog; check registration only
        self.assertTrue(c.welcome()["nets"][0]["connected"])

    def test_sasl_plain_failure_still_registers(self):
        net = self.tls(sasl_accounts={"acct": "right"})
        self.run_core([lambda t: fake_network("alpha", net.ports[0], tls=True, tls_verify="insecure",
                                              sasl="plain", sasl_account="acct", sasl_password="wrong")])
        net.wait_sent(r"904 ", direction="out")
        net.wait_sent(r"^CAP END$")
        net.wait_registered()

    def test_sasl_external_with_client_cert(self):
        srv = self.cert()
        cli = make_cert(str(self.sb.root / "client"), cn="zqclient")
        srv["client_ca"] = cli["cert"]
        net = self.network(listen=[("127.0.0.1", 0, True)], cert=srv)
        self.run_core([lambda t: fake_network("alpha", net.ports[0], tls=True, tls_verify="insecure",
                                              sasl="external", tls_client_cert=cli["cert"],
                                              tls_client_key=cli["key"])])
        net.wait_sent(r"^AUTHENTICATE EXTERNAL$")
        net.wait_sent(r"903 ", direction="out")
        net.wait_registered()


class TestTls(IrcBase):
    def tls_net(self, cert=None):
        cert = cert or self.cert()
        return self.network(listen=[("127.0.0.1", 0, True)], cert=cert), cert

    def test_system_verify_rejects_self_signed(self):
        net, cert = self.tls_net()
        self.irc.start()
        cfg = fake_network("alpha", net.ports[0], tls=True, autoconnect=False)  # tls_verify = system
        self.core = CoreProcess(self.sb, config_toml(identity=IDENT, networks=[cfg])).start()
        c = self.attach()
        netcfg = c.welcome()["networks"][0]
        c.cmd(1, {"Connect": {"network": netcfg, "server_index": 0, "nick": "zq", "alt_nicks": [],
                              "username": "zqu", "realname": "Zed Q", "quit_message": "bye"}})
        ev = c.wait_event("CertRejected")
        rej = c.events("CertRejected")[0][1]["CertRejected"]
        self.assertEqual(rej["fingerprint"].replace(":", "").lower(),
                         cert["fingerprint"].replace(":", "").lower())
        self.assertTrue(ev)
        self.assertEqual(net.registered_clients(), [])

    def test_pinned_fingerprint_accepts(self):
        net, cert = self.tls_net()
        self.run_core([lambda t: fake_network("alpha", net.ports[0], tls=True, tls_verify="pinned",
                                              tls_fingerprints=[cert["fingerprint"]])])
        net.wait_registered()

    def test_pinned_wrong_fingerprint_rejects(self):
        net, cert = self.tls_net()
        self.run_core([lambda t: fake_network("alpha", net.ports[0], tls=True, tls_verify="pinned",
                                              tls_fingerprints=["00" * 32])])
        time.sleep(2)
        self.assertEqual(net.registered_clients(), [])

    def test_insecure_accepts(self):
        net, _ = self.tls_net()
        self.run_core([lambda t: fake_network("alpha", net.ports[0], tls=True, tls_verify="insecure")])
        net.wait_registered()

    def test_tofu_trusts_first_cert(self):
        net, cert = self.tls_net()
        self.run_core([lambda t: fake_network("alpha", net.ports[0], tls=True, tls_verify="tofu")])
        net.wait_registered()

    def test_private_ca_file(self):
        pki = make_ca_and_leaf(str(self.sb.root / "pki"))
        net, _ = self.tls_net(cert={"cert": pki["cert"], "key": pki["key"], "fingerprint": pki["fingerprint"]})
        self.run_core([lambda t: fake_network("alpha", net.ports[0], host="localhost", tls=True,
                                              tls_ca_file=pki["ca"])])
        net.wait_registered()

    def test_tls13_minimum(self):
        net, _ = self.tls_net()
        self.run_core([lambda t: fake_network("alpha", net.ports[0], tls=True, tls_verify="insecure",
                                              tls_min_version="1.3")])
        net.wait_registered()

    def test_sts_upgrade(self):
        cert = self.cert()
        tls_net = self.network("alpha", listen=[("127.0.0.1", 0, False), ("127.0.0.1", 0, True)], cert=cert)
        # Bind first so we know the TLS port, then advertise it.
        self.irc.start()
        tls_port = tls_net.ports[1]
        tls_net.caps.append(f"sts=port={tls_port},duration=60")
        cfg = fake_network("alpha", tls_net.ports[0], tls_verify="insecure")
        self.core = CoreProcess(self.sb, config_toml(identity=IDENT, networks=[cfg])).start()
        wait_until(lambda: any(not c.tls for c in tls_net.conns.values()), what="plaintext connect")
        wait_until(lambda: any(c.tls and c.registered for c in tls_net.conns.values()), timeout=15,
                   what="registered over TLS after STS")


@unittest.skipUnless(has_ipv6(), "no IPv6 loopback")
class TestIpv6AndBinding(IrcBase):
    def test_ipv6_literal(self):
        net = self.network(listen=[("::1", 0, False)])
        self.run_core([lambda t: fake_network("alpha", net.ports[0], host="::1")])
        net.wait_registered()
        self.assertEqual(net.peer_addrs[0], "::1")

    def test_ipv6_tls_pinned(self):
        cert = self.cert()
        net = self.network(listen=[("::1", 0, True)], cert=cert)
        self.run_core([lambda t: fake_network("alpha", net.ports[0], host="::1", tls=True,
                                              tls_verify="pinned", tls_fingerprints=[cert["fingerprint"]])])
        net.wait_registered()

    def test_bind_host_ipv6(self):
        net = self.network(listen=[("::1", 0, False)])
        self.run_core([lambda t: fake_network("alpha", net.ports[0], host="::1", bind_host="::1",
                                              ip_family="v6")])
        net.wait_registered()
        self.assertEqual(net.peer_addrs[0], "::1")

    def test_ip_family_selects_address(self):
        # Same port on both families is not guaranteed free; use two networks.
        v4 = self.network("v4", listen=[("127.0.0.1", 0, False)])
        v6 = self.network("v6", listen=[("::1", 0, False)])
        self.run_core([lambda t: fake_network("v4", v4.ports[0], host="127.0.0.1", ip_family="v4",
                                              bind_host="127.0.0.1"),
                       lambda t: fake_network("v6", v6.ports[0], host="::1", ip_family="v6")])
        v4.wait_registered()
        v6.wait_registered()
        self.assertEqual(v4.peer_addrs[0], "127.0.0.1")


class TestMultiNetwork(IrcBase):
    def test_two_networks_at_once(self):
        a = self.network("alpha")
        b = self.network("beta", channels=[{"name": "#beta", "members": ["zed"]}])
        self.run_core([lambda t: fake_network("alpha", a.ports[0], autojoin=["#test"]),
                       lambda t: fake_network("beta", b.ports[0], autojoin=["#beta"], nick="zqbeta")])
        a.wait_registered()
        b.wait_registered()
        b.wait_sent(r"^NICK zqbeta$")
        a.wait_sent(r"^JOIN #test")
        b.wait_sent(r"^JOIN #beta")
        c = self.attach()
        nets = {n["name"]: n["id"] for n in c.welcome()["nets"]}
        self.assertEqual(set(nets), {"alpha", "beta"})
        self.assertNotEqual(nets["alpha"], nets["beta"])
        b.user_msg("zed", "#beta", "on beta")
        a.user_msg("alice", "#test", "on alpha")
        c.wait_event("Privmsg", lambda e: e["text"] == "on beta")
        c.wait_event("Privmsg", lambda e: e["text"] == "on alpha")
        by_text = {ev["Privmsg"]["text"]: n for n, ev in c.events("Privmsg")}
        self.assertEqual(by_text["on beta"], nets["beta"])
        self.assertEqual(by_text["on alpha"], nets["alpha"])
        # Commands go to the right network only.
        c.cmd(nets["beta"], {"Privmsg": {"target": "#beta", "text": "only beta"}})
        b.wait_sent(r"^PRIVMSG #beta :only beta$")
        a.assert_not_sent(r"only beta", within=0.5)


class TestEncodingAndText(IrcBase):
    def setUp(self):
        super().setUp()

    def start(self, **netkw):
        self.net = self.network()
        self.run_core([lambda t: fake_network("alpha", self.net.ports[0], autojoin=["#test"], **netkw)])
        self.net.wait_registered()
        self.net.wait_sent(r"^JOIN #test")
        time.sleep(0.2)
        self.c = self.attach()
        self.nid = self.c.welcome()["nets"][0]["id"]

    def test_utf8_default_and_emoji_roundtrip(self):
        self.start()
        text = "hej 😀 👩‍👩‍👧 🇸🇪 räksmörgås"
        self.net.user_msg("alice", "#test", text)
        self.c.wait_event("Privmsg", lambda e: e["text"] == text)
        self.c.cmd(self.nid, {"Privmsg": {"target": "#test", "text": text}})
        got = self.net.wait_sent(rb"^PRIVMSG #test :", raw=True)
        self.assertEqual(got.split(b" :", 1)[1].decode("utf-8"), text)

    def test_invalid_utf8_falls_back_to_cp1252(self):
        self.start()
        self.net.inject(b":alice!a@h PRIVMSG #test :r\xe4ksm\xf6rg\xe5s \x80")
        self.c.wait_event("Privmsg", lambda e: e["text"] == "räksmörgås €")

    def test_latin1_network_encoding(self):
        self.start(encoding="ISO-8859-1")
        self.net.inject(b":alice!a@h PRIVMSG #test :gr\xfc\xdfe")
        self.c.wait_event("Privmsg", lambda e: e["text"] == "grüße")
        self.c.cmd(self.nid, {"Privmsg": {"target": "#test", "text": "smörgås"}})
        self.net.wait_sent(rb"^PRIVMSG #test :sm\xf6rg\xe5s$", raw=True)

    def test_other_encodings(self):
        self.start(encoding="KOI8-R")
        self.c.cmd(self.nid, {"Privmsg": {"target": "#test", "text": "привет"}})
        self.net.wait_sent(b"^PRIVMSG #test :" + "привет".encode("koi8_r") + b"$", raw=True)

    def test_long_message_split_on_utf8_boundaries(self):
        self.start()
        text = ("ord " * 80 + "😀" * 60 + " 👩‍👩‍👧" * 30).strip()
        self.c.cmd(self.nid, {"Privmsg": {"target": "#test", "text": text}})
        time.sleep(1.0)
        lines = [l for l in self.net.sent_raw() if l.startswith(b"PRIVMSG #test :")]
        self.assertGreater(len(lines), 1)
        for l in lines:
            self.assertLessEqual(len(l) + 2, 512)
            l.decode("utf-8")  # every piece is valid UTF-8 on its own
            self.assertFalse(l.endswith("\u200d".encode()), "split inside a ZWJ sequence")
        joined = "".join(l.split(b" :", 1)[1].decode() for l in lines).replace(" ", "")
        self.assertEqual(joined, text.replace(" ", ""))

    def test_incoming_overlong_line(self):
        self.start()
        body = self.net.long_line("#test", total_bytes=2048)
        self.c.wait_event("Privmsg", lambda e: e["from"] == "longuser")
        self.net.user_msg("alice", "#test", "still alive")
        self.c.wait_event("Privmsg", lambda e: e["text"] == "still alive")
        self.assertTrue(body)

    def test_ctcp_action_and_formatting_passthrough(self):
        self.start()
        self.net.user_msg("alice", "#test", "\x01ACTION waves\x01")
        self.c.wait_event("Privmsg", lambda e: e["text"] == "\x01ACTION waves\x01")
        self.net.user_msg("alice", "#test", "\x02bold\x02 \x0304red\x03")
        self.c.wait_event("Privmsg", lambda e: "\x0304red" in e["text"])


class TestChannelInfo(IrcBase):
    """Data the channel-settings window (spec 15) and WHOIS (spec 6) rely on."""

    def start(self):
        self.net = self.network(channels=[{"name": "#test", "topic": "t", "members": ["@ChanServ", "alice", "+bob"],
                                           "bans": ["*!*@bad.example", "evil!*@*"]}],
                                whois={"alice": {"account": "alice_acct"}})
        self.run_core([lambda t: fake_network("alpha", self.net.ports[0], autojoin=["#test"],
                                              rejoin_on_kick=True)])
        self.net.wait_registered()
        self.net.wait_sent(r"^JOIN #test")
        time.sleep(0.2)
        self.c = self.attach()
        self.nid = self.c.welcome()["nets"][0]["id"]

    def test_whois_numerics(self):
        self.start()
        self.c.raw(self.nid, "WHOIS alice")
        self.net.wait_sent(r"^WHOIS alice")
        for code in (311, 319, 312, 330, 318):
            self.c.wait_event("Numeric", lambda e, code=code: e["code"] == code)

    def test_ban_list(self):
        self.start()
        self.c.raw(self.nid, "MODE #test +b")
        bans = []
        self.c.wait_event("Numeric", lambda e: e["code"] == 368)
        bans = [ev["Numeric"]["text"] for _, ev in self.c.events("Numeric") if ev["Numeric"]["code"] == 367]
        self.assertEqual(len(bans), 2, bans)
        self.assertTrue(any("*!*@bad.example" in b for b in bans))

    def test_who_hostnames(self):
        self.start()
        self.c.raw(self.nid, "WHO #test")
        self.c.wait_event("Numeric", lambda e: e["code"] == 315)
        who = [ev["Numeric"]["text"] for _, ev in self.c.events("Numeric") if ev["Numeric"]["code"] == 352]
        self.assertTrue(any("alice.users.test" in w for w in who), who)

    def test_channel_modes_query(self):
        self.start()
        self.c.raw(self.nid, "MODE #test")
        self.c.wait_event("Numeric", lambda e: e["code"] == 324)

    def test_netsplit_quits(self):
        self.start()
        gone = self.net.netsplit(["alice", "bob"])
        self.assertEqual(gone, ["alice", "bob"])
        for n in gone:
            self.c.wait_event("Quit", lambda e, n=n: e["who"] == n and "split" in (e["reason"] or "") or
                              (e["who"] == n and "fake.test" in (e["reason"] or "")))

    def test_kick_rejoin(self):
        self.start()
        m = self.net.mark()
        self.net.channels["#test"].members.pop("zq", None)
        self.net.inject(":ChanServ!cs@services.test KICK #test zq :bye")
        # Not instantly (a few seconds later).
        self.net.assert_not_sent(r"^JOIN #test", within=1.5, since=m)
        self.net.wait_sent(r"^JOIN #test", since=m, timeout=15)

    def test_topic_change_carries_the_setter(self):
        self.start()
        self.net.inject(":alice!a@alice.users.test TOPIC #test :brand new")
        self.c.wait_event("Topic", lambda e: e["topic"] == "brand new" and e.get("by") == "alice")
        # The topic sent on request has no setter; 333 says who set it.
        m = self.c.mark()
        self.c.raw(self.nid, "TOPIC #test")
        self.c.wait_event("Topic", lambda e: e["channel"] == "#test" and e.get("by") is None, since=m)
        self.c.wait_event("Numeric", lambda e: e["code"] == 333, since=m)

    def test_replies_about_other_channels_add_no_channel(self):
        self.net = self.network(channels=CHANS + [{"name": "#other", "topic": "elsewhere",
                                                   "members": ["@erin", "frank"]}])
        self.run_core([lambda t: fake_network("alpha", self.net.ports[0], autojoin=["#test"])])
        self.net.wait_registered()
        self.net.wait_sent(r"^JOIN #test")
        time.sleep(0.2)
        c = self.attach()
        nid = c.welcome()["nets"][0]["id"]
        c.raw(nid, "TOPIC #other")
        c.wait_event("Topic", lambda e: e["channel"] == "#other")
        c.raw(nid, "NAMES #other")
        c.wait_event("Names", lambda e: e["channel"] == "#other" and "@erin" in e["names"])
        c.wait_event("Numeric", lambda e: e["code"] == 366)
        d = self.attach()
        chans = [ch["name"] for ch in d.welcome()["nets"][0]["channels"]]
        self.assertEqual(chans, ["#test"])

    def test_links(self):
        self.start()
        self.c.raw(self.nid, "LINKS")
        self.c.wait_event("Numeric", lambda e: e["code"] == 364)
        self.c.wait_event("Numeric", lambda e: e["code"] == 365)

    def test_reconnect_and_rejoin_after_drop(self):
        self.net = self.network()
        self.run_core([lambda t: fake_network("alpha", self.net.ports[0], autojoin=["#test"],
                                              auto_reconnect=True, reconnect_delay_secs=1)])
        self.net.wait_registered()
        self.net.wait_sent(r"^JOIN #test")
        m = self.net.mark()
        self.net.drop_clients()
        self.net.wait_sent(r"^NICK zq", since=m, timeout=15)
        self.net.wait_sent(r"^JOIN #test", since=m, timeout=10)

    def test_flood_control_paces_output(self):
        self.net = self.network()
        self.run_core([lambda t: fake_network("alpha", self.net.ports[0], autojoin=["#test"],
                                              flood_burst=3, flood_interval_ms=300)])
        self.net.wait_registered()
        time.sleep(0.5)
        c = self.attach()
        nid = c.welcome()["nets"][0]["id"]
        t0 = time.time()
        for i in range(8):
            c.cmd(nid, {"Privmsg": {"target": "#test", "text": f"flood {i}"}})
        self.net.wait_sent(r"^PRIVMSG #test :flood 7$", timeout=10)
        self.assertGreater(time.time() - t0, 1.0, "8 lines with burst 3 / 300 ms went out too fast")


def free_port() -> int:
    s = socket.socket()
    s.bind(("127.0.0.1", 0))
    port = s.getsockname()[1]
    s.close()
    return port


def port_open(port: int) -> bool:
    with socket.socket() as s:
        return s.connect_ex(("127.0.0.1", port)) == 0


def ident_query(port: int, ours: int, theirs: int, timeout=5.0) -> str:
    """Ask the identd on localhost, as the IRC server would."""
    with socket.create_connection(("127.0.0.1", port), timeout=timeout) as s:
        s.sendall(f"{ours}, {theirs}\r\n".encode())
        buf = b""
        while not buf.endswith(b"\n"):
            d = s.recv(512)
            if not d:
                break
            buf += d
    return buf.decode().strip()


class TestIdentd(IrcBase):
    def test_answers_for_the_cores_connection_then_forgets_it(self):
        self.net = self.network()
        port = free_port()
        self.run_core([lambda t: fake_network("alpha", self.net.ports[0], autojoin=["#test"])],
                      identd_port=port)
        conn = self.net.wait_registered()
        ours, theirs = conn.addr[1], self.net.ports[0]
        # The identd comes up a moment after the core: retry the connect only.
        wait_until(lambda: port_open(port), what="identd listening")
        self.assertEqual(ident_query(port, ours, theirs), f"{ours}, {theirs} : USERID : UNIX : zqu")
        # Other ports, and nonsense, are not answered with a user.
        self.assertIn("NO-USER", ident_query(port, ours + 1, theirs))
        self.assertIn("NO-USER", ident_query(port, ours, theirs + 1))
        self.assertIn("INVALID-PORT", ident_query(port, 0, theirs))
        # Once the connection is gone, so is the answer.
        c = self.attach()
        nid = c.welcome()["nets"][0]["id"]
        c.cmd(nid, "Disconnect")
        wait_until(lambda: "NO-USER" in ident_query(port, ours, theirs), what="connection forgotten")

    def test_each_failover_connection_is_registered_by_its_own_ports(self):
        self.net = self.network()
        port = free_port()
        self.run_core([lambda t: fake_network("alpha", self.net.ports[0], auto_reconnect=True,
                                              reconnect_delay_secs=1)], identd_port=port)
        first = self.net.wait_registered()
        ours1 = first.addr[1]
        wait_until(lambda: port_open(port), what="identd listening")
        m = self.net.mark()
        self.net.drop_clients()
        self.net.wait_sent(r"^NICK zq", since=m, timeout=15)
        wait_until(lambda: [c for c in self.net.registered_clients() if c.addr[1] != ours1],
                   what="second connection")
        ours2 = [c for c in self.net.registered_clients() if c.addr[1] != ours1][0].addr[1]
        wait_until(lambda: "USERID" in ident_query(port, ours2, self.net.ports[0]), what="new connection known")
        self.assertIn("NO-USER", ident_query(port, ours1, self.net.ports[0]))


class TestFailover(IrcBase):
    def test_dead_server_then_next_in_list(self):
        self.net = self.network()
        dead = free_port()
        def cfg(t):
            n = fake_network("alpha", self.net.ports[0], autojoin=["#test"], auto_reconnect=True,
                             reconnect_delay_secs=1)
            n["servers"] = [{"host": "127.0.0.1", "port": dead, "tls": False},
                            {"host": "127.0.0.1", "port": self.net.ports[0], "tls": False}]
            return n
        self.run_core([cfg])
        self.net.wait_registered()
        self.net.wait_sent(r"^JOIN #test", timeout=10)

    def test_lost_connection_moves_to_the_other_server(self):
        a = self.irc.add_network("alpha", [("127.0.0.1", 0, False)], channels=CHANS)
        b = self.irc.add_network("beta", [("127.0.0.1", 0, False)], channels=CHANS)
        def cfg(t):
            n = fake_network("multi", a.ports[0], autojoin=["#test"], auto_reconnect=True,
                             reconnect_delay_secs=1)
            n["servers"] = [{"host": "127.0.0.1", "port": a.ports[0], "tls": False},
                            {"host": "127.0.0.1", "port": b.ports[0], "tls": False}]
            return n
        self.run_core([cfg])
        a.wait_registered()
        a.drop_clients()
        b.wait_registered(timeout=15)
        b.wait_sent(r"^JOIN #test", timeout=10)

    def test_gives_up_after_max_attempts(self):
        self.net = self.network()
        dead = free_port()
        def cfg(t):
            n = fake_network("alpha", dead, auto_reconnect=True, reconnect_delay_secs=1,
                             reconnect_max_attempts=2)
            return n
        self.run_core([cfg])
        c = self.attach()
        c.welcome()
        time.sleep(4.5)
        n = len(c.events("Disconnected"))
        time.sleep(2.5)
        self.assertEqual(len(c.events("Disconnected")), n, "kept retrying past reconnect_max_attempts")
        self.assertEqual(self.net.registered_clients(), [])


class TestPresetNetworks(IrcBase):
    def test_preset_shaped_network_autojoins_its_channels(self):
        # IRCnet's shape: several servers (the first ones unreachable), plain
        # port, two autojoin channels.
        chans = CHANS + [{"name": "#isp", "topic": "", "members": ["carol"]}]
        self.net = self.network(channels=chans)
        dead = free_port()
        def cfg(t):
            n = fake_network("IRCnet", self.net.ports[0], autojoin=["#test", "#isp"],
                             auto_reconnect=True, reconnect_delay_secs=1)
            n["servers"] = [{"host": "127.0.0.1", "port": dead, "tls": False},
                            {"host": "127.0.0.1", "port": dead, "tls": False},
                            {"host": "127.0.0.1", "port": self.net.ports[0], "tls": False}]
            return n
        self.run_core([cfg])
        self.net.wait_registered(timeout=15)
        # One JOIN for the whole autojoin list.
        self.net.wait_sent(r"^JOIN #test,#isp\b", timeout=10)


class TestModernFeatures(IrcBase):
    """Features a modern client is expected to use (spec 3 'reasonable features
    of modern clients'). Failures here are gaps, not regressions."""

    def start(self, **kw):
        self.net = self.network(channels=[{"name": "#test", "members": ["alice"],
                                           "history": [(time.time() - 60, "alice!a@h", "old line")]}])
        self.run_core([lambda t: fake_network("alpha", self.net.ports[0], autojoin=["#test"], **kw)])
        self.net.wait_registered()

    def test_requests_batch_and_echo_message(self):
        self.start()
        req = " ".join(l for l in self.net.sent() if l.startswith("CAP REQ"))
        missing = [c for c in ("batch", "echo-message", "draft/chathistory") if c not in req]
        self.assertEqual(missing, [], f"caps not requested: {missing}; REQ was {req!r}")

    def test_uses_chathistory_on_join(self):
        self.start()
        self.net.wait_sent(r"^CHATHISTORY ", timeout=5)

    def test_uses_monitor_for_keep_nick(self):
        self.net = self.network(taken_nicks=["zq"])
        self.run_core([lambda t: fake_network("alpha", self.net.ports[0], alt_nicks=["zq_"])],
                      behavior={"keep_nick": True, "away_on_detach": False})
        self.net.wait_registered()
        self.net.wait_sent(r"^MONITOR \+ ?zq", timeout=5)

    def test_server_time_tag_used_for_backlog(self):
        self.start()
        c = self.attach()
        stamp = "2020-01-02T03:04:05.000Z"
        self.net.inject(f"@time={stamp} :alice!a@h PRIVMSG #test :timed")
        def stamp_of(m):
            if m.get("t") != "Event":
                return None
            ev = m["ev"]
            if "Replay" in ev and "Privmsg" in ev["Replay"]["ev"] and ev["Replay"]["ev"]["Privmsg"]["text"] == "timed":
                return ev["Replay"]["ts"]
            if "Privmsg" in ev and ev["Privmsg"]["text"] == "timed":
                return m["ts"]
            return None
        m = c.wait(lambda m: stamp_of(m) is not None, what="timed message")
        self.assertEqual(stamp_of(m), 1577934245, "server-time tag ignored (stamped with arrival time)")


def caps_with(*extra, sasl=None):
    """fakeircd's default caps plus `extra`, with `sasl` as the sasl cap value."""
    caps = [c for c in DEFAULT_CAPS if not c.startswith("sasl")] + list(extra)
    if sasl is not None:
        caps.append(sasl)
    return caps


class TestSaslScram(IrcBase):
    """SCRAM-SHA-256, mechanism fallback and sasl_required."""

    def tls(self, **kw):
        return self.network(listen=[("127.0.0.1", 0, True)], cert=self.cert(), **kw)

    def core_for(self, net, **kw):
        cfg = dict(tls=True, tls_verify="insecure", sasl="plain", sasl_account="acct")
        cfg.update(kw)
        self.run_core([lambda t: fake_network("alpha", net.ports[0], **cfg)])

    def test_scram_success(self):
        net = self.tls(sasl_accounts={"acct": "pässword"}, sasl_mechs=("PLAIN", "SCRAM-SHA-256"),
                       caps=caps_with(sasl="sasl=PLAIN,SCRAM-SHA-256"))
        self.core_for(net, sasl_password="pässword", sasl_scram=True)
        net.wait_sent(r"^AUTHENTICATE SCRAM-SHA-256$")
        net.wait_sent(r"903 zq", direction="out")
        net.wait_registered()
        # The password itself never went out.
        for l in net.sent():
            if l.startswith("AUTHENTICATE ") and len(l) > 15:
                self.assertNotIn("pässword".encode(), base64.b64decode(l.split()[1] + "=="))

    def test_scram_impostor_is_refused_and_required_disconnects(self):
        net = self.tls(sasl_accounts={"acct": "pw"}, sasl_mechs=("SCRAM-SHA-256",),
                       caps=caps_with(sasl="sasl=SCRAM-SHA-256"), scram_bad_signature=True)
        self.core_for(net, sasl_password="pw", sasl_scram=True, sasl_required=True,
                      auto_reconnect=True, reconnect_delay_secs=1)
        net.wait_sent(r"^AUTHENTICATE \*$")
        net.wait_sent(r"^QUIT ")
        m = net.mark()
        net.assert_not_sent(r"^NICK ", within=2.5, since=m)  # no reconnect
        self.assertFalse(net.registered_clients())
        c = self.core.attach(backlog=50)
        self.clients.append(c)
        c.backlog_done()
        self.assertFalse(c.welcome()["nets"][0]["connected"])
        disc = [ev["Disconnected"]["reason"] for _, ev in c.events("Disconnected", t="Backlog")]
        self.assertTrue(any("sasl_required" in r for r in disc), disc)

    def test_908_falls_back_to_plain(self):
        # SCRAM wanted, the server's CAP value lists nothing: 908 tells.
        net = self.tls(sasl_accounts={"acct": "pw"}, sasl_mechs=("PLAIN",), caps=caps_with(sasl="sasl"))
        self.core_for(net, sasl_password="pw", sasl_scram=True)
        net.wait_sent(r"^AUTHENTICATE SCRAM-SHA-256$")
        net.wait_sent(r"908 zq PLAIN", direction="out")
        net.wait_sent(r"^AUTHENTICATE PLAIN$")
        net.wait_sent(r"903 zq", direction="out")
        net.wait_registered()

    def test_required_wrong_password_disconnects(self):
        net = self.tls(sasl_accounts={"acct": "right"})
        self.core_for(net, sasl_password="wrong", sasl_required=True)
        net.wait_sent(r"904 ", direction="out")
        net.wait_sent(r"^QUIT ")
        net.assert_not_sent(r"^CAP END$", within=1.0)
        self.assertFalse(net.registered_clients())

    def test_not_required_wrong_password_still_registers(self):
        net = self.tls(sasl_accounts={"acct": "right"})
        self.core_for(net, sasl_password="wrong", sasl_required=False)
        net.wait_sent(r"904 ", direction="out")
        net.wait_registered()


class TestSessionMemoryAndIrcv3(IrcBase):
    def start(self, **kw):
        self.net = self.network(caps=caps_with("account-tag"),
                                channels=[{"name": "#test", "members": ["@ChanServ", "alice", "+bob"]}])
        self.run_core([lambda t: fake_network("alpha", self.net.ports[0], autojoin=["#test"], **kw)])
        self.net.wait_registered()
        self.net.wait_sent(r"^JOIN #test")
        time.sleep(0.2)
        self.c = self.core.attach(backlog=0, revision=3)
        self.clients.append(self.c)
        self.c.backlog_done()
        self.nid = self.c.welcome()["nets"][0]["id"]

    def test_away_is_resent_after_reconnect(self):
        self.start(auto_reconnect=True, reconnect_delay_secs=1)
        self.c.raw(self.nid, "AWAY :brb, lunch")
        self.net.wait_sent(r"^AWAY :brb, lunch$")
        m = self.net.mark()
        self.net.drop_clients()
        self.net.wait_sent(r"^NICK zq", since=m, timeout=15)
        self.net.wait_sent(r"^AWAY :brb, lunch$", since=m, timeout=10)
        # Back: not resent on the next reconnect.
        self.c.raw(self.nid, "AWAY")
        self.net.wait_sent(r"^AWAY$", since=m)
        m = self.net.mark()
        self.net.drop_clients()
        self.net.wait_sent(r"^JOIN #test", since=m, timeout=15)
        self.net.assert_not_sent(r"^AWAY :", within=1.0, since=m)

    def test_classic_netsplit_is_one_event(self):
        self.start()
        self.net.netsplit(["alice", "bob"])
        ev = self.c.wait_event("Netsplit", lambda e: sorted(e["nicks"]) == ["alice", "bob"])
        self.assertEqual(ev["ev"]["Netsplit"]["servers"], "hub.fake.test leaf.fake.test")
        self.assertFalse(self.c.events("Quit"), "split quits also came one by one")
        # The core's member list lost both.
        c2 = self.core.attach(backlog=0, revision=3)
        self.clients.append(c2)
        users = c2.welcome()["nets"][0]["channels"][0]["users"]
        self.assertFalse([u for u in users if u.lstrip("@+") in ("alice", "bob")], users)

    def test_accounts_are_tracked(self):
        self.start()
        self.assertIn("account-tag", " ".join(l for l in self.net.sent() if l.startswith("CAP REQ")))
        self.net.user_join("carol", "#test", account="carolacc")
        self.c.wait_event("UserState", lambda e: e["nick"] == "carol" and e["account"] == "carolacc")
        # The account tag on a message of someone we never saw join.
        self.net.channels["#test"].members["dave"] = Member(nick="dave", account="daveacc")
        self.net.user_msg("dave", "#test", "tagged")
        self.c.wait_event("UserState", lambda e: e["nick"] == "dave" and e["account"] == "daveacc")
        self.net.user_account("carol", "")
        self.c.wait_event("UserState", lambda e: e["nick"] == "carol" and e["account"] == "")
        self.net.user_account("carol", "carol2")
        self.c.wait_event("UserState", lambda e: e["nick"] == "carol" and e["account"] == "carol2")
        # The snapshot carries them (folded nick → facts).
        c2 = self.core.attach(backlog=0, revision=3)
        self.clients.append(c2)
        users = c2.welcome()["nets"][0]["info"]["users"]
        self.assertEqual(users.get("carol", {}).get("account"), "carol2", users)
        self.assertEqual(users.get("dave", {}).get("account"), "daveacc", users)
        # Quitting forgets.
        self.net.user_quit("carol")
        self.c.wait_event("Quit", lambda e: e["who"] == "carol")
        c3 = self.core.attach(backlog=0, revision=3)
        self.clients.append(c3)
        self.assertNotIn("carol", c3.welcome()["nets"][0]["info"]["users"])

    def test_typing_reactions_and_setname(self):
        self.start()
        self.net.user_tagmsg("alice", "#test", {"+typing": "active"})
        self.c.wait_event("Typing", lambda e: e["from"] == "alice" and e["state"] == "active")
        self.net.user_tagmsg("alice", "#test", {"+draft/react": "👍", "+draft/reply": "msg1"})
        self.c.wait_event("React", lambda e: e["reaction"] == "👍" and e["reply_to"] == "msg1")
        self.net.user_setname("bob", "Robert Tables")
        self.c.wait_event("Realname", lambda e: e["nick"] == "bob" and e["realname"] == "Robert Tables")
        # Typing is not kept in the backlog; the reaction is. Old clients get neither.
        c2 = self.core.attach(backlog=100, revision=3)
        self.clients.append(c2)
        c2.backlog_done()
        kinds = {next(iter(ev["Replay"]["ev"] if "Replay" in ev else ev)) for _, ev in c2.events(t="Backlog")}
        self.assertIn("React", kinds)
        self.assertNotIn("Typing", kinds)
        old = self.core.attach(backlog=100, revision=2)
        self.clients.append(old)
        old.backlog_done()
        self.net.user_tagmsg("alice", "#test", {"+typing": "active"})
        self.c.wait_event("Typing", lambda e: e["from"] == "alice", since=self.c.mark())
        time.sleep(0.3)
        self.assertFalse([1 for _, ev in old.events() if "Typing" in ev or "React" in ev])
        self.assertFalse([1 for _, ev in old.events(t="Backlog") if "React" in ev])


if __name__ == "__main__":
    unittest.main()
