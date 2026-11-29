"""夜間 B: end_bang の確かめ（仲立ちを読み込まずに、関数だけを取り出して試す）。"""
import ast
import pathlib
import unittest

SRC = pathlib.Path(__file__).with_name("irodori_voice_server.py").read_text(encoding="utf-8")
NS: dict = {}
for node in ast.parse(SRC).body:
    if isinstance(node, ast.FunctionDef) and node.name in ("end_bang", "tail_cut"):
        exec(compile(ast.Module(body=[node], type_ignores=[]), "end_bang", "exec"), NS)


class EndBang(unittest.TestCase):
    def test_period_and_comma_become_bang(self):
        self.assertEqual(NS["end_bang"]("いいね。"), "いいね！")
        self.assertEqual(NS["end_bang"]("ちょっと休憩しよう、"), "ちょっと休憩しよう！")
        self.assertEqual(NS["end_bang"]("いいね。 "), "いいね！")

    def test_others_unchanged(self):
        for t in ["本当？", "そうだね！", "", "うん"]:
            self.assertEqual(NS["end_bang"](t), t)


class TailCut(unittest.TestCase):
    def test_loud_end_is_cut(self):
        self.assertTrue(NS["tail_cut"]([0.0] * 100 + [0.5] * 240, 24000))

    def test_quiet_end_is_not_cut(self):
        self.assertFalse(NS["tail_cut"]([0.5] * 100 + [0.001] * 240, 24000))
        self.assertFalse(NS["tail_cut"]([], 24000))


if __name__ == "__main__":
    unittest.main()
