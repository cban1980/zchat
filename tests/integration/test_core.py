"""Headless integration tests for the zchat-core bouncer (spec items 11, 15).

Run:  python3 -m unittest discover -s tests/integration -v
Slow tests (keep-nick waits for the core's 90 s timer) need ZCHAT_SLOW=1.
"""

import os
import stat
import time
import unittest

from harness import (CoreClient, CoreProcess, FakeIrcd, Sandbox, config_toml, fake_network,
                     wait_until)

IDENT = {"nick": "zq", "username": "zqu", "realname": "Zed Q", "away_message": "gone fishing"}


class CoreTestBase(unittest.TestCase):
    channels = [{"name": "#test", "topic": "Fake topic", "members": ["@ChanServ", "alice", "+bob"]},
                {"name": "#other", "topic": "", "members": ["carol"]}]
    behavior = None
    net_extra: dict = {}
    isupport = None  # the fake network's 005 tokens (None: fakeircd's defaults)

    def setUp(self):
        self.sb = Sandbox()
        self.irc = FakeIrcd()
        self.net = self.irc.add_network("alpha", [("127.0.0.1", 0, False)], channels=self.channels,
                                        taken_nicks=getattr(self, "taken", None),
                                        isupport=self.isupport)
        self.irc.start()
        self.port = self.net.ports[0]
        netcfg = fake_network("alpha", self.port, autojoin=["#test", "#other"], **self.net_extra)
        self.core = CoreProcess(self.sb, config_toml(identity=IDENT, behavior=self.behavior,
                                                     networks=[netcfg]))
        self.clients = []

    def tearDown(self):
        for c in self.clients:
            c.close()
        self.core.stop()
        self.irc.stop()
        self.sb.cleanup()  # kept when ZCHAT_KEEP_TMP=1

    def attach(self, **kw) -> CoreClient:
        c = self.core.attach(**kw)
        self.clients.append(c)
        return c

    def setUp_again(self):
        self.tearDown()
        self.setUp()

    def start_and_join(self):
        self.core.start()
        self.net.wait_registered()
        self.net.wait_sent(r"^JOIN #test")
        self.net.wait_sent(r"366 zq #other", direction="out")
        time.sleep(0.3)


