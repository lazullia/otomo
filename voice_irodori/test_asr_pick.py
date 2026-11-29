import unittest

import asr_pick as a


class FakeHaas:
    def __init__(self, heard):
        self.heard = heard
        self.calls = 0

    def transcribe(self, samples, rate):
        self.calls += 1
        return self.heard[samples]


class T(unittest.TestCase):
    def test_norm_drops_marks_emoji_and_folds_katakana(self):
        self.assertEqual(a.norm("👂🐢ミルクは、ざあ…ざあ…。"), "みるくはざあざあ")
        self.assertEqual(a.distance(a.norm("ふう…。今夜はここまで。"), a.norm("ふぅ。今夜はここまで")), 1)  # 字ではぅとうは違う

    def test_score_counts_extra_sounds_at_the_end(self):
        t = "だんだん重くなってきました。"
        self.assertEqual(a.score(t, "だんだん重くなってきました"), 0)
        self.assertGreater(a.score(t, "だんだん重くなってきました。もっと、す"), 0)

    @unittest.skipUnless(a.yomi("あ") is not None, "読み（macOS の CFStringTokenizer）が無い")
    def test_reading_ignores_kanji_and_kana_spelling(self):
        self.assertEqual(a.score("灯りをともします。", "明かりを灯します"), 0)
        self.assertEqual(a.score("ふう…。今夜はここまで。", "ふぅ。今夜はここまで"), 0)
        self.assertGreater(a.score("灯台守のおじいさん", "灯台森のおじいさん"), 0)

    def test_choose_takes_the_closest_and_stops_at_zero(self):
        text = "灯りをともします。"
        h = FakeHaas({0: "灯りをともしましゅ", 1: "灯りをともします", 2: "あかり"})
        r, sd, sc, first, tries = a.choose(lambda s: s, text, [0, 1, 2], lambda c: 16000, lambda c: c, h)
        self.assertEqual((r, sd, sc, tries), (1, 1, 0, 2))
        self.assertGreater(first, 0)
        self.assertEqual(h.calls, 2)

    def test_choose_keeps_the_first_on_a_tie(self):
        h = FakeHaas({5: "いいよ", 6: "いいよ"})
        self.assertEqual(a.choose(lambda s: s, "いいね", [5, 6], lambda c: 16000, lambda c: c, h)[1], 5)

    def test_get_without_paths_turns_off(self):
        import os

        a._haas, a._failed = None, False
        old = {k: os.environ.pop(k, None) for k in ("IRODORI_ASR_LIB", "IRODORI_ASR_MODEL")}
        try:
            notes = []
            self.assertIsNone(a.get(notes.append))
            self.assertTrue(notes and "off" in notes[0])
        finally:
            for k, v in old.items():
                if v is not None:
                    os.environ[k] = v
            a._haas, a._failed = None, False


    def test_prepared_keeps_the_best_and_drops_the_oldest(self):
        p = a.Prepared(max_bytes=10)
        self.assertTrue(p.offer("c", "一", b"aaaa", 48000, 3))
        self.assertFalse(p.offer("c", "一", b"bbbb", 48000, 5))
        self.assertTrue(p.offer("c", "一", b"cccc", 48000, 0))
        self.assertEqual(p.get("c", "一")[:4], [b"cccc", 48000, 0, 3])
        self.assertTrue(p.done("c", "一"))
        self.assertIsNone(p.get("ほか", "一"))
        p.offer("c", "二", b"dddd", 48000, 1)
        p.offer("c", "三", b"eeee", 48000, 1)  # 12 バイト > 10 なので、いちばん古い「一」を捨てる
        self.assertIsNone(p.get("c", "一"))
        self.assertIsNotNone(p.get("c", "三"))

    def test_prepared_survives_a_restart_in_its_folder(self):
        import os
        import stat
        import tempfile

        with tempfile.TemporaryDirectory() as d:
            box = os.path.join(d, "pv")
            p = a.Prepared(dir=box, tag="t1")
            p.offer("c", "一", b"aaaa", 48000, 3, seed=7)
            p.offer("c", "一", b"bbbb", 48000, 1, seed=8)
            p.offer("c", "二", b"cc", 24000, 0, seed=7)
            self.assertEqual(stat.S_IMODE(os.stat(box).st_mode), 0o700)
            for n in os.listdir(box):
                self.assertEqual(stat.S_IMODE(os.stat(os.path.join(box, n)).st_mode), 0o600)
            q = a.Prepared(dir=box, tag="t1")
            self.assertEqual(q.get("c", "一")[:4], [b"bbbb", 48000, 1, 2])
            self.assertTrue(q.tried("c", "一", 7) and q.tried("c", "一", 8))
            self.assertFalse(q.tried("c", "一", 9))
            self.assertTrue(q.done("c", "二"))
            # 声の作り方が変わったら（指紋が違えば）読まずに消す
            r = a.Prepared(dir=box, tag="t2")
            self.assertEqual(r.items, {})
            self.assertEqual(os.listdir(box), [])

    def test_prepared_folder_drops_the_oldest_file_too(self):
        import os
        import tempfile

        with tempfile.TemporaryDirectory() as d:
            p = a.Prepared(max_bytes=10, dir=d, tag="t")
            p.offer("c", "一", b"aaaa", 48000, 1)
            p.offer("c", "二", b"bbbb", 48000, 1)
            p.offer("c", "三", b"cccc", 48000, 1)
            self.assertEqual(len(os.listdir(d)), 2)
            q = a.Prepared(max_bytes=10, dir=d, tag="t")
            self.assertIsNone(q.get("c", "一"))
            self.assertIsNotNone(q.get("c", "三"))


if __name__ == "__main__":
    unittest.main()
