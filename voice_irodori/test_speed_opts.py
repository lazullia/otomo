"""r165: IRODORI_DEFAULT_NUM_STEPS・IRODORI_SPEED_RECIPE の読み方の確かめ（仲立ちを読み込まずに、関数だけを取り出して試す）。"""
import __future__
import ast
import os
import pathlib
import unittest

SRC = pathlib.Path(__file__).with_name("irodori_voice_server.py").read_text(encoding="utf-8")
NS: dict = {"os": os, "json": __import__("json")}
NAMES = ("default_num_steps_from_env", "req_num_steps", "voice_tag", "ref_items_from_env", "speed_recipe_from_env", "codec_dtype_from_env")
for node in ast.parse(SRC).body:
    keep = isinstance(node, ast.FunctionDef) and node.name in NAMES
    keep = keep or (isinstance(node, ast.Assign) and any(getattr(t, "id", "") == "SPEED_RECIPES" for t in node.targets))
    if keep:
        exec(compile(ast.Module(body=[node], type_ignores=[]), "speed_opts", "exec", __future__.annotations.compiler_flag), NS)


class DefaultSteps(unittest.TestCase):
    def setUp(self):
        self.old = os.environ.pop("IRODORI_DEFAULT_NUM_STEPS", None)

    def tearDown(self):
        os.environ.pop("IRODORI_DEFAULT_NUM_STEPS", None)
        if self.old is not None:
            os.environ["IRODORI_DEFAULT_NUM_STEPS"] = self.old

    def test_unset_is_model_default(self):
        self.assertIsNone(NS["default_num_steps_from_env"]())
        os.environ["IRODORI_DEFAULT_NUM_STEPS"] = " "
        self.assertIsNone(NS["default_num_steps_from_env"]())

    def test_set(self):
        os.environ["IRODORI_DEFAULT_NUM_STEPS"] = "24"
        self.assertEqual(NS["default_num_steps_from_env"](), 24)

    def test_bad(self):
        for v in ("0", "-3", "x"):
            os.environ["IRODORI_DEFAULT_NUM_STEPS"] = v
            with self.assertRaises(ValueError):
                NS["default_num_steps_from_env"]()

    def test_request_steps_kept(self):
        f = NS["req_num_steps"]
        self.assertEqual(f({"num_steps": 1}, 24), 1)  # 温め
        self.assertEqual(f({"num_steps": 6}, 24), 6)
        self.assertEqual(f({"num_steps": None}, 24), 24)
        self.assertEqual(f({}, 24), 24)
        self.assertIsNone(f({}, None))
        self.assertEqual(f({"num_steps": 1}, None), 1)


class VoiceTag(unittest.TestCase):
    """r165: 新しい変数が空なら、前もって作った声の指紋は今までと同じ"""

    KEYS = ("IRODORI_SPEED_PATCH", "IRODORI_DEFAULT_NUM_STEPS", "IRODORI_SPEED_RECIPE", "IRODORI_CODEC_DTYPE")

    def setUp(self):
        self.old = {k: os.environ.pop(k, None) for k in self.KEYS}

    def tearDown(self):
        for k, v in self.old.items():
            os.environ.pop(k, None)
            if v is not None:
                os.environ[k] = v

    def test_unset_keeps_old_tag(self):
        import hashlib
        import json

        keys = ("IRODORI_REF_MAX_SECONDS", "IRODORI_REF_TRIM", "IRODORI_SHORT_CAP", "IRODORI_END_BANG", "IRODORI_MELT_PUNCT",
                "IRODORI_MELT_MAXCHARS", "IRODORI_DURATION_SCALE", "IRODORI_SHORT_PAD_MS")
        ckpt = "Aratako/Irodori-TTS-v4.1-Small-MF"
        old = json.dumps([ckpt, "none", False, None, [], [os.environ.get(k, "") for k in keys]], ensure_ascii=False, default=str)
        want = hashlib.sha256(old.encode()).hexdigest()[:16]
        self.assertEqual(NS["voice_tag"](ckpt, "none", False, None), want)

    def test_set_changes_tag(self):
        base = NS["voice_tag"]("m", "none", False, None)
        os.environ["IRODORI_DEFAULT_NUM_STEPS"] = "24"
        self.assertNotEqual(NS["voice_tag"]("m", "none", False, None), base)

    def test_recipe_changes_tag(self):
        os.environ["IRODORI_SPEED_PATCH"] = "/x/speed_patch.py"
        b = NS["voice_tag"]("m", "none", False, None)
        os.environ["IRODORI_SPEED_RECIPE"] = "A"
        self.assertNotEqual(NS["voice_tag"]("m", "none", False, None), b)