class TestCoreBasics(CoreTestBase):
    def test_registers_with_identity_and_autojoins(self):
        self.start_and_join()
        self.net.wait_sent(r"^NICK zq$")
        self.net.wait_sent(r"^USER zqu \S+ \S+ :Zed Q$")
        self.net.wait_sent(r"^CAP LS")
        self.net.wait_sent(r"^CAP END")

    def test_welcome_snapshot_backlog_and_done(self):
        self.start_and_join()
        self.net.user_msg("alice", "#test", "hello from the past 🦀")
        time.sleep(0.3)
        c = self.attach(backlog=50)
        w = c.welcome()
        self.assertEqual(w["protocol"], 1)
        nets = w["nets"]
        self.assertEqual(len(nets), 1)
        self.assertEqual(nets[0]["name"], "alpha")
        self.assertTrue(nets[0]["connected"])
        chans = {ch["name"]: ch for ch in nets[0]["channels"]}
        self.assertIn("#test", chans)
        self.assertEqual(chans["#test"]["topic"], "Fake topic")
        users = set(chans["#test"]["users"])
        self.assertTrue({"@ChanServ", "alice", "+bob"} <= users, users)
        c.backlog_done()
        bl = c.events("Privmsg", t="Backlog")
        self.assertTrue(any(ev["Privmsg"]["text"] == "hello from the past 🦀" for _, ev in bl), bl)

    def test_backlog_limit_respected(self):
        self.start_and_join()
        for i in range(30):
            self.net.user_msg("alice", "#test", f"line {i}")
        time.sleep(0.5)
        c = self.attach(backlog=5)
        c.backlog_done()
        # `backlog` is a limit per buffer (channel / private conversation).
        bl = c.events(t="Backlog")
        test_chan = [ev for _, ev in bl if "Privmsg" in ev and ev["Privmsg"]["target"] == "#test"]
        self.assertEqual(len(test_chan), 5)
        self.assertEqual(test_chan[-1]["Privmsg"]["text"], "line 29")
        self.assertEqual(test_chan[0]["Privmsg"]["text"], "line 25")

    def test_backlog_is_per_buffer_and_queries_survive_a_busy_channel(self):
        self.start_and_join()
        self.net.user_msg("alice", "zq", "private one")
        self.net.user_msg("alice", "zq", "private two")
        for i in range(5300):  # more than the core keeps per network
            self.net.user_msg("bob", "#test", f"busy {i}")
        self.net.user_msg("carol", "#other", "quiet channel")
        self.net.user_msg("alice", "zq", "private newest")
        time.sleep(1.5)
        c = self.attach(backlog=20, revision=2)
        w = c.welcome()
        self.assertEqual(w["nets"][0]["queries"], ["alice"])
        c.backlog_done()
        texts = [ev["Privmsg"]["text"] for _, ev in c.events("Privmsg", t="Backlog")]
        self.assertEqual([t for t in texts if t.startswith("private")],
                         ["private one", "private two", "private newest"])
        self.assertIn("quiet channel", texts)
        self.assertEqual(len([t for t in texts if t.startswith("busy ")]), 20)
        self.assertEqual(texts.index("private one") < texts.index("private newest"), True)

    def test_own_lines_are_echoed_back_to_the_sender_with_a_timestamp(self):
        self.start_and_join()
        old = self.attach(backlog=0, client="old", revision=1)
        new = self.attach(backlog=0, client="new", revision=2)
        old.backlog_done()
        new.backlog_done()
        nid = new.welcome()["nets"][0]["id"]
        new.cmd(nid, {"Privmsg": {"target": "alice", "text": "to alice"}})
        m = new.wait(lambda m: m.get("t") == "Event" and "Privmsg" in m["ev"]
                     and m["ev"]["Privmsg"]["text"] == "to alice", what="own echo")
        self.assertGreater(m["ts"], 0)
        self.assertEqual(m["ev"]["Privmsg"]["from"], "zq")
        # Other clients get it too, but a client that predates the echo
        # doesn't get duplicates of what it sent itself.
        old.wait_event("Privmsg", lambda e: e["text"] == "to alice")
        old.cmd(nid, {"Privmsg": {"target": "alice", "text": "from old"}})
        new.wait_event("Privmsg", lambda e: e["text"] == "from old")
        time.sleep(0.5)
        self.assertEqual(len([1 for _, e in old.events("Privmsg") if e["Privmsg"]["text"] == "from old"]), 0)

    def test_live_events_and_commands(self):
        self.start_and_join()
        c = self.attach(backlog=0)
        c.backlog_done()
        net_id = c.welcome()["nets"][0]["id"]
        self.net.user_msg("bob", "#test", "live!")
        c.wait_event("Privmsg", lambda e: e["text"] == "live!")
        c.cmd(net_id, {"Privmsg": {"target": "#test", "text": "reply ✓"}})
        self.net.wait_sent(r"^PRIVMSG #test :reply ✓$")

    def test_own_messages_reach_other_clients_and_backlog(self):
        self.start_and_join()
        a = self.attach(backlog=0, client="a")
        b = self.attach(backlog=0, client="b")
        a.backlog_done()
        b.backlog_done()
        nid = a.welcome()["nets"][0]["id"]
        a.cmd(nid, {"Privmsg": {"target": "#test", "text": "multi-client"}})
        b.wait_event("Privmsg", lambda e: e["text"] == "multi-client")

    def test_missed_highlights_and_privmsgs_while_detached(self):
        self.start_and_join()
        self.net.user_msg("alice", "#test", "zq: are you there?")
        self.net.user_msg("alice", "zq", "private hello")
        self.net.user_msg("alice", "#test", "unrelated chatter")
        time.sleep(0.4)
        c = self.attach()
        missed = c.welcome()["missed"]
        texts = [m["text"] for m in missed]
        self.assertIn("zq: are you there?", texts)
        self.assertIn("private hello", texts)
        self.assertNotIn("unrelated chatter", texts)

    def test_ctcp_answered_while_detached(self):
        self.start_and_join()
        self.net.user_ctcp("alice", "zq", "VERSION")
        self.net.wait_sent(r"^NOTICE alice :\x01VERSION zchat \d")
        self.net.user_ctcp("alice", "zq", "PING 12345")
        self.net.wait_sent(r"^NOTICE alice :\x01PING 12345\x01")
        self.net.user_ctcp("alice", "zq", "CLIENTINFO")
        self.net.wait_sent(r"^NOTICE alice :\x01CLIENTINFO .*VERSION")
        # A CTCP to ourselves (the server delivers it back) is answered too.
        self.net.user_ctcp("zq", "zq", "VERSION")
        self.net.wait_sent(r"^NOTICE zq :\x01VERSION zchat \d")

    def test_ctcps_are_not_kept_and_open_no_query(self):
        self.start_and_join()
        self.net.user_ctcp("alice", "zq", "VERSION")
        self.net.wait_sent(r"^NOTICE alice :\x01VERSION zchat \d")
        self.net.user_ctcp("dave", "zq", "PING 1")
        self.net.wait_sent(r"^NOTICE dave :\x01PING 1\x01")
        self.net.user_msg("bob", "zq", "a real message")
        time.sleep(1.0)
        c = self.attach(backlog=50, revision=2)
        w = c.welcome()
        self.assertEqual(w["nets"][0]["queries"], ["bob"])
        c.backlog_done()
        texts = [ev["Privmsg"]["text"] for _, ev in c.events("Privmsg", t="Backlog")]
        self.assertIn("a real message", texts)
        self.assertFalse([t for t in texts if t.startswith("\x01")], texts)

    def test_client_ctcp_settings_are_used_while_detached(self):
        self.start_and_join()
        c = self.attach()
        w = c.welcome()
        # What a client sends on attach (and when its settings change).
        c.cmd(0, {"CoreSync": {"identity": w["identity"], "networks": w["networks"],
                               "behavior": {"ctcp_version_reply": "MyClient 1.0"}}})
        wait_until(lambda: "MyClient 1.0" in self.core.config_path.read_text(), what="config rewritten")
        c.close()
        self.clients.remove(c)
        time.sleep(0.5)
        m = self.net.mark()
        self.net.user_ctcp("alice", "zq", "VERSION")
        self.net.wait_sent(r"^NOTICE alice :\x01VERSION MyClient 1.0\x01", since=m)
        # Replies turned off in the client: the core stays quiet as well.
        c = self.attach()
        w = c.welcome()
        c.cmd(0, {"CoreSync": {"identity": w["identity"], "networks": w["networks"],
                               "behavior": {"reply_to_ctcp": False}}})
        wait_until(lambda: "reply_to_ctcp = false" in self.core.config_path.read_text(), what="config rewritten")
        c.close()
        self.clients.remove(c)
        time.sleep(0.5)
        m = self.net.mark()
        self.net.user_ctcp("alice", "zq", "VERSION")
        self.net.assert_not_sent(r"^NOTICE alice :\x01VERSION", within=1.5, since=m)

    def test_protocol_mismatch_rejected(self):
        self.core.start()
        c = CoreClient(self.core.socket, protocol=999)
        self.clients.append(c)
        m = c.wait(lambda m: m.get("t") == "Error", what="Error")
        self.assertIn("protocol mismatch", m["message"])

    def test_commands_before_hello_rejected(self):
        self.core.start()
        c = CoreClient(self.core.socket, hello=False)
        self.clients.append(c)
        c.cmd(1, {"Raw": "QUIT"})
        m = c.wait(lambda m: m.get("t") == "Error", what="Error")
        self.assertIn("Hello", m["message"])

    def test_garbage_input_does_not_kill_core(self):
        self.core.start()
        c = CoreClient(self.core.socket, hello=False)
        self.clients.append(c)
        c.sock.sendall(b"{not json\n")
        c.wait(lambda m: m.get("t") == "Error", what="Error")
        try:  # invalid UTF-8 / huge lines may get the connection dropped; that's fine
            c.sock.sendall(b"\xff\xfe\n" + b"A" * 100000 + b"\n")
        except OSError:
            pass
        time.sleep(0.3)
        self.assertIsNone(self.core.proc.poll(), "core died on garbage input")
        d = self.attach()
        d.welcome()

    def test_private_permissions(self):
        self.core.start()
        mode = stat.S_IMODE(os.stat(self.core.socket).st_mode)
        self.assertEqual(mode, 0o600, oct(mode))
        dmode = stat.S_IMODE(os.stat(self.core.data_dir).st_mode)
        self.assertEqual(dmode, 0o700, oct(dmode))

    def test_status_probe_does_not_unset_away(self):
        self.start_and_join()
        self.net.wait_sent(r"^AWAY :gone fishing")
        m = self.net.mark()
        c = self.attach(client="status")
        c.backlog_done()
        self.net.assert_not_sent(r"^AWAY$", within=1.0, since=m)

    def test_core_sync_persists_config(self):
        self.core.start()
        c = self.attach()
        c.welcome()
        c.cmd(0, {"CoreSync": {"identity": {"nick": "synced", "alt_nicks": [], "username": "s",
                                            "realname": "S", "quit_message": "q", "part_message": "p",
                                            "away_message": "a"},
                               "networks": [], "behavior": None}})
        wait_until(lambda: "synced" in self.core.config_path.read_text(), what="config rewritten")
        mode = stat.S_IMODE(os.stat(self.core.config_path).st_mode)
        self.assertEqual(mode & 0o077, 0, f"config.toml (may hold SASL passwords) is {oct(mode)}")

    def test_connect_commands_run_in_core(self):
        self.net_extra = {"connect_commands": ["/msg NickServ identify sekrit", "PRIVMSG ChanServ :hi"]}
        self.setUp_again()
        self.core.start()
        self.net.wait_sent(r"^PRIVMSG NickServ :identify sekrit$")
        self.net.wait_sent(r"^PRIVMSG ChanServ :hi$")

