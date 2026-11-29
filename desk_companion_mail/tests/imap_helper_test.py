# 2026-11-11: imap_helper.py を偽の imaplib で確かめる（ネットワークに出ない）。cargo test の imap_helper から呼ぶ。
# 確かめること: 読み取りだけで開く（readonly=True）・BODY.PEEK だけ・許可のリストにないコマンドは送らない・
# 返事の形（curl のときと同じ）・終わりのコード
import importlib.util
import io
import json
import os
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
spec = importlib.util.spec_from_file_location("helper", os.path.join(HERE, "..", "src", "imap_helper.py"))
helper = importlib.util.module_from_spec(spec)
spec.loader.exec_module(helper)

BODY = b"From: a@example.invalid\r\nSubject: CANARY\r\n\r\nhello {3}\r\n)\r\n"
sent = []


class FakeErr(Exception):
    pass


class FakeIMAP:
    class IMAP4:
        error = FakeErr

    class IMAP4_SSL:
        def __init__(self, host, port, ssl_context=None, timeout=None):
            assert ssl_context is not None and timeout
            self.untagged_responses = {}
            sent.append(("connect", host, port))

        def login(self, u, p):
            sent.append(("login",))
            if p == "bad":
                raise FakeErr("AUTHENTICATIONFAILED")

        def select(self, box, readonly=False):
            sent.append(("select", box, readonly))
            self.untagged_responses = {"UIDVALIDITY": [b"100"], "UIDNEXT": [b"21"]}
            return "OK", [b"7"]

        def uid(self, cmd, *args):
            sent.append(("uid", cmd) + args)
            if cmd == "SEARCH":
                return "OK", [b"18 19 20"]
            return "OK", [(b"5 (UID " + args[0].encode() + b" BODY[]<0> {%d}" % len(BODY), BODY), b")"]

        def logout(self):
            sent.append(("logout",))


def call(cmds, password="pw"):
    sent.clear()
    req = {"host": "h.example.invalid", "port": 993, "user": "u", "password": password, "mailbox": "INBOX",
           "connect_timeout": 5, "max_time": 20, "cmds": cmds}
    buf = io.BytesIO()
    real = sys.stdout
    w = io.TextIOWrapper(buf)
    sys.stdout = w
    try:
        code = helper.main(io.StringIO(json.dumps(req)), FakeIMAP)
        w.flush()
    finally:
        sys.stdout = real
        w.detach()
    return code, buf.getvalue()


code, out = call(["EXAMINE INBOX", "UID SEARCH UID 1:20", "UID FETCH 20 (UID BODY.PEEK[]<0.1024>)"])
assert code == 0, code
assert out.startswith(b"* OK [UIDVALIDITY 100]\r\n* OK [UIDNEXT 21]\r\n* 7 EXISTS\r\n* SEARCH 18 19 20\r\n"), out
assert out.endswith(b"* 0 FETCH (UID 20 BODY[]<0> {%d}\r\n" % len(BODY) + BODY + b")\r\n"), out
assert ("select", "INBOX", True) in sent, sent
assert ("uid", "FETCH", "20", "(UID BODY.PEEK[]<0.1024>)") in sent, sent
assert sent[-1] == ("logout",)

# 許可していないコマンドは、つなぐ前に断る
for bad in ["SELECT INBOX", "UID STORE 1 +FLAGS (\\Seen)", "UID FETCH 1 (BODY[])", "EXAMINE INBOX\r\nDELETE x"]:
    code, out = call(["EXAMINE INBOX", bad])
    assert code == 8 and out == b"" and sent == [], (bad, code, sent)

code, out = call(["EXAMINE INBOX"], password="bad")
assert code == 67 and out == b"", code
print("ok")
