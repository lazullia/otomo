"""#65: IRODORI_SENT_GAP_MS（文分割＆無音挿入・オフ時ビット同一性）の単体テスト。"""
import ast
import pathlib
import re
import unittest

import torch

SRC = pathlib.Path(__file__).with_name("irodori_voice_server.py").read_text(encoding="utf-8")
NS: dict = {"re": re, "torch": torch}
for node in ast.parse(SRC).body:
    if isinstance(node, ast.Assign):
        for tgt in node.targets:
            if isinstance(tgt, ast.Name) and tgt.id == "_SENT_GAP_SPLIT_RE":
                exec(compile(ast.Module(body=[node], type_ignores=[]), "sent_gap", "exec"), NS)
    elif isinstance(node, ast.FunctionDef) and node.name in ("split_sentences_for_gap", "concat_with_gap"):
        exec(compile(ast.Module(body=[node], type_ignores=[]), "sent_gap", "exec"), NS)


class TestSentGap(unittest.TestCase):
    def test_single_sentence_unchanged(self):
        self.assertEqual(NS["split_sentences_for_gap"]("おかえり。"), ["おかえり。"])
        self.assertEqual(NS["split_sentences_for_gap"]("元気？"), ["元気？"])
        self.assertEqual(NS["split_sentences_for_gap"]("ただいま"), ["ただいま"])

    def test_multi_sentence_split(self):
        self.assertEqual(
            NS["split_sentences_for_gap"]("仕方ないなあ。おやすみ。"),
            ["仕方ないなあ。", "おやすみ。"],
        )
        self.assertEqual(
            NS["split_sentences_for_gap"]("何が？ちゃんと話しなよ。"),
            ["何が？", "ちゃんと話しなよ。"],
        )
        self.assertEqual(
            NS["split_sentences_for_gap"]("えっ！？ほんとに？すごいじゃん！"),
            ["えっ！？", "ほんとに？", "すごいじゃん！"],
        )

    def test_closing_quote_stays_attached(self):
        self.assertEqual(
            NS["split_sentences_for_gap"]("「おはよう。」今日もいい天気だね。"),
            ["「おはよう。」", "今日もいい天気だね。"],
        )

    def test_off_is_bit_identical(self):
        orig = torch.linspace(-0.5, 0.5, 4800, dtype=torch.float32)
        out = NS["concat_with_gap"]([orig], 48000, 0)
        self.assertTrue(torch.equal(orig, out))
        pcm_orig = (orig * 32767.0).round().to(torch.int16).numpy().tobytes()
        pcm_out = (out * 32767.0).round().to(torch.int16).numpy().tobytes()
        self.assertEqual(pcm_orig, pcm_out)

    def test_gap_insertion_exact_samples(self):
        a = torch.full((1000,), 0.25, dtype=torch.float32)
        b = torch.full((1500,), -0.25, dtype=torch.float32)
        sr = 48000
        gap_ms = 250
        expected_gap = int(round(sr * gap_ms / 1000.0))  # 12000 samples
        joined = NS["concat_with_gap"]([a, b], sr, gap_ms)
        self.assertEqual(len(joined), 1000 + expected_gap + 1500)
        self.assertTrue(torch.equal(joined[:1000], a))
        self.assertTrue(torch.equal(joined[1000 : 1000 + expected_gap], torch.zeros(expected_gap)))
        self.assertTrue(torch.equal(joined[1000 + expected_gap :], b))


if __name__ == "__main__":
    unittest.main()