class TestCoreIsupport(CoreTestBase):
    """The core follows the network's STATUSMSG, CASEMAPPING and PREFIX."""
    channels = [{"name": "#test", "topic": "t",
                 "members": ["@ChanServ", "alice", {"nick": "yuri", "prefix": "!"}]},
                {"name": "#other", "topic": "", "members": ["carol"]}]

    def setUp(self):
        from fakeircd import DEFAULT_ISUPPORT
        self.isupport = [t for t in DEFAULT_ISUPPORT if not t.startswith("PREFIX=")] + ["PREFIX=(Yov)!@+"]
        super().setUp()

    def test_statusmsg_is_a_channel_line_not_a_query(self):
        self.start_and_join()
        self.net.user_msg("alice", "@#test", "ops only")
        self.net.user_ctcp("alice", "@#test", "VERSION")
        self.net.user_msg("bob", "zq", "a real query")
        time.sleep(1.0)
        # Channel CTCPs (STATUSMSG ones too) are not answered.
        self.assertFalse([line for line in self.net.sent() if line.startswith("NOTICE alice :\x01VERSION")])
        c = self.attach(backlog=10, revision=2)
        w = c.welcome()
        self.assertEqual(w["nets"][0]["queries"], ["bob"])
        self.assertNotIn("ops only", [m["text"] for m in w["missed"]])
        c.backlog_done()
        texts = [ev["Privmsg"]["text"] for _, ev in c.events("Privmsg", t="Backlog")]
        self.assertIn("ops only", texts)

    def test_members_follow_prefix_and_casemapping(self):
        self.start_and_join()
        self.net.user_join("[x]", "#test")
        time.sleep(0.3)
        # rfc1459: {X} is [x].
        self.net.inject(":{X}!x@h PART #test :bye")
        time.sleep(0.5)
        w = self.attach().welcome()
        users = next(ch["users"] for ch in w["nets"][0]["channels"] if ch["name"] == "#test")
        self.assertIn("!yuri", users)
        self.assertNotIn("[x]", users)


