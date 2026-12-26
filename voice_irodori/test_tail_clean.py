"""tail_clean.py と irodori_voice_server.py の末尾対策オプションの単体テスト。"""
import __future__
import ast
import os
import pathlib
import unittest

import numpy as np

import asr_pick
import tail_clean as tc

SR = 48000


def voiced_tone(ms: int, amp: float = 0.25, f0: float = 220.0) -> np.ndarray:
    """周期性のある有声（母音相当）の合成波（基音＋倍音）。"""
    n = int(SR * ms / 1000)
    t = np.arange(n, dtype=np.float64) / SR
    x = 0.65 * np.sin(2 * np.pi * f0 * t) + 0.25 * np.sin(4 * np.pi * f0 * t) + 0.10 * np.sin(6 * np.pi * f0 * t)
    return (x * amp).astype(np.float32)


def noise_burst(ms: int, amp: float = 0.03, seed: int = 42) -> np.ndarray:
    """非有声（ノイズ・うめき・息漏れ相当）の合成波。"""
    rng = np.random.default_rng(seed)
    n = int(SR * ms / 1000)
    return (rng.standard_normal(n) * amp).astype(np.float32)


def silence(ms: int) -> np.ndarray:
    return np.zeros(int(SR * ms / 1000), dtype=np.float32)


class WaveTailCleanTests(unittest.TestCase):
    def test_clean_speech_is_untouched(self):
        wav = np.concatenate([silence(60), voiced_tone(1200, 0.25), silence(140)])
        out, info = tc.clean_tail(wav, SR, "今日はいい天気だね。")
        self.assertFalse(info["trimmed"])
        self.assertEqual(info["islands_dropped"], 0)
        self.assertFalse(info["murmur_trimmed"])
        self.assertFalse(info["still_cut"])
        self.assertEqual(len(out), len(wav))

    def test_trailing_babble_island_after_pause_is_trimmed(self):
        # 本体 1200ms -> 無音 250ms -> 弱い非有声ゴミ 300ms -> 無音 100ms
        body = np.concatenate([silence(50), voiced_tone(1200, 0.25)])
        wav = np.concatenate([body, silence(250), noise_burst(300, 0.04), silence(100)])
        out, info = tc.clean_tail(wav, SR, "今日はいい天気だね。")
        self.assertTrue(info["trimmed"])
        self.assertEqual(info["islands_dropped"], 1)
        self.assertFalse(info["still_cut"])
        # 本体直後の谷付近で切れ、ゴミ（300ms + 100ms）が消えている
        self.assertLess(len(out), len(body) + int(SR * 0.12))
        self.assertGreaterEqual(len(out), len(body) - int(SR * 0.02))
        self.assertAlmostEqual(float(out[-1]), 0.0, places=5)

    def test_trailing_abrupt_cut_island_is_trimmed_and_fixes_still_cut(self):
        # 言い終わった後に 240ms 空けて次の音を言いかけてキャンバス端で急断
        body = np.concatenate([silence(40), voiced_tone(1100, 0.25)])
        wav = np.concatenate([body, silence(240), voiced_tone(220, 0.22)])
        self.assertTrue(tc.tail_is_cut(wav, SR))
        out, info = tc.clean_tail(wav, SR, "おつかれさま。")
        self.assertTrue(info["trimmed"])
        self.assertEqual(info["islands_dropped"], 1)
        self.assertFalse(info["still_cut"])
        self.assertFalse(tc.tail_is_cut(out, SR))

    def test_opening_interjection_plus_pause_does_not_cut_body(self):
        # 「あ、そうだね。」: 冒頭 150ms（「あ」）+ 250ms ポーズ + 700ms 本体（「そうだね」）
        wav = np.concatenate([silence(40), voiced_tone(150, 0.22), silence(250), voiced_tone(700, 0.25), silence(100)])
        out, info = tc.clean_tail(wav, SR, "あ、そうだね。")
        # モーラ数 5 -> min_body_s = 0.325s なので 0.15s の手前では絶対に切らない
        self.assertFalse(info["trimmed"])
        self.assertEqual(len(out), len(wav))

    def test_ellipsis_sentence_keeps_intentional_pause(self):
        # 三点リーダーがある文では 260ms の溜めの後ろの語尾を切らない
        wav = np.concatenate([silence(40), voiced_tone(1000, 0.25), silence(260), voiced_tone(320, 0.18), silence(100)])
        out, info = tc.clean_tail(wav, SR, "そうだね……ね。")
        self.assertFalse(info["trimmed"])
        self.assertEqual(len(out), len(wav))

    def test_unvoiced_murmur_tail_without_gap_is_trimmed(self):
        # 無音ギャップなしで 420ms の小声ノイズが尾を引くパターン
        body = np.concatenate([silence(40), voiced_tone(1100, 0.25)])
        wav = np.concatenate([body, noise_burst(420, 0.025), silence(60)])
        out, info = tc.clean_tail(wav, SR, "ゆっくり休んでね。")
        self.assertTrue(info["trimmed"])
        self.assertTrue(info["murmur_trimmed"])
        # 90ms の余韻は残しつつ、後ろのダラダラしたノイズは削れる
        self.assertLess(len(out), len(wav) - int(SR * 0.20))
        self.assertGreaterEqual(len(out), len(body) + int(SR * 0.05))
        self.assertAlmostEqual(float(out[-1]), 0.0, places=5)

    def test_short_normal_unvoiced_ending_is_preserved(self):
        # 正常な「〜す」「〜し」の 120ms 無声摩擦音語尾は削らない
        wav = np.concatenate([silence(40), voiced_tone(1000, 0.25), noise_burst(120, 0.025), silence(100)])
        out, info = tc.clean_tail(wav, SR, "おやすみなさいです。")
        self.assertFalse(info["murmur_trimmed"])
        self.assertEqual(len(out), len(wav))

    def test_overlong_voiced_babble_chunk_is_trimmed(self):
        # 15 モーラの文で本体 3.1s の後に 200ms 無音 + 1.0s のはっきり有声なバブリング（「さんたぬあ…」相当）
        body = np.concatenate([silence(40), voiced_tone(3100, 0.25)])
        wav = np.concatenate([body, silence(200), voiced_tone(1000, 0.23), silence(80)])
        out, info = tc.clean_tail(wav, SR, "7時だね？はいはい、わかったよ。")
        self.assertTrue(info["trimmed"])
        self.assertEqual(info["islands_dropped"], 1)
        self.assertLess(len(out), len(body) + int(SR * 0.12))
        self.assertGreaterEqual(len(out), len(body) - int(SR * 0.02))

    def test_normal_two_sentence_utterance_is_not_cut(self):
        # 15 モーラの 2 文構成（1 文目 1.2s + 220ms 間 + 2 文目 1.3s = 計 2.72s）は過長でないので切らない
        wav = np.concatenate([silence(40), voiced_tone(1200, 0.25), silence(220), voiced_tone(1300, 0.24), silence(100)])
        out, info = tc.clean_tail(wav, SR, "7時だね？はいはい、わかったよ。")
        self.assertFalse(info["trimmed"])
        self.assertEqual(len(out), len(wav))


