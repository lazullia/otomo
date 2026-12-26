# 2026-11-11: mail-bridge の IMAP の取り口（python の imaplib）。mail-bridge が `python3 -I -c <この文>` で呼ぶ。
# curl の自前の命令（--request）では、FETCH の返事のうち見出しの行だけが出て、メールの中身（literal）が捨てられた
# （実際の Gmail で 20 通とも中身なし）。curl のふつうの取り方は SELECT と BODY[] で既読になるので使わない。
#
# - 標準入力: JSON 1 つ {host, port, user, password, mailbox, connect_timeout, max_time, cmds: [文字列…]}
#   cmds は mail-bridge が許可のリストで作ったもの。ここでも同じ形だけを受け付ける（ほかは送らずに終わる）
# - 標準出力: curl のときと同じ形の返事（EXAMINE の UIDVALIDITY・UIDNEXT・EXISTS、`* SEARCH …`、
#   `* 0 FETCH (UID u BODY[]<0> {n}` + 中身 n バイト + `)`）。一時ファイルには書かない
# - 標準エラー: 出さない（ホスト名・アドレスが入りうる）
# - 終わりのコード: curl と同じ番号に寄せる（0 成功、67 認証、28 時間切れ、6・7 つながらない、35・60 TLS、8 そのほか）
# - 受信箱は読み取りだけで開く（EXAMINE）。取り出しは BODY.PEEK（既読を付けない）
import json
import re
import signal
import socket
import ssl
import sys

ALLOWED = [
    re.compile(r"EXAMINE [A-Za-z0-9._/-]+"),
    re.compile(r"UID SEARCH UID [0-9]{1,20}:(\*|[0-9]{1,20})"),
    re.compile(r"UID FETCH [0-9]{1,20} \(UID BODY\.PEEK\[\]<0\.[0-9]{1,20}>\)"),
]

# 通常終了時の logout にも短い上限を付け、止まった接続で終わらないのを防ぐ
LOGOUT_TIMEOUT = 2


class Done(Exception):
    def __init__(self, code):
        self.code = code


def allowed(c):
    return any(p.fullmatch(c) for p in ALLOWED)


def out(b):
    sys.stdout.buffer.write(b)


def first(m, key):
    v = m.untagged_responses.get(key)
    return v[-1] if v else None


def close_only(m):
    try:
        m.shutdown()
        return
    except Exception:
        pass
    sock = getattr(m, "sock", None)
    if sock is not None:
        try:
            sock.close()
        except Exception:
            pass


def run(req, imaplib, timed_out=None):
    cmds = req["cmds"]
    if not cmds or not all(isinstance(c, str) and allowed(c) for c in cmds):
        raise Done(8)
    ctx = ssl.create_default_context()
    m = imaplib.IMAP4_SSL(req["host"], int(req["port"]), ssl_context=ctx, timeout=int(req["connect_timeout"]))
    timed = False
    try:
        try:
            m.login(req["user"], req["password"])
        except imaplib.IMAP4.error:
            raise Done(67)
        for c in cmds:
            w = c.split(" ")
            if w[0] == "EXAMINE":
                typ, data = m.select(w[1], readonly=True)
                if typ != "OK":
                    raise Done(8)
                v, n = first(m, "UIDVALIDITY"), first(m, "UIDNEXT")
                if v is not None:
                    out(b"* OK [UIDVALIDITY " + v + b"]\r\n")
                if n is not None:
                    out(b"* OK [UIDNEXT " + n + b"]\r\n")
                if data and data[0]:
                    out(b"* " + data[0] + b" EXISTS\r\n")
            elif w[1] == "SEARCH":
                typ, data = m.uid("SEARCH", "UID", w[3])
                if typ != "OK":
                    raise Done(8)
                out(b"* SEARCH " + b" ".join(d for d in data if d) + b"\r\n")
            else:
                uid = w[2]
                typ, data = m.uid("FETCH", uid, w[3] + " " + w[4])
                if typ != "OK":
                    raise Done(8)
                for part in data:
                    if not isinstance(part, tuple):
                        continue
                    head, body = part[0], part[1]
                    got = re.search(rb"UID ([0-9]+)", head)
                    u = got.group(1) if got else uid.encode()
                    out(b"* 0 FETCH (UID " + u + b" BODY[]<0> {" + str(len(body)).encode() + b"}\r\n" + body + b")\r\n")
    except (Done, socket.timeout, TimeoutError) as e:
        if isinstance(e, (socket.timeout, TimeoutError)) or e.code == 28:
            timed = True
        raise
    finally:
        prev = signal.alarm(0)
        if timed or (timed_out is not None and timed_out[0]):
            # 時間切れで抜けたときは止まった接続で logout が再度詰まらないようソケットだけ閉じる
            close_only(m)
        else:
            try:
                sock = getattr(m, "sock", None)
                if sock is not None and hasattr(sock, "settimeout"):
                    try:
                        sock.settimeout(LOGOUT_TIMEOUT)
                    except Exception:
                        pass
                if prev > 0:
                    signal.alarm(min(prev, LOGOUT_TIMEOUT))
                elif timed_out is not None:
                    signal.alarm(LOGOUT_TIMEOUT)
                m.logout()
            except Exception:
                close_only(m)
            finally:
                signal.alarm(0)


def main(stdin=None, imaplib=None):
    if imaplib is None:
        import imaplib
    timed_out = [False]

    def on_alarm(*_):
        timed_out[0] = True
        raise Done(28)

    prev_sig = signal.getsignal(signal.SIGALRM)
    try:
        req = json.loads((stdin or sys.stdin).read())
        signal.signal(signal.SIGALRM, on_alarm)
        signal.alarm(int(req["max_time"]))
        run(req, imaplib, timed_out)
        code = 0
    except Done as d:
        code = d.code
    except (socket.timeout, TimeoutError):
        code = 28
    except socket.gaierror:
        code = 6
    except ssl.SSLCertVerificationError:
        code = 60
    except ssl.SSLError:
        code = 35
    except OSError:
        code = 7
    except Exception:
        code = 8
    finally:
        signal.alarm(0)
        signal.signal(signal.SIGALRM, prev_sig)
    sys.stdout.flush()
    return code


if __name__ == "__main__":
    sys.exit(main())