class TestBouncerClients(CoreTestBase):
    def test_two_clients_both_get_events_and_backlog_survives_one_leaving(self):
        self.start_and_join()
        a = self.attach()
        a.welcome()
        b = self.attach()
        b.welcome()
        a.backlog_done()
        b.backlog_done()
        self.net.user_msg("alice", "#test", "to everyone")
        for c in (a, b):
            c.wait_event("Privmsg", lambda p: p["text"] == "to everyone")
        a.close()
        self.clients.remove(a)
        self.net.user_msg("alice", "#test", "after a left")
        b.wait_event("Privmsg", lambda p: p["text"] == "after a left")
        # A third client attaching later replays both from the backlog.
        d = self.attach(backlog=100)
        d.backlog_done()
        texts = [ev["Privmsg"]["text"] for _, ev in d.events("Privmsg", t="Backlog")]
        self.assertEqual([t for t in texts if t in ("to everyone", "after a left")],
                         ["to everyone", "after a left"])

    def test_reattach_snapshot_has_channels_with_members(self):
        self.start_and_join()
        a = self.attach()
        a.welcome()
        a.close()
        self.clients.remove(a)
        b = self.attach()
        w = b.welcome()
        self.assertEqual(len(w["nets"]), 1)
        # The snapshot is rebuilt from live state, not from the first attach.
        self.net.user_join("dave", "#test")
        b.backlog_done()
        b.wait_event("Join", timeout=5)

    def test_disconnect_sticks_across_core_restart(self):
        self.net_extra = {"autoconnect": False}
        self.setUp_again()
        self.core.start()
        c = self.attach()
        w = c.welcome()
        params = {"network": w["networks"][0], "server_index": 0, "nick": "zq", "alt_nicks": [],
                  "username": "zqu", "realname": "Zed Q", "quit_message": "bye"}
        c.cmd(7, {"Connect": params})
        self.net.wait_registered()
        m = self.net.mark()
        c.cmd(7, "Disconnect")
        self.net.wait_sent(r"^QUIT", since=m)
        c.close()
        self.clients.remove(c)
        self.core.stop()
        m = self.net.mark()
        self.core.start()
        d = self.attach()
        d.welcome()
        self.net.assert_not_sent(r"^NICK", within=2.0, since=m)

    def test_core_sync_removing_the_network_keeps_the_live_connection(self):
        self.start_and_join()
        c = self.attach()
        nid = c.welcome()["nets"][0]["id"]
        ident = {"nick": "zq", "alt_nicks": [], "username": "zqu", "realname": "Zed Q",
                 "quit_message": "q", "part_message": "p", "away_message": "a"}
        m = self.net.mark()
        c.cmd(0, {"CoreSync": {"identity": ident, "networks": [], "behavior": None}})
        wait_until(lambda: "[[networks]]" not in self.core.config_path.read_text(),
                   what="config rewritten without networks")
        # The running session is not killed, and still works.
        c.cmd(nid, {"Privmsg": {"target": "#test", "text": "still here"}})
        self.net.wait_sent(r"^PRIVMSG #test :still here$", since=m)
        # But a restart does not bring it back.
        c.close()
        self.clients.remove(c)
        self.core.stop()
        m = self.net.mark()
        self.core.start()
        time.sleep(1.5)
        self.net.assert_not_sent(r"^NICK", within=1.0, since=m)