class AsrTailTrimTests(unittest.TestCase):
    def test_extra_trailing_tokens_are_surgically_removed(self):
        # 0.05-1.15s: 元文、1.35-1.65s: 余計な「あっぷ」
        wav = np.concatenate([
            silence(50),
            voiced_tone(1100, 0.25),
            silence(200),
            voiced_tone(300, 0.20),
            silence(50),
        ])
        tokens = [
            (0.05, 0.55, "おつかれ"),
            (0.55, 1.15, "さま"),
            (1.35, 1.65, "あっぷ"),
        ]
        out, info = tc.asr_trim_tail(wav, SR, "おつかれさま。", tokens, key_fn=asr_pick.norm)
        self.assertTrue(info["trimmed"])
        self.assertEqual(info["reason"], "extra_tokens")
        self.assertEqual(info["diff_best"], 0)
        self.assertGreater(info["diff_all"], 0)
        # 1.15s〜1.35s の谷で切れ、「あっぷ」が除去されている
        self.assertGreaterEqual(len(out), int(SR * 1.15))
        self.assertLessEqual(len(out), int(SR * 1.37))
        self.assertAlmostEqual(float(out[-1]), 0.0, places=5)

    def test_non_speech_babble_after_last_token_is_removed(self):
        # 元文「おつかれさま。」は 1.10s で終わり、1.45-1.95s に ASR が文字にできないうめきが残る
        wav = np.concatenate([
            silence(50),
            voiced_tone(1050, 0.25),
            silence(350),
            noise_burst(500, 0.08),
            silence(50),
        ])
        tokens = [(0.05, 0.55, "おつかれ"), (0.55, 1.10, "さま")]
        out, info = tc.asr_trim_tail(wav, SR, "おつかれさま。", tokens, key_fn=asr_pick.norm)
        self.assertTrue(info["trimmed"])
        self.assertEqual(info["reason"], "non_speech_tail")
        self.assertLess(len(out), int(SR * 1.42))
        self.assertGreaterEqual(len(out), int(SR * 1.15))

    def test_truncated_speech_is_not_cut_and_flags_retry(self):
        # 途中で切れて元文の半分しか言えていない音声は切らずに truncated_speech を立てる
        wav = np.concatenate([silence(40), voiced_tone(600, 0.25)])
        tokens = [(0.04, 0.62, "きょうは")]
        out, info = tc.asr_trim_tail(wav, SR, "今日はいい天気だね。", tokens, key_fn=asr_pick.norm)
        self.assertFalse(info["trimmed"])
        self.assertTrue(info["truncated_speech"])
        self.assertEqual(len(out), len(wav))

    def test_clean_asr_alignment_is_not_trimmed(self):
        wav = np.concatenate([silence(50), voiced_tone(1050, 0.25), silence(150)])
        tokens = [(0.05, 0.55, "おつかれ"), (0.55, 1.10, "さま")]
        out, info = tc.asr_trim_tail(wav, SR, "おつかれさま。", tokens, key_fn=asr_pick.norm)
        self.assertFalse(info["trimmed"])
        self.assertEqual(info["reason"], "none")
        self.assertEqual(len(out), len(wav))


