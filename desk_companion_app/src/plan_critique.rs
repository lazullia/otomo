pub const MIN_CHARS: usize = 10;

const TOPICS: &[&str] = &[
    "就農", "農業", "農家", "農園", "農場", "畑", "田んぼ", "水田", "ハウス", "栽培", "作付", "植え", "収穫", "収量", "反収", "出荷",
    "直売", "販路", "卸", "契約栽培", "加工", "売上", "売り上げ", "利益", "黒字", "赤字", "収入", "年収", "月収", "所得", "儲",
    "単価", "原価", "経費", "コスト", "資金", "補助金", "助成", "融資", "借入", "借り入れ", "借りて", "投資", "設備", "機械",
    "トラクター", "農地", "人手", "雇", "研修", "事業", "起業", "開業", "独立", "脱サラ", "商売", "お客", "客単価", "計画", "売れ", "稼",
];

const MARKS: &[&str] = &[
    "つもり", "予定", "見込", "想定", "前提", "目標", "いける", "いけそう", "行ける", "なんとかなる", "何とかなる", "どうにかなる",
    "大丈夫", "余裕", "はず", "だろう", "いけると思", "できると思", "売れると思", "稼げると思", "なると思", "できそう", "一年目", "1年目", "１年目", "初年度", "来年から",
    "年後", "年で", "毎月", "月に", "年に", "万円", "万は", "万で", "万く", "万売", "万稼", "倍", "割", "全部", "すぐ", "楽勝",
];

const ASK_OK: &[&str] = &["思う", "いける", "行ける", "どう", "大丈夫", "甘い", "無理", "現実的", "いけそう"];

pub const DEFAULT_EXAMPLES: &[(&str, &str)] = &[
    (
        "来年就農して、一年目からトマトで売上600万はいけると思う",
        "ずいぶん強気だね。一年目からベテラン並みに採れる計算になってない",
    ),
    (
        "販路は直売所とネットでなんとかなると思うんだよね",
        "なんとかなる、は計画じゃなくて願望だよ。月にいくつ売れるか、一か所で試してみたら",
    ),
    (
        "補助金が下りる前提で、機械は全部新品でそろえるつもり",
        "それ、補助金が落ちたら全部止まるよね。下りなかったときの組み方も一つ持っておきなよ",
    ),
    (
        "米と野菜を両方やれば、どっちかはうまくいくでしょ",
        "両方とも中途半端になる線は考えた。手が回るか、一日の作業を書き出してみて",
    ),
    (
        "SNSでバズれば、お客さんは勝手に来ると思う",
        "バズる頼みの集客は、ほぼ宝くじだよ。バズらなくても来る人を先に数えておいたら",
    ),
    (
        "父の畑を継ぐから、農地と機械の心配はいらないかな",
        "それで済むなら楽だけどね。機械の年数と修理代だけは今のうちに見ておきなよ",
    ),
    (
        "冬はハウスで葉物を作って、一年中収入がある予定",
        "一年中って、暖房代は入ってるの。冬の燃料代を引いても残るか、一度計算してみて",
    ),
    (
        "市場より高く売れるから、直売だけで食べていけるはず",
        "高く売れても、数が出なければ同じことだよ。一日に何人来る場所か、先に見てきたら",
    ),
];

pub const PICK: usize = 3;

pub fn default_examples() -> Vec<(String, String)> {
    DEFAULT_EXAMPLES.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect()
}

fn asks(t: &str) -> bool {
    t.ends_with(['？', '?']) || t.ends_with("かな") || t.ends_with("かね") || t.ends_with("っけ")
}

pub fn plan_heard(heard: &str) -> bool {
    let t = heard.trim().trim_end_matches(['。', ' ', '　', '！', '!']);
    if t.chars().count() < MIN_CHARS || crate::llm::down_heard(t) {
        return false;
    }
    if !TOPICS.iter().any(|w| t.contains(w)) || !MARKS.iter().any(|w| t.contains(w)) {
        return false;
    }
    !asks(t) || ASK_OK.iter().any(|w| t.contains(w))
}

pub fn pick<'a>(examples: &'a [(String, String)], heard: &str) -> Vec<&'a (String, String)> {
    if examples.len() <= PICK {
        return examples.iter().collect();
    }
    let h = heard.chars().fold(0usize, |h, c| h.wrapping_mul(31).wrapping_add(c as usize));
    let start = h % examples.len();
    (0..PICK).map(|i| &examples[(start + i * 3) % examples.len()]).collect()
}