class TestAwayOnDetach(CoreTestBase):
    def test_away_cycle(self):
        self.start_and_join()
        # No client yet: core marks itself away after registration.
        self.net.wait_sent(r"^AWAY :gone fishing$")
        m = self.net.mark()
        c = self.attach()
        c.backlog_done()
        self.net.wait_sent(r"^AWAY$", since=m)
        m = self.net.mark()
        c.close()
        self.clients.remove(c)
        self.net.wait_sent(r"^AWAY :gone fishing$", since=m)

    def test_two_clients_away_only_when_last_leaves(self):
        self.start_and_join()
        a = self.attach(client="a")
        b = self.attach(client="b")
        a.backlog_done()
        b.backlog_done()
        time.sleep(0.3)
        m = self.net.mark()
        a.close()
        self.clients.remove(a)
        self.net.assert_not_sent(r"^AWAY :", within=1.0, since=m)
        b.close()
        self.clients.remove(b)
        self.net.wait_sent(r"^AWAY :gone fishing$", since=m)


class TestAwayDisabled(CoreTestBase):
    behavior = {"away_on_detach": False}

    def test_no_away(self):
        self.start_and_join()
        self.net.assert_not_sent(r"^AWAY", within=1.5)


class TestAutoOp(CoreTestBase):
    net_extra = {"auto_modes": [
        {"channel": "#test", "mask": "alice2", "mode": "o"},
        {"channel": "#test", "mask": "*!*@trusted.example", "mode": "v"},
        {"channel": "#other", "mask": "dave", "mode": "o"},
    ]}

    def test_auto_op_per_channel(self):
        self.start_and_join()
        m = self.net.mark()
        self.net.user_join("alice2", "#test")
        self.net.wait_sent(r"^MODE #test \+o alice2$", since=m)
        self.net.user_join("eve", "#test", host="trusted.example")
        self.net.wait_sent(r"^MODE #test \+v eve$", since=m)
        # alice2 is only on #test's list: joining #other must not op her.
        self.net.user_join("alice2", "#other")
        self.net.assert_not_sent(r"^MODE #other \+o alice2", within=1.0, since=m)
        # dave is on #other's list, not #test's.
        self.net.user_join("dave", "#test")
        self.net.assert_not_sent(r"^MODE #test \+o dave", within=1.0, since=m)

    def test_no_auto_op_without_ops(self):
        self.start_and_join()
        self.net.set_mode("#test", "-o zq")
        time.sleep(0.3)
        m = self.net.mark()
        self.net.user_join("alice2", "#test")
        self.net.assert_not_sent(r"^MODE #test \+o alice2", within=1.5, since=m)