class ServerEnvAndBadnessTests(unittest.TestCase):
    KEYS = ("IRODORI_TAIL_CLEAN", "IRODORI_TAIL_RETRY", "IRODORI_SPEED_PATCH", "IRODORI_DEFAULT_NUM_STEPS")

    @classmethod
    def setUpClass(cls):
        src = pathlib.Path(__file__).with_name("irodori_voice_server.py").read_text(encoding="utf-8")
        ns: dict = {"os": os, "json": __import__("json")}
        names = ("tail_clean_mode_from_env", "voice_tag", "ref_items_from_env", "speed_recipe_from_env", "codec_dtype_from_env")
        for node in ast.parse(src).body:
            keep = isinstance(node, ast.FunctionDef) and node.name in names
            keep = keep or (isinstance(node, ast.Assign) and any(getattr(t, "id", "") == "SPEED_RECIPES" for t in node.targets))
            if keep:
                exec(compile(ast.Module(body=[node], type_ignores=[]), "tail_opts", "exec", __future__.annotations.compiler_flag), ns)
        cls.ns = ns

    def setUp(self):
        self.old = {k: os.environ.pop(k, None) for k in self.KEYS}

    def tearDown(self):
        for k, v in self.old.items():
            os.environ.pop(k, None)
            if v is not None:
                os.environ[k] = v

    def test_tail_clean_mode_parsing(self):
        f = self.ns["tail_clean_mode_from_env"]
        self.assertEqual(f(), "off")
        for v, want in (("off", "off"), ("0", "off"), ("wave", "wave"), ("ASR", "asr"), ("asr-always", "asr-always")):
            os.environ["IRODORI_TAIL_CLEAN"] = v
            self.assertEqual(f(), want)
        os.environ["IRODORI_TAIL_CLEAN"] = "bogus"
        with self.assertRaises(ValueError):
            f()

    def test_voice_tag_unchanged_when_off_and_changes_when_on(self):
        vt = self.ns["voice_tag"]
        base = vt("m", "none", False, None)
        os.environ["IRODORI_TAIL_CLEAN"] = "off"
        self.assertEqual(vt("m", "none", False, None), base)
        os.environ["IRODORI_TAIL_CLEAN"] = "wave"
        self.assertNotEqual(vt("m", "none", False, None), base)
        t_wave = vt("m", "none", False, None)
        os.environ["IRODORI_TAIL_RETRY"] = "1"
        self.assertNotEqual(vt("m", "none", False, None), t_wave)

    def test_badness_prefers_clean_non_cut_candidate(self):
        cut_wav = voiced_tone(500, 0.25)
        quiet_wav = np.concatenate([voiced_tone(500, 0.25), silence(100)])
        b_cut = tc.badness({"still_cut": True}, None, cut_wav, SR)
        b_ok = tc.badness({"still_cut": False}, None, quiet_wav, SR)
        self.assertLess(b_ok, b_cut)

    def test_long_cap_seconds_bounds_overlong_conversation_sentences(self):
        ref_src = pathlib.Path(__file__).with_name("ref_audio.py").read_text(encoding="utf-8")
        ns: dict = {}
        names = ("est_morae", "short_cap_seconds", "_pause_bonus_seconds", "long_cap_seconds")
        for node in ast.parse(ref_src).body:
            keep = isinstance(node, ast.FunctionDef) and node.name in names
            keep = keep or (isinstance(node, ast.Assign) and any(getattr(t, "id", "") == "_SMALL" for t in node.targets))
            if keep:
                exec(compile(ast.Module(body=[node], type_ignores=[]), "ref_cap", "exec", __future__.annotations.compiler_flag), ns)
        lc = ns["long_cap_seconds"]
        sc = ns["short_cap_seconds"]
        # 12 モーラ以下は short_cap_seconds と同じ
        self.assertEqual(lc("そうだね。"), sc("そうだね。"))
        # 15〜17 モーラ帯では 5.5〜6.0 秒の過大予測を抑える（約 3.8〜4.4 秒）
        c15 = lc("7時だね？はいはい、わかったよ。")
        self.assertIsNotNone(c15)
        self.assertGreater(c15, 3.8)
        self.assertLess(c15, 4.6)
        c17 = lc("もう、そんなの気にしてないってば。")
        self.assertIsNotNone(c17)
        self.assertGreater(c17, 3.8)
        self.assertLess(c17, 4.6)


if __name__ == "__main__":
    unittest.main()