class Recipe(unittest.TestCase):
    """r165: IRODORI_SPEED_RECIPE（空なら B = LUNA の組）"""

    def setUp(self):
        self.old = {k: os.environ.pop(k, None) for k in ("IRODORI_SPEED_RECIPE", "IRODORI_CODEC_DTYPE")}

    def tearDown(self):
        for k, v in self.old.items():
            os.environ.pop(k, None)
            if v is not None:
                os.environ[k] = v

    def test_default_is_b(self):
        name, opts = NS["speed_recipe_from_env"]()
        self.assertEqual(name, "B")
        self.assertEqual(opts, dict(fold_codec=True, rope=True, fuse=True, model_dtype="bf16", codec_dtype="bf16"))
        self.assertNotIn("snake", opts)

    def test_a(self):
        os.environ["IRODORI_SPEED_RECIPE"] = "a"
        name, opts = NS["speed_recipe_from_env"]()
        self.assertEqual(name, "A")
        self.assertTrue(opts["snake"])
        self.assertNotIn("codec_dtype", opts)

    def test_no_lossy_extras(self):
        for opts in NS["SPEED_RECIPES"].values():
            self.assertNotIn("svd", opts)
            self.assertNotIn("int8", opts)

    def test_bad(self):
        os.environ["IRODORI_SPEED_RECIPE"] = "C"
        with self.assertRaises(ValueError):
            NS["speed_recipe_from_env"]()

    def test_copy(self):
        NS["speed_recipe_from_env"]()[1]["fuse"] = False
        self.assertTrue(NS["SPEED_RECIPES"]["B"]["fuse"])

    def test_codec_unset_keeps_recipe(self):
        os.environ["IRODORI_CODEC_DTYPE"] = " "
        name, opts = NS["speed_recipe_from_env"]()
        self.assertEqual(name, "B")
        self.assertEqual(opts["codec_dtype"], "bf16")
        self.assertIsNone(NS["codec_dtype_from_env"]())

    def test_codec_fp32_overrides_b(self):
        os.environ["IRODORI_CODEC_DTYPE"] = "FP32"
        name, opts = NS["speed_recipe_from_env"]()
        self.assertEqual(name, "B")
        self.assertEqual(opts["codec_dtype"], "fp32")
        self.assertEqual(opts["model_dtype"], "bf16")
        self.assertTrue(opts["fuse"])
        # 組そのものは変えない
        self.assertEqual(NS["SPEED_RECIPES"]["B"]["codec_dtype"], "bf16")

    def test_codec_bf16_on_b(self):
        os.environ["IRODORI_CODEC_DTYPE"] = "bf16"
        _, opts = NS["speed_recipe_from_env"]()
        self.assertEqual(opts["codec_dtype"], "bf16")

    def test_codec_fp32_on_a(self):
        os.environ["IRODORI_SPEED_RECIPE"] = "A"
        os.environ["IRODORI_CODEC_DTYPE"] = "fp32"
        _, opts = NS["speed_recipe_from_env"]()
        self.assertEqual(opts["codec_dtype"], "fp32")
        self.assertTrue(opts["snake"])

    def test_codec_bad(self):
        os.environ["IRODORI_CODEC_DTYPE"] = "fp16"
        with self.assertRaises(ValueError):
            NS["speed_recipe_from_env"]()


class CodecTag(unittest.TestCase):
    """IRODORI_CODEC_DTYPE が空なら指紋は今までと同じ。speed_patch と一緒に付けたときだけ変わる。"""

    KEYS = ("IRODORI_SPEED_PATCH", "IRODORI_DEFAULT_NUM_STEPS", "IRODORI_SPEED_RECIPE", "IRODORI_CODEC_DTYPE")

    def setUp(self):
        self.old = {k: os.environ.pop(k, None) for k in self.KEYS}

    def tearDown(self):
        for k, v in self.old.items():
            os.environ.pop(k, None)
            if v is not None:
                os.environ[k] = v

    def test_codec_without_patch_keeps_old_tag(self):
        base = NS["voice_tag"]("m", "none", False, None)
        os.environ["IRODORI_CODEC_DTYPE"] = "fp32"
        self.assertEqual(NS["voice_tag"]("m", "none", False, None), base)

    def test_codec_with_patch_changes_tag(self):
        os.environ["IRODORI_SPEED_PATCH"] = "/x/speed_patch.py"
        base = NS["voice_tag"]("m", "none", False, None)
        os.environ["IRODORI_CODEC_DTYPE"] = "fp32"
        self.assertNotEqual(NS["voice_tag"]("m", "none", False, None), base)


if __name__ == "__main__":
    unittest.main()