class TestSessionPersistence(CoreTestBase):
    channels = CoreTestBase.channels + [{"name": "#manual", "members": ["frank"]}]

    def test_restart_restores_network_backlog_and_channels(self):
        self.start_and_join()
        c = self.attach()
        nid = c.welcome()["nets"][0]["id"]
        c.cmd(nid, {"Join": "#manual"})
        self.net.wait_sent(r"^JOIN #manual")
        self.net.user_msg("frank", "#manual", "remember me")
        time.sleep(0.4)
        c.close()
        self.clients.remove(c)
        m = self.net.mark()
        self.core.stop()
        self.net.wait_sent(r"^QUIT", since=m)
        # Restart: network and backlog come back.
        m = self.net.mark()
        self.core.start()
        self.net.wait_sent(r"^NICK zq", since=m)
        self.net.wait_sent(r"^JOIN #test", since=m)
        d = self.attach(backlog=500)
        d.backlog_done()
        texts = [ev["Privmsg"]["text"] for _, ev in d.events("Privmsg", t="Backlog")]
        self.assertIn("remember me", texts)
        # A channel joined by hand (not in autojoin) should be rejoined too.
        self.net.wait_sent(r"^JOIN .*#manual", since=m, timeout=5)

    def test_closed_queries_stay_closed_across_clients_and_restarts(self):
        def attached():
            c = self.attach(backlog=500, revision=4)
            w = c.welcome()
            c.backlog_done()
            texts = [ev["Privmsg"]["text"] for _, ev in c.events("Privmsg", t="Backlog")]
            return c, w, w["nets"][0]["queries"], texts

        def detach(c):
            time.sleep(0.4)
            c.close()
            self.clients.remove(c)

        self.start_and_join()
        self.net.user_msg("alice", "zq", "old from alice")
        self.net.user_msg("bob", "zq", "old from bob")
        time.sleep(0.5)
        c, w, queries, _ = attached()
        self.assertEqual(w["revision"], 4)
        self.assertEqual(sorted(queries), ["alice", "bob"])
        nid = w["nets"][0]["id"]
        c.cmd(nid, {"QueryClosed": {"nick": "Alice", "upto": 0}})
        detach(c)
        # Another client, then a restarted core: alice's query stays closed.
        c, _, queries, texts = attached()
        self.assertEqual(queries, ["bob"])
        self.assertNotIn("old from alice", texts)
        self.assertIn("old from bob", texts)
        detach(c)
        self.core.stop()
        m = self.net.mark()
        self.core.start()
        self.net.wait_sent(r"^JOIN #test", since=m)
        c, _, queries, _ = attached()
        self.assertEqual(queries, ["bob"])
        detach(c)
        # Something new opens it, without the old lines.
        self.net.user_msg("alice", "zq", "new from alice")
        time.sleep(0.5)
        c, w, queries, texts = attached()
        self.assertEqual(sorted(queries), ["alice", "bob"])
        self.assertIn("new from alice", texts)
        self.assertNotIn("old from alice", texts)
        # Opened again by hand: all of it.
        c.cmd(w["nets"][0]["id"], {"QueryClosed": {"nick": "alice", "upto": None}})
        detach(c)
        _, _, _, texts = attached()
        self.assertIn("old from alice", texts)

    def test_session_connect_without_autoconnect(self):
        """A network connected from the client (not autoconnect) survives a core restart."""
        self.net_extra = {"autoconnect": False}
        self.setUp_again()
        self.core.start()
        c = self.attach()
        w = c.welcome()
        self.assertEqual(w["nets"], [])
        params = {"network": w["networks"][0], "server_index": 0, "nick": "zq", "alt_nicks": [],
                  "username": "zqu", "realname": "Zed Q", "quit_message": "bye"}
        c.cmd(7, {"Connect": params})
        self.net.wait_registered()
        c.close()
        self.clients.remove(c)
        self.core.stop()
        sess = (self.core.data_dir / "session.json").read_text()
        self.assertIn("alpha", sess)
        m = self.net.mark()
        self.core.start()
        self.net.wait_sent(r"^NICK zq", since=m)

    def test_session_restores_a_network_not_in_the_list(self):
        """A connection made ad hoc (/server host: not a configured network) survives a core restart."""
        self.net_extra = {"autoconnect": False}
        self.setUp_again()
        self.core.start()
        c = self.attach()
        w = c.welcome()
        net = dict(w["networks"][0], name="adhoc.example")
        params = {"network": net, "server_index": 0, "nick": "zq", "alt_nicks": [],
                  "username": "zqu", "realname": "Zed Q", "quit_message": "bye"}
        c.cmd(7, {"Connect": params})
        self.net.wait_registered()
        c.close()
        self.clients.remove(c)
        self.core.stop()
        self.assertIn("adhoc.example", (self.core.data_dir / "session.json").read_text())
        m = self.net.mark()
        self.core.start()
        self.net.wait_sent(r"^NICK zq", since=m)

