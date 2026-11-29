"""r16: 参照のサンプルの読み込みの試験（サンプル無し・空ファイル・壊れたファイル・短いファイル・複数ファイル・声の少ない警告・
refs.txt・短い文の上限）。試験の音はその場で作る合成の音（人の声ではない）で、このフォルダの中の一時フォルダに置き、終われば消す。

  python -m unittest test_ref_audio      （voice_irodori/ で、Irodori の venv の python で）
"""
import os
import shutil
import tempfile
import unittest

import numpy as np
import soundfile as sf

import ref_audio

HERE = os.path.dirname(os.path.abspath(__file__))


def voiced(seconds: float, sr: int = 44100, pause_every: float = 0.0, ch: int = 2) -> np.ndarray:
    """150 Hz の倍音の音（有声に見える）。pause_every > 0 なら 1 秒ごとにその長さの無音を挟む"""
    t = np.arange(int(seconds * sr)) / sr
    x = sum(np.sin(2 * np.pi * 150 * k * t) / k for k in range(1, 6)) * 0.2
    if pause_every > 0:
        x = x * ((t % (1.0 + pause_every)) < 1.0)
    return np.stack([x] * ch, axis=1).astype(np.float32) if ch > 1 else x.astype(np.float32)


class RefAudioTest(unittest.TestCase):
    def setUp(self):
        self.d = tempfile.mkdtemp(prefix="tmp-ref-test-", dir=HERE)
        self.logs = []

    def tearDown(self):
        shutil.rmtree(self.d, ignore_errors=True)

    def p(self, name):
        return os.path.join(self.d, name)

    def write(self, name, x, sr=44100):
        sf.write(self.p(name), x, sr)
        return self.p(name)

    def build(self, items, **k):
        return ref_audio.build_reference(items, log=self.logs.append, **k)

    def test_no_sample(self):
        y, rep = self.build([])
        self.assertIsNone(y)
        self.assertIn("無い", rep["reason"])
        self.assertEqual(ref_audio.list_refs(self.d), [])
        self.assertEqual(ref_audio.list_refs(self.p("nope")), [])

    def test_missing_file(self):
        y, rep = self.build([(self.p("nope.mp3"), None)])
        self.assertIsNone(y)
        self.assertTrue(any("not found" in l for l in self.logs))

    def test_empty_file(self):
        open(self.p("empty.mp3"), "wb").close()
        y, rep = self.build([(self.p("empty.mp3"), None)])
        self.assertIsNone(y)
        self.assertEqual(rep["skipped"][0][1], "空")

    def test_broken_file(self):
        with open(self.p("broken.mp3"), "wb") as f:
            f.write(b"ID3\x03\x00\x00\x00" + os.urandom(4000))
        with open(self.p("broken.wav"), "wb") as f:
            f.write(b"RIFF\x10\x00\x00\x00WAVEjunk")
        y, rep = self.build([(self.p("broken.mp3"), None), (self.p("broken.wav"), None)])
        self.assertIsNone(y)
        self.assertEqual(len(rep["skipped"]), 2)
        self.assertTrue(all(s[1].startswith("読めない") for s in rep["skipped"]), rep["skipped"])

    def test_short_file_is_rejected(self):
        y, rep = self.build([(self.write("short.wav", voiced(3.0)), None)])
        self.assertIsNone(y)
        self.assertIn("短すぎる", rep["reason"])

    def test_multiple_files_are_joined_and_bad_ones_skipped(self):
        a = self.write("a.wav", voiced(4.0))
        b = self.write("b.flac", voiced(3.0, sr=22050, ch=1), sr=22050)
        open(self.p("c.mp3"), "wb").close()
        y, rep = self.build([(a, None), (self.p("c.mp3"), None), (b, None)], trim=False)
        self.assertIsNotNone(y)
        self.assertEqual(y.ndim, 1)
        self.assertAlmostEqual(rep["seconds"], 7.2, delta=0.05)  # 4 + 0.2（間）+ 3
        self.assertEqual([f[0] for f in rep["files"]], ["a.wav", "b.flac"])
        self.assertEqual(len(rep["skipped"]), 1)
        self.assertGreater(rep["voiced_s"], 5.0)

    def test_cut_spec_and_max(self):
        a = self.write("a.wav", voiced(12.0))
        y, rep = self.build(ref_audio.parse_specs([a + "@1,9", a]), max_seconds=10.0, trim=False)
        self.assertAlmostEqual(rep["seconds"], 10.0, delta=0.05)
        self.assertTrue(rep["cut_at_max"])

    def test_trim_compresses_long_pauses(self):
        a = self.write("a.wav", voiced(12.0, pause_every=1.0))
        y0, r0 = self.build([(a, None)], trim=False)
        y1, r1 = self.build([(a, None)], trim=True)
        self.assertLess(r1["seconds"], r0["seconds"] * 0.7)
        self.assertGreater(r1["seconds"], 5.0)

    def test_few_voiced_warns_but_is_used(self):
        rng = np.random.default_rng(0)
        x = (rng.standard_normal((int(44100 * 8), 1)) * 0.1).astype(np.float32)  # 雑音だけ（声の部分が無い）
        y, rep = self.build([(self.write("noise.wav", x), None)], trim=False)
        self.assertIsNotNone(y)
        self.assertEqual(rep.get("warning"), "声の部分が少ない")
        self.assertTrue(any("warning" in l for l in self.logs))

    def test_refs_txt_order_and_dir_listing(self):
        self.write("b.wav", voiced(3.0))
        self.write("a.wav", voiced(3.0))
        with open(self.p("notes.txt"), "w") as f:
            f.write("x")
        self.assertEqual([os.path.basename(p) for p, _ in ref_audio.list_refs(self.d)], ["a.wav", "b.wav"])
        with open(self.p("refs.txt"), "w") as f:
            f.write("# 並び\nb.wav 0,2\na.wav\n")
        got = [(os.path.basename(p), s) for p, s in ref_audio.list_refs(self.d)]
        self.assertEqual(got, [("b.wav", "0,2"), ("a.wav", None)])

    def test_short_cap(self):
        self.assertAlmostEqual(ref_audio.short_cap_seconds("うん。"), 1.0, delta=0.01)
        self.assertIsNotNone(ref_audio.short_cap_seconds("ありがとう！"))
        self.assertIsNone(ref_audio.short_cap_seconds("無理をしないで、温かい飲み物でも飲みながら、今夜はゆっくり休んでね。"))


    def test_est_seconds_matches_short_cap_and_skips_long(self):
        # r18: 最初の区切りの長さの見積もり。短い区切りは短い文の上限と同じ式、長い区切りは None（予測を使う）
        for t in ("うん、", "夏らしいね、", "冷やしソバとかいいよね、"):
            self.assertEqual(ref_audio.est_seconds(t), ref_audio.short_cap_seconds(t))
        self.assertAlmostEqual(ref_audio.est_seconds("夏らしいね、"), 1.8, delta=0.01)
        self.assertIsNone(ref_audio.est_seconds("無理をしないで、温かい飲み物でも飲みながら、今夜はゆっくり休んでね。"))


if __name__ == "__main__":
    unittest.main()
