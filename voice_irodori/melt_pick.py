"""r26: 声の溶け（参照との話者の近さが低い）を減らす選び方。純粋な関数だけ（テストは test_melt_pick.py）。

- pick: 短い区切りを K 個の seed で作り、近さがいちばん高いものを使う（--melt-pick K）
- retry: まず 1 つ作り、近さが閾値以下（溶け）なら別の seed で 1 度だけ作り直し、高い方を使う（--melt-retry）
作り手は 1 つ（MPS の 1 つのモデル）なので、候補は順に作る（並べては作らない）。"""

SEED_STEP = 1000


def seeds_for(base, k, retry):
    """試す seed の並び。retry なら 2 つまで、pick なら k 個。"""
    n = 2 if retry else max(1, int(k))
    return [base + i * SEED_STEP for i in range(n)]


def choose(gen, score, seeds, retry, thr):
    """gen(seed) で作り、score(候補) で近さを測る。返り値 (候補, 近さ, 選んだ seed, 作った数, 最初の近さ)。
    retry のときは、最初の近さが thr より高ければそこで止める。"""
    best = None
    first = None
    tries = 0
    for s in seeds:
        c = gen(s)
        sc = float(score(c))
        tries += 1
        if first is None:
            first = sc
        if best is None or sc > best[1]:
            best = (c, sc, s)
        if retry and sc > thr:
            break
    return best[0], best[1], best[2], tries, first


def swap_punct(text, max_chars):
    """(f) 短い区切りの終わりの「。」を「！」にした文（声に渡す文だけ。表示・記録の文は変えない）。"""
    if 0 < len(text) <= max_chars and text.endswith("。"):
        return text[:-1] + "！"
    return text


def applies(text_chars, max_chars, ping):
    """選び方を使う区切りか（短い区切りだけ。温めの声は除く）。"""
    return (not ping) and 0 < text_chars <= max_chars