class TestNickInUse(CoreTestBase):
    taken = ["zq"]
    net_extra = {"alt_nicks": ["zq2"]}

    def test_alt_nick(self):
        self.core.start()
        self.net.wait_sent(r"^NICK zq2$")
        self.net.wait_registered()

    @unittest.skipUnless(os.environ.get("ZCHAT_SLOW"), "keep-nick waits ~90 s (set ZCHAT_SLOW=1)")
    def test_keep_nick_regains(self):
        self.core.start()
        self.net.wait_registered()
        self.net.release_nick("zq")
        self.net.wait_sent(r"^ISON zq", timeout=100)
        self.net.wait_sent(r"^NICK zq$", timeout=5)



class TestNickServ(CoreTestBase):
    """The bouncer identifies to NickServ by itself: no client attached."""
    net_extra = {"nickserv_password": "hunter2", "nickserv_service": "NickServ@services.dal.net"}

    def test_identifies_while_no_client_is_attached(self):
        self.start_and_join()
        self.net.wait_sent(r"^PRIVMSG NickServ@services\.dal\.net :IDENTIFY zq hunter2$", timeout=5)


class TestNickServReclaim(CoreTestBase):
    """Its nick taken, the bouncer GHOSTs it, takes it back and identifies."""
    taken = ["zq"]
    net_extra = {"nickserv_password": "hunter2", "nickserv_service": "NickServ@services.dal.net"}

    def test_ghost_then_nick_then_identify(self):
        self.core.start()
        conn = self.net.wait_registered()
        self.net.wait_sent(r"^PRIVMSG NickServ@services\.dal\.net :GHOST zq hunter2$", timeout=5)
        self.net.assert_not_sent(r"IDENTIFY", within=0.5)
        m = self.net.mark()
        self.net.release_nick("zq")
        self.net.inject(f":NickServ!service@dal.net NOTICE {conn.nick} :Ghost with your nick has been killed.")
        self.net.wait_sent(r"^NICK zq$", timeout=5, since=m)
        self.net.wait_sent(r"^PRIVMSG NickServ@services\.dal\.net :IDENTIFY zq hunter2$", timeout=5, since=m)
        # A look-alike can't trigger anything.
        m = self.net.mark()
        self.net.inject(":NickSenv!x@y NOTICE zq :This nick is owned by someone else.")
        self.net.assert_not_sent(r"IDENTIFY|GHOST", within=1.0, since=m)


if __name__ == "__main__":
    unittest.main()
