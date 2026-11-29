#!/usr/bin/env python3
"""r36: Home Assistant の WebSocket API の模擬サーバー（標準ライブラリだけ。本物のトークンは使わない）。

- 手順: auth_required → auth（`MOCK_HA_TOKEN` と同じなら auth_ok、違えば auth_invalid で切る）→ get_states → subscribe_events
- 台本（JSON）のとおりに state_changed を送る。台本の一歩:
  {"at": 秒, "entity": "...", "state": "..."}           始めてから at 秒後に送る
  {"wait_log": "正規表現", "n": 1, "delay": 秒, ...}    ログ（--log-file）にその行が n 回出てから delay 秒後に送る
  {"at": 秒, "disconnect": true}                         今のつながりを切る（相手はつなぎ直す）
  {"at": 秒, "garbage": true}                            JSON でない文を送る
  {"at": 秒, "fragment": true, "entity":..., "state":...} 3 つの断片に分けて送る
- クライアントのフレームにマスクが無ければ 1002 で切る（RFC 6455）
- 使い方: MOCK_HA_TOKEN=dummy python3 mock_ha.py --port 18123 --script s.json [--log-file F] [--out events.jsonl]
"""
import argparse, base64, hashlib, json, os, re, socket, struct, sys, threading, time

GUID = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11"


def log(m):
    print(f"[mock-ha {time.strftime('%H:%M:%S')}] {m}", file=sys.stderr, flush=True)


def frame(op, payload, fin=True):
    b = bytes([(0x80 if fin else 0) | op])
    n = len(payload)
    if n < 126:
        b += bytes([n])
    elif n < 65536:
        b += bytes([126]) + struct.pack(">H", n)
    else:
        b += bytes([127]) + struct.pack(">Q", n)
    return b + payload


class Conn:
    def __init__(self, s):
        self.s, self.buf, self.lock, self.alive = s, b"", threading.Lock(), True

    def send(self, data):
        with self.lock:
            try:
                self.s.sendall(data)
            except OSError:
                self.alive = False

    def text(self, obj):
        self.send(frame(1, json.dumps(obj, ensure_ascii=False).encode()))

    def recv_msg(self):
        """1 メッセージ（テキスト）を返す。切れたら None。マスクが無ければ 1002 で切る。"""
        while True:
            while len(self.buf) < 2 or not self._complete():
                try:
                    d = self.s.recv(65536)
                except OSError:
                    return None
                if not d:
                    return None
                self.buf += d
            op, payload, masked = self._pop()
            if not masked:
                log("クライアントのフレームにマスクが無い → 1002 で切る")
                self.send(frame(8, struct.pack(">H", 1002)))
                return None
            if op == 1:
                return payload.decode()
            if op == 8:
                return None
            if op == 9:
                self.send(frame(10, payload))

    def _hdr(self):
        b = self.buf
        n = b[1] & 0x7F
        i = 2
        if n == 126:
            if len(b) < 4:
                return None
            n, i = struct.unpack(">H", b[2:4])[0], 4
        elif n == 127:
            if len(b) < 10:
                return None
            n, i = struct.unpack(">Q", b[2:10])[0], 10
        masked = b[1] & 0x80
        if masked:
            i += 4
        return i, n, masked

    def _complete(self):
        h = self._hdr()
        return h is not None and len(self.buf) >= h[0] + h[1]

    def _pop(self):
        i, n, masked = self._hdr()
        b = self.buf
        p = b[i:i + n]
        if masked:
            k = b[i - 4:i]
            p = bytes(c ^ k[j % 4] for j, c in enumerate(p))
        op = b[0] & 0x0F
        self.buf = b[i + n:]
        return op, p, masked


