import unittest

import melt_pick as m


class T(unittest.TestCase):
    def test_seeds(self):
        self.assertEqual(m.seeds_for(0, 3, False), [0, 1000, 2000])
        self.assertEqual(m.seeds_for(5, 3, True), [5, 1005])
        self.assertEqual(m.seeds_for(0, 0, False), [0])

    def test_pick_takes_the_highest(self):
        fake = {0: 0.20, 1000: 0.61, 2000: 0.55}
        c, sc, s, n, first = m.choose(lambda s: s, lambda c: fake[c], [0, 1000, 2000], False, 0.324)
        self.assertEqual((c, sc, s, n, first), (1000, 0.61, 1000, 3, 0.20))

    def test_retry_only_when_melted(self):
        fake = {0: 0.50, 1000: 0.70}
        self.assertEqual(m.choose(lambda s: s, lambda c: fake[c], [0, 1000], True, 0.324)[3], 1)
        fake = {0: 0.30, 1000: 0.25}
        c, sc, s, n, first = m.choose(lambda s: s, lambda c: fake[c], [0, 1000], True, 0.324)
        self.assertEqual((c, n, first), (0, 2, 0.30))  # 作り直しが悪ければ最初を使う

    def test_swap_punct(self):
        self.assertEqual(m.swap_punct("いいね。", 12), "いいね！")
        self.assertEqual(m.swap_punct("いいね！", 12), "いいね！")
        self.assertEqual(m.swap_punct("とても長い文なので変えないでおくよ。", 12), "とても長い文なので変えないでおくよ。")

    def test_applies(self):
        self.assertTrue(m.applies(4, 12, False))
        self.assertFalse(m.applies(13, 12, False))
        self.assertFalse(m.applies(3, 12, True))


if __name__ == "__main__":
    unittest.main()