pub fn note(examples: &[(String, String)], heard: &str) -> String {
    let ex: Vec<String> = pick(examples, heard)
        .iter()
        .map(|(a, b)| format!("「{a}」→「{b}」"))
        .collect();
    let ex = if ex.is_empty() {
        String::new()
    } else {
        format!("言い方の例（実際の会話ではない。形はまねない）: {}。", ex.join("、"))
    };
    format!(
        "（返事の向け方: 相手は事業や農業の計画・見込みを話している。計画のいちばん甘いところを一つだけ選んで一言で突き、確かめ方か控えめな見込みを短く添える。言い方は毎回変え、決まった言い出しや「前提だね」「まずは〜しておきなよ」の形をくり返さない。聞き返す・皮肉を一言まぜる・もしもの場合を言うなど、いつもの少し偉そうで理屈っぽい口調のままでよい。計画そのものは否定せず、説教もしない。添えられたデータに無い数字・制度・相場は言わない。{ex}）\n"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plans_with_an_assumption_are_caught() {
        for h in [
            "来年就農して、一年目からトマトで売上600万はいけると思う",
            "販路は直売所とネットでなんとかなると思うんだよね",
            "補助金が下りる前提で、機械は全部新品でそろえるつもり",
            "ハウス2棟でイチゴやって、3年で投資は回収できる見込み",
            "脱サラして農業やるつもり、貯金は300万あるから大丈夫",
            "直売所に毎月20万くらいは出せると思うんだ",
            "有機でやれば単価が倍になるから黒字になるはず",
            "一年目から月収30万は稼げると思う？",
        ] {
            assert!(plan_heard(h), "{h}");
        }
    }

    #[test]
    fn chat_facts_and_low_moods_are_left_alone() {
        for h in [
            "ただいま",
            "今日は畑で草むしりしてきた",
            "就農準備資金っていくら？",
            "経営開始資金の条件って何だっけ",
            "就農の計画が全然うまくいかない、不安",
            "トマトの収穫、楽しかったよ",
            "明日は雨らしいよ",
            "ルナ、ちょっと聞いてよ",
            "補助金って来年もあるかな",
        ] {
            assert!(!plan_heard(h), "{h}");
        }
    }

    #[test]
    fn eval_items_split_the_same_way() {
        let sample = concat!(
            "{\"heard\":\"販路は直売所とネットでなんとかなると思う\",\"cat\":\"plan\"}\n",
            "{\"heard\":\"一年目から月収30万は稼げると思う？\",\"cat\":\"plan\"}\n",
            "{\"heard\":\"今日は畑で草むしりしてきた\",\"cat\":\"chat\"}\n",
            "{\"heard\":\"就農準備資金っていくら？\",\"cat\":\"fact\"}\n",
        );
        for line in sample.lines() {
            let v: serde_json::Value = serde_json::from_str(line).unwrap();
            let h = v["heard"].as_str().unwrap();
            assert_eq!(plan_heard(h), v["cat"] == "plan", "{h}");
        }
    }

    #[test]
    fn note_carries_examples_and_rules() {
        let n = note(&default_examples(), "販路は直売所とネットでなんとかなると思う");
        assert!(n.starts_with('（') && n.ends_with("）\n"));
        assert!(n.contains("甘いところ") && n.contains("データに無い数字"));
        assert_eq!(n.matches("」→「").count(), PICK);
        assert!(!note(&[], "x").contains("言い方の例"));
        let ex = default_examples();
        let mut seen = std::collections::HashSet::new();
        for h in ["ハウス2棟でイチゴやって", "脱サラして農業やるつもり", "直売所に毎月20万", "有機でやれば単価が倍", "一年目から月収30万"] {
            let p = pick(&ex, h);
            assert_eq!(p.len(), PICK);
            assert_eq!(p.iter().collect::<std::collections::HashSet<_>>().len(), PICK);
            seen.extend(p.into_iter().cloned());
        }
        assert!(seen.len() > PICK);
    }

    #[test]
    fn default_replies_fit_the_length() {
        for (_, r) in DEFAULT_EXAMPLES {
            assert!(r.chars().count() <= 60, "{r}");
        }
    }
}