class Mock:
    def __init__(self, args, script):
        self.args, self.script = args, script
        self.token = os.environ.get("MOCK_HA_TOKEN", "")
        self.states = dict(script.get("initial", {}))
        self.conn = None
        self.t0 = time.time()
        self.connects = 0
        self.sent = []

    def handshake(self, s):
        req = b""
        while b"\r\n\r\n" not in req:
            d = s.recv(4096)
            if not d:
                return False
            req += d
        key = re.search(rb"Sec-WebSocket-Key: *([^\r\n]+)", req, re.I)
        if not key or b"upgrade: websocket" not in req.lower():
            s.sendall(b"HTTP/1.1 400 Bad Request\r\n\r\n")
            return False
        acc = base64.b64encode(hashlib.sha1(key.group(1).strip() + GUID.encode()).digest())
        s.sendall(b"HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: " + acc + b"\r\n\r\n")
        return True

    def serve(self, s):
        if not self.handshake(s):
            s.close()
            return
        c = Conn(s)
        c.text({"type": "auth_required", "ha_version": "mock"})
        m = c.recv_msg()
        try:
            a = json.loads(m or "{}")
        except ValueError:
            a = {}
        if a.get("type") != "auth" or not self.token or a.get("access_token") != self.token:
            log("auth_invalid（トークンが違う）")
            c.text({"type": "auth_invalid", "message": "Invalid access token or password"})
            time.sleep(0.2)
            s.close()
            return
        c.text({"type": "auth_ok", "ha_version": "mock"})
        self.connects += 1
        log(f"auth_ok（{self.connects} 回目のつながり）")
        self.conn = c
        while True:
            m = c.recv_msg()
            if m is None:
                break
            try:
                v = json.loads(m)
            except ValueError:
                continue
            if v.get("type") == "get_states":
                c.text({"id": v["id"], "type": "result", "success": True,
                        "result": [{"entity_id": e, "state": st, "attributes": {}} for e, st in self.states.items()]})
            elif v.get("type") == "subscribe_events":
                c.text({"id": v["id"], "type": "result", "success": True, "result": None})
            elif v.get("type") == "ping":
                c.text({"id": v["id"], "type": "pong"})
        if self.conn is c:
            self.conn = None
        log("つながりが切れた")

    def event(self, e, st, fragment=False):
        old = self.states.get(e)
        self.states[e] = st
        msg = {"id": 2, "type": "event", "event": {"event_type": "state_changed", "data": {
            "entity_id": e, "old_state": {"entity_id": e, "state": old}, "new_state": {"entity_id": e, "state": st}}}}
        c = self.conn
        self.sent.append({"t": round(time.time() - self.t0, 2), "entity": e, "state": st, "delivered": c is not None})
        log(f"state_changed {e} = {st}{'（断片で）' if fragment else ''}{'' if c else '（つながっていないので届かない）'}")
        if not c:
            return
        p = json.dumps(msg).encode()
        if fragment:
            k = len(p) // 3
            c.send(frame(1, p[:k], fin=False) + frame(9, b"hb") + frame(0, p[k:2 * k], fin=False) + frame(0, p[2 * k:], fin=True))
        else:
            c.send(frame(1, p))

    def log_count(self, pat):
        try:
            with open(self.args.log_file, encoding="utf-8", errors="replace") as f:
                return len(re.findall(pat, f.read(), re.M))
        except OSError:
            return 0

    def run_script(self):
        for st in self.script["steps"]:
            if "wait_log" in st:
                limit = time.time() + st.get("timeout", 300)
                while self.log_count(st["wait_log"]) < st.get("n", 1):
                    if time.time() > limit:
                        log(f"待ちの時間切れ: {st['wait_log']}")
                        break
                    time.sleep(0.1)
                time.sleep(st.get("delay", 0))
            else:
                while time.time() - self.t0 < st.get("at", 0):
                    time.sleep(0.02)
            c = self.conn
            if st.get("disconnect"):
                log("台本: 切る")
                if c:
                    c.s.close()
                    self.conn = None
            elif st.get("garbage"):
                if c:
                    c.send(frame(1, b"{this is not json"))
                    log("台本: JSON でない文を送った")
            elif "entity" in st:
                self.event(st["entity"], st["state"], st.get("fragment", False))
        time.sleep(self.script.get("linger", 1.0))
        if self.args.out:
            with open(self.args.out, "w") as f:
                for x in self.sent:
                    f.write(json.dumps(x) + "\n")
        log(f"台本の終わり（つながり {self.connects} 回）")
        os._exit(0)


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--port", type=int, default=18123)
    ap.add_argument("--script", required=True)
    ap.add_argument("--log-file")
    ap.add_argument("--out")
    a = ap.parse_args()
    script = json.load(open(a.script, encoding="utf-8"))
    if not os.environ.get("MOCK_HA_TOKEN"):
        log("MOCK_HA_TOKEN が無い（ダミーの値を入れてください）")
        return 2
    m = Mock(a, script)
    srv = socket.socket()
    srv.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
    srv.bind(("127.0.0.1", a.port))
    srv.listen(4)
    log(f"127.0.0.1:{a.port} で待つ（/api/websocket）")
    threading.Thread(target=m.run_script, daemon=True).start()
    while True:
        s, _ = srv.accept()
        threading.Thread(target=m.serve, args=(s,), daemon=True).start()


if __name__ == "__main__":
    sys.exit(main())
