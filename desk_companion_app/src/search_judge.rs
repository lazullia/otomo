use std::time::{Duration, Instant};

pub const MIN_CHARS: usize = 5;
pub const MAX_CHARS: usize = 80;
pub const NEED: i32 = 4;
pub const FOLLOW_WINDOW: Duration = Duration::from_secs(120);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Money,
    Rule,
    Price,
    Number,
    Org,
    Date,
    News,
}

impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Kind::Money => "支援",
            Kind::Rule => "制度",
            Kind::Price => "価格",
            Kind::Number => "数値",
            Kind::Org => "組織",
            Kind::Date => "期日",
            Kind::News => "時事",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Skip {
    Length,
    NoTopic,
    NoAsk,
    Low,
}

impl Skip {
    pub fn name(self) -> &'static str {
        match self {
            Skip::Length => "長さ",
            Skip::NoTopic => "話題なし",
            Skip::NoAsk => "問いでない",
            Skip::Low => "点が足りない",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Judged {
    pub query: String,
    pub kind: Option<Kind>,
    pub topic: i32,
    pub fresh: i32,
    pub ask: i32,
    pub minus: i32,
    pub skip: Option<Skip>,
    pub follow: bool,
}

impl Judged {
    pub fn score(&self) -> i32 {
        self.topic + self.fresh + self.ask + self.minus
    }

    pub fn search(&self) -> bool {
        self.skip.is_none()
    }
}

use Kind::*;

const TOPICS: &[(&str, Kind, i32)] = &[
    ("補助金", Money, 3),
    ("助成金", Money, 3),
    ("給付金", Money, 3),
    ("交付金", Money, 3),
    ("支援金", Money, 3),
    ("奨励金", Money, 3),
    ("補助事業", Money, 3),
    ("補助率", Money, 3),
    ("経営開始資金", Money, 3),
    ("就農準備資金", Money, 3),
    ("青年等就農資金", Money, 3),
    ("認定新規就農者", Money, 3),
    ("認定農業者", Money, 3),
    ("収入保険", Money, 3),
    ("直接支払", Money, 3),
    ("水田活用", Money, 3),
    ("スーパーL", Money, 3),
    ("無利子", Money, 2),
    ("融資", Money, 2),
    ("貸付", Money, 2),
    ("共済", Money, 2),
    ("補助", Money, 2),
    ("助成", Money, 2),
    ("給付", Money, 2),
    ("新規就農", Money, 2),
    ("就農", Money, 1),
    ("支援", Money, 1),
    ("法改正", Rule, 3),
    ("農地法", Rule, 3),
    ("農地転用", Rule, 3),
    ("農振", Rule, 3),
    ("農薬登録", Rule, 3),
    ("残留基準", Rule, 3),
    ("使用基準", Rule, 2),
    ("有機JAS", Rule, 3),
    ("食品表示", Rule, 3),
    ("インボイス", Rule, 3),
    ("飛行許可", Rule, 3),
    ("制度", Rule, 2),
    ("法律", Rule, 2),
    ("改正", Rule, 2),
    ("規制", Rule, 2),
    ("条例", Rule, 2),
    ("許可", Rule, 2),
    ("届出", Rule, 2),
    ("届け出", Rule, 2),
    ("免許", Rule, 2),
    ("要件", Rule, 2),
    ("税金", Rule, 2),
    ("消費税", Rule, 2),
    ("所得税", Rule, 2),
    ("固定資産税", Rule, 2),
    ("控除", Rule, 2),
    ("確定申告", Rule, 2),
    ("青色申告", Rule, 2),
    ("減税", Rule, 2),
    ("免税", Rule, 2),
    ("GAP", Rule, 2),
    ("ふるさと納税", Rule, 3),
    ("みどりの食料システム", Rule, 3),
    ("品種登録", Rule, 3),
    ("農業法人", Rule, 2),
    ("法人化", Rule, 2),
    ("特定技能", Rule, 2),
    ("技能実習", Rule, 2),
    ("在留", Rule, 2),
    ("資格", Rule, 1),
    ("登録", Rule, 2),
    ("農薬", Rule, 1),
    ("法人", Rule, 1),
    ("最低賃金", Price, 3),
    ("金利", Price, 3),
    ("為替", Price, 3),
    ("株価", Price, 3),
    ("米価", Price, 3),
    ("地価", Price, 3),
    ("小作料", Price, 3),
    ("市場価格", Price, 3),
    ("卸値", Price, 3),
    ("買取価格", Price, 3),
    ("概算金", Price, 3),
    ("価格", Price, 2),
    ("値段", Price, 2),
    ("相場", Price, 2),
    ("料金", Price, 2),
    ("単価", Price, 2),
    ("時給", Price, 2),
    ("賃料", Price, 2),
    ("地代", Price, 2),
    ("肥料代", Price, 2),
    ("燃料代", Price, 2),
    ("電気代", Price, 2),
    ("ガソリン代", Price, 2),
    ("値動き", Price, 2),
    ("費用", Price, 1),
    ("コスト", Price, 1),
    ("自給率", Number, 3),
    ("市場規模", Number, 3),
    ("就農者数", Number, 3),
    ("作付面積", Number, 3),
    ("産出額", Number, 3),
    ("輸出額", Number, 3),
    ("平均収量", Number, 3),
    ("作況", Number, 3),
    ("耕作放棄地", Number, 2),
    ("統計", Number, 2),
    ("人口", Number, 2),
    ("生産量", Number, 2),
    ("出荷量", Number, 2),
    ("輸入量", Number, 2),
    ("生産額", Number, 2),
    ("収量", Number, 2),
    ("シェア", Number, 2),
    ("農家数", Number, 2),
    ("平均年齢", Number, 2),
    ("日本政策金融公庫", Org, 3),
    ("農地中間管理機構", Org, 3),
    ("農地バンク", Org, 2),
    ("普及センター", Org, 3),
    ("普及指導センター", Org, 3),
    ("営農指導", Org, 2),
    ("農業委員会", Org, 3),
    ("農業会議", Org, 3),
    ("農水省", Org, 2),
    ("農林水産省", Org, 2),
    ("経産省", Org, 2),
    ("経済産業省", Org, 2),
    ("環境省", Org, 2),
    ("国交省", Org, 2),
    ("国土交通省", Org, 2),
    ("厚労省", Org, 2),
    ("総務省", Org, 2),
    ("財務省", Org, 2),
    ("県庁", Org, 2),
    ("市役所", Org, 2),
    ("役場", Org, 2),
    ("農協", Org, 2),
    ("JA", Org, 2),
    ("公庫", Org, 2),
    ("支援機関", Org, 2),
    ("窓口", Org, 2),
    ("相談先", Org, 2),
    ("相談", Org, 1),
    ("自治体", Org, 1),
    ("組合", Org, 1),
    ("協会", Org, 1),
    ("機構", Org, 1),
    ("締め切り", Date, 3),
    ("締切", Date, 3),
    ("公募", Date, 3),
    ("申請期間", Date, 3),
    ("施行", Date, 3),
    ("募集", Date, 2),
    ("受付", Date, 2),
    ("鳥インフルエンザ", News, 3),
    ("鳥インフル", News, 3),
    ("豚熱", News, 3),
    ("口蹄疫", News, 3),
    ("ニュース", News, 2),
    ("新品種", News, 2),
    ("発表", News, 2),
    ("決まった", News, 2),
    ("値上がり", News, 2),
    ("値下がり", News, 2),
    ("値上げ", News, 2),
    ("反収", Number, 3),
    ("農業所得", Number, 3),
    ("経営費", Number, 3),
    ("下限面積", Rule, 3),
    ("営業許可", Rule, 3),
    ("狩猟免許", Rule, 3),
    ("労災", Rule, 3),
    ("社会保険", Rule, 3),
    ("雇用保険", Rule, 3),
    ("残業代", Rule, 3),
    ("災害復旧", Money, 3),
    ("義務", Rule, 2),
    ("手続き", Rule, 2),
    ("申込", Rule, 2),
    ("申し込み", Rule, 2),
    ("申込み", Rule, 2),
    ("申請", Rule, 2),
    ("決まり", Rule, 2),
    ("ルール", Rule, 2),
    ("規則", Rule, 2),
    ("基準", Rule, 2),
    ("表示", Rule, 2),
    ("保険", Rule, 2),
    ("賃金", Price, 2),
    ("給料", Price, 2),
    ("平均", Number, 2),
    ("全国", Number, 2),
    ("所得", Number, 2),
    ("面積", Number, 2),
    ("被害", News, 2),
    ("災害", News, 2),
    ("復旧", Money, 2),
    ("獣害", Money, 2),
    ("鳥獣", Money, 2),
    ("専門家派遣", Org, 3),
    ("農政課", Org, 3),
    ("道の駅", Org, 2),
    ("直売所", Org, 2),
    ("給食", Org, 2),
    ("廃止", News, 2),
    ("台風", News, 1),
    ("大雨", News, 1),
    ("霜", News, 1),
    ("雇う", Rule, 1),
    ("販売", Price, 1),
];

const DOMAIN: &[&str] = &[
    "農業", "農家", "農地", "田んぼ", "畑", "ハウス", "果樹", "野菜", "お米", "いちご", "就農", "営農", "作物",
    "10a", "一反", "出荷", "収穫",
];

const FRESH: &[(&str, i32)] = &[
    ("最新", 3),
    ("今年度", 2),
    ("来年度", 2),
    ("今年", 2),
    ("今月", 2),
    ("現在", 2),
    ("最近", 2),
    ("変わった", 2),
    ("変わる", 2),
    ("新しく", 1),
    ("新しい", 1),
    ("来年", 1),
    ("今後", 1),
    ("今", 1),
    ("いま", 1),
    ("上がって", 1),
    ("下がって", 1),
    ("令和", 1),
    ("まだ", 1),
];

const ASK_STRONG: &[&str] = &[
    "いくら",
    "何円",
    "何万",
    "何人",
    "何割",
    "何パーセント",
    "何％",
    "何%",
    "何トン",
    "何キロ",
    "何ヘクタール",
    "何反",
    "何歳",
    "何年",
    "何月",
    "どのくらい",
    "どれくらい",
    "どのぐらい",
    "どれぐらい",
    "いつから",
    "いつまで",
    "いつ",
    "どこ",
    "誰が",
    "どうなって",
    "どうなった",
    "どうなる",
    "どう変わ",
    "どんな",
    "どういう",
    "知りたい",
    "教えて",
    "いくつ",
    "何種",
    "何人から",
    "たりする",
];

const ASK_WITH_MARK: &[&str] = &[
    "上限",
    "最大",
    "変わった",
    "要るの",
    "いるの",
    "必要",
    "もらえる",
    "使える",
    "受けられる",
    "対象",
    "条件",
    "本当",
    "ほんと",
    "出る",
    "ある",
    "要る",
    "入る",
    "違う",
    "いる",
    "なったの",
    "なった？",
    "一般的",
    "まずい",
    "大丈夫",
    "できる",
    "いいの",
];

const ASK_WEAK: &[&str] = &["知ってる", "ってある", "あるの", "あるか", "って何", "とは", "っけ"];

const ASK_TAILS: &[&str] = &[
    "か",
    "かな",
    "かね",
    "かしら",
    "っけ",
    "の",
    "だろう",
    "でしょう",
    "でしょ",
];

const MINUS: &[(&str, i32)] = &[
    ("めんどくさ", -4),
    ("面倒", -4),
    ("だるい", -4),
    ("疲れ", -3),
    ("つらい", -3),
    ("嫌だ", -3),
    ("いやだ", -3),
    ("うんざり", -4),
    ("まあいいや", -4),
    ("もういいや", -4),
    ("どうでもいい", -4),
    ("気になるけど", -2),
    ("どう思う", -4),
    ("どっちがいい", -3),
    ("どれがいい", -3),
    ("いいと思う", -3),
    ("べきかな", -3),
    ("べきだと", -3),
    ("賛成", -3),
    ("感想", -3),
    ("好き", -3),
    ("嫌い", -3),
    ("覚えてる", -4),
    ("前に調べ", -4),
    ("もう一回", -3),
    ("もう一度", -3),
    ("置いた", -4),
    ("どこだっけ", -2),
    ("保険証", -4),
    ("どこに置", -4),
    ("どこやった", -4),
    ("どこいった", -4),
    ("どこ行った", -4),
    ("前に言った", -4),
    ("前に話した", -4),
    ("この前話した", -4),
    ("さっき言った", -4),
    ("ルナは", -3),
    ("ルナって", -3),
    ("ルナの", -3),
    ("ルナも", -3),
    ("君は", -3),
    ("あなたは", -3),
    ("らしいよ", -2),
    ("んだって", -2),
    ("って聞いた", -1),
    ("意味", -2),
    ("読み方", -3),
    ("漢字", -3),
    ("語源", -3),
    ("由来", -2),
    ("歴史", -2),
    ("たとえば", -1),
    ("もし", -1),
    ("夢", -2),
    ("何がいい", -3),
    ("何にしよう", -3),
    ("どうしよう", -3),
    ("しようかな", -3),
    ("しようか", -3),
    ("任せよう", -3),
    ("ゲーム", -3),
    ("アニメ", -3),
    ("漫画", -3),
];

const REFER: &[&str] = &["それ", "その", "それって", "あれ", "あの制度", "そっち", "そこ"];

const TRIM_HEAD: &[&str] = &[
    "ねえ", "ねぇ", "ちょっと", "あの", "あのさ", "えっと", "えーと", "ところで", "そういえば", "ネットで",
    "ウェブで",
];

pub fn normalize(text: &str) -> String {
    let t: String = text
        .chars()
        .filter(|c| !matches!(c, '。' | '！' | '？' | '!' | '?' | ' ' | '　' | '…'))
        .collect();
    let mut q = t.trim_matches(|c| c == '、' || c == ',').to_string();
    loop {
        let before = q.clone();
        let mut heads: Vec<&&str> = TRIM_HEAD.iter().collect();
        heads.sort_by_key(|h| std::cmp::Reverse(h.len()));
        for h in heads {
            if let Some(r) = q.strip_prefix(*h) {
                q = r.trim_start_matches(['、', ',']).to_string();
            }
        }
        if q == before {
            break;
        }
    }
    q
}

fn topic_of(q: &str) -> (i32, Option<Kind>) {
    let mut best: Option<(i32, Kind, usize)> = None;
    let mut kinds: Vec<Kind> = Vec::new();
    let mut taken: Vec<(usize, usize)> = Vec::new();
    let mut words: Vec<&(&str, Kind, i32)> = TOPICS.iter().collect();
    words.sort_by_key(|(w, _, _)| std::cmp::Reverse(w.len()));
    for (w, k, s) in words {
        let mut from = 0;
        while let Some(p) = q[from..].find(w) {
            let a = from + p;
            let b = a + w.len();
            from = b;
            if taken.iter().any(|(x, y)| a < *y && *x < b) {
                continue;
            }
            taken.push((a, b));
            if !kinds.contains(k) {
                kinds.push(*k);
            }
            if best.is_none_or(|(bs, _, _)| *s > bs) {
                best = Some((*s, *k, a));
            }
        }
    }
    match best {
        Some((s, k, _)) => {
            let more = kinds.len() >= 2 || taken.len() >= 2 || DOMAIN.iter().any(|d| q.contains(d));
            (s + i32::from(more), Some(k))
        }
        None if fact_suffix(q) => (2, Some(Rule)),
        None => (0, None),
    }
}

const SUFFIX: &[char] = &['料', '率', '額', '費', '値', '法', '権', '税', '金', '制'];
const NOT_SUFFIX: &[&str] = &["方法", "魔法", "文法", "寸法", "作法", "金曜", "現金", "貯金", "お金", "年金"];
const FACT_WORDS: &[&str] = &["予想", "許可", "認定", "受付", "受け付け", "契約", "償却", "商標", "相続"];

fn is_kanji(c: char) -> bool {
    ('\u{4E00}'..='\u{9FFF}').contains(&c)
}

fn fact_suffix(q: &str) -> bool {
    if FACT_WORDS.iter().any(|w| q.contains(w)) {
        return true;
    }
    let cs: Vec<char> = q.chars().collect();
    cs.windows(2).any(|w| {
        is_kanji(w[0]) && SUFFIX.contains(&w[1]) && {
            let pair: String = w.iter().collect();
            !NOT_SUFFIX.contains(&pair.as_str())
        }
    })
}

fn year_named(q: &str) -> bool {
    let cs: Vec<char> = q.chars().collect();
    cs.windows(5).any(|w| {
        w[4] == '年'
            && (w[..4].iter().all(|c| c.is_ascii_digit())
                || w[..4].iter().all(|c| ('０'..='９').contains(c)))
    })
}

fn fresh_of(q: &str) -> i32 {
    let f = FRESH
        .iter()
        .filter(|(w, _)| q.contains(w))
        .map(|(_, s)| *s)
        .max()
        .unwrap_or(0);
    f.max(if year_named(q) { 2 } else { 0 })
}

fn ask_of(text: &str, q: &str) -> i32 {
    if ASK_STRONG.iter().any(|w| q.contains(w)) {
        return 2;
    }
    let mark = text.contains(['？', '?']) || ASK_TAILS.iter().any(|w| q.ends_with(w));
    if mark && ASK_WITH_MARK.iter().any(|w| q.contains(w)) {
        return 2;
    }
    if mark || ASK_WEAK.iter().any(|w| q.contains(w)) {
        return 1;
    }
    0
}

fn minus_of(q: &str) -> i32 {
    MINUS
        .iter()
        .filter(|(w, _)| q.contains(w))
        .map(|(_, s)| *s)
        .sum()
}

pub fn refers_back(q: &str) -> bool {
    REFER.iter().any(|w| q.starts_with(w))
}

pub fn judge(text: &str) -> Judged {
    judge_with(text, None)
}

pub fn judge_with(text: &str, before: Option<&str>) -> Judged {
    let q = normalize(text);
    let n = q.chars().count();
    let (mut topic, mut kind) = topic_of(&q);
    let fresh = fresh_of(&q);
    let ask = ask_of(text, &q);
    let minus = minus_of(&q);
    if topic == 0 && fresh >= 2 && ask == 2 && n >= 8 {
        topic = 2;
        kind = Some(News);
    }
    let mut query = q.clone();
    let mut follow = false;
    if topic == 0 && ask == 2 && refers_back(&q) {
        if let Some(b) = before {
            let (bt, bk) = topic_of(b);
            if bt >= 2 {
                topic = bt;
                kind = bk;
                query = format!("{b}。{q}");
                follow = true;
            }
        }
    }
    let mut j = Judged {
        query,
        kind,
        topic,
        fresh,
        ask,
        minus,
        skip: None,
        follow,
    };
    j.skip = if !(MIN_CHARS..=MAX_CHARS).contains(&n) {
        Some(Skip::Length)
    } else if topic < 2 {
        Some(Skip::NoTopic)
    } else if ask == 0 {
        Some(Skip::NoAsk)
    } else if j.score() < NEED {
        Some(Skip::Low)
    } else {
        None
    };
    j
}

#[derive(Debug, Default)]
pub struct Recent {
    last: Option<(Instant, String)>,
}

impl Recent {
    pub fn judge(&mut self, text: &str) -> Judged {
        let before = self
            .last
            .as_ref()
            .filter(|(at, _)| at.elapsed() < FOLLOW_WINDOW)
            .map(|(_, s)| s.clone());
        let j = judge_with(text, before.as_deref());
        if !j.follow && topic_of(&normalize(text)).0 >= 2 {
            self.last = Some((Instant::now(), normalize(text)));
        }
        j
    }
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Tally {
    pub hit: usize,
    pub miss: usize,
    pub extra: usize,
    pub calm: usize,
}

impl Tally {
    pub fn add(&mut self, want: bool, got: bool) {
        match (want, got) {
            (true, true) => self.hit += 1,
            (true, false) => self.miss += 1,
            (false, true) => self.extra += 1,
            (false, false) => self.calm += 1,
        }
    }

    pub fn total(&self) -> usize {
        self.hit + self.miss + self.extra + self.calm
    }

    pub fn recall(&self) -> f64 {
        ratio(self.hit, self.hit + self.miss)
    }

    pub fn precision(&self) -> f64 {
        ratio(self.hit, self.hit + self.extra)
    }

    pub fn line(&self) -> String {
        format!(
            "{} 件: 調べるべきで調べた {}・調べ漏れ {}・余計に調べた {}・調べず正しい {}（拾えた割合 {:.0}%、調べたうち正しい割合 {:.0}%）",
            self.total(),
            self.hit,
            self.miss,
            self.extra,
            self.calm,
            self.recall() * 100.0,
            self.precision() * 100.0
        )
    }
}

fn ratio(a: usize, b: usize) -> f64 {
    if b == 0 {
        1.0
    } else {
        a as f64 / b as f64
    }
}

pub struct EvalOut {
    pub all: Tally,
    pub by_kind: Vec<(String, Tally)>,
    pub wrong: Vec<String>,
    pub bad_lines: usize,
}

pub fn eval_jsonl(src: &str) -> EvalOut {
    let mut out = EvalOut {
        all: Tally::default(),
        by_kind: Vec::new(),
        wrong: Vec::new(),
        bad_lines: 0,
    };
    for line in src.lines().filter(|l| !l.trim().is_empty()) {
        let Ok(v) = serde_json::from_str::<serde_json::Value>(line) else {
            out.bad_lines += 1;
            continue;
        };
        let (Some(text), Some(want)) = (v["text"].as_str(), v["want"].as_str()) else {
            out.bad_lines += 1;
            continue;
        };
        let want = want == "search";
        let kind = v["kind"].as_str().unwrap_or("-").to_string();
        let j = if crate::delegate::search_query(text).is_some() {
            Judged {
                query: text.to_string(),
                kind: None,
                topic: 0,
                fresh: 0,
                ask: 0,
                minus: 0,
                skip: None,
                follow: false,
            }
        } else {
            judge_with(text, v["before"].as_str())
        };
        let got = j.search();
        out.all.add(want, got);
        match out.by_kind.iter_mut().find(|(k, _)| *k == kind) {
            Some((_, t)) => t.add(want, got),
            None => {
                let mut t = Tally::default();
                t.add(want, got);
                out.by_kind.push((kind.clone(), t));
            }
        }
        if want != got {
            out.wrong.push(format!(
                "{}\t{}\t{}\t点 {}（話題 {}・新しさ {}・問い {}・引き {}）{}",
                if want { "漏れ" } else { "余計" },
                kind,
                text,
                j.score(),
                j.topic,
                j.fresh,
                j.ask,
                j.minus,
                j.skip.map(|s| format!("・{}", s.name())).unwrap_or_default()
            ));
        }
    }
    out.by_kind.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn yes(t: &str) {
        let j = judge(t);
        assert!(j.search(), "{t}: {j:?}");
    }

    fn no(t: &str) {
        let j = judge(t);
        assert!(!j.search(), "{t}: {j:?}");
    }

    #[test]
    fn searches_changing_facts() {
        for t in [
            "新規就農の補助金っていくらもらえるの？",
            "ねえ、大豆の価格って今どのくらい",
            "ドローンの免許はいつから必要になったんだっけ",
            "農水省の支援ってどうなってる",
            "最低賃金は今年いくら？",
            "米の値段って最近上がってるの？",
            "経営開始資金の対象って何歳まで？",
            "農地を借りるときの窓口ってどこ？",
            "2027年の公募はいつから？",
            "収入保険って入れるの？",
            "乾燥機の減価償却って何年？",
            "インショップの手数料っていくら？",
            "和牛の子牛の競りって最近どのくらい？",
        ] {
            yes(t);
        }
    }

    #[test]
    fn stays_quiet_on_chat_and_feelings() {
        for t in [
            "今日は寒いね",
            "補助金の書類めんどくさい",
            "補助金の書類めんどくさくない？",
            "値段が高いね",
            "値段高くない？",
            "これ何？",
            "税金",
            "補助金使うのってどう思う？",
            "ルナは値段とか気にするの？",
            "前に言った補助金の話覚えてる？",
            "大豆って何科？",
            "支援してくれてありがとう",
            "保険証どこに置いたっけ",
            "前に調べてもらった就農資金の話、もう一回して",
            "どんな方法がいいかな",
        ] {
            no(t);
        }
    }

    #[test]
    fn skip_reasons() {
        assert_eq!(judge("今日は寒いね").skip, Some(Skip::NoTopic));
        assert_eq!(judge("値段が高いね").skip, Some(Skip::NoAsk));
        assert_eq!(judge("税金").skip, Some(Skip::Length));
        assert_eq!(judge("補助金使うのってどう思う？").skip, Some(Skip::Low));
        assert_eq!(
            judge(&format!("{}の補助金っていくら？", "あ".repeat(90))).skip,
            Some(Skip::Length)
        );
    }

    #[test]
    fn longer_word_wins_over_its_part() {
        let j = judge("補助率はいくら？");
        assert_eq!((j.topic, j.kind), (3, Some(Money)));
        let j = judge("市場価格はどのくらい？");
        assert_eq!((j.topic, j.kind), (3, Some(Price)));
    }

    #[test]
    fn query_drops_fillers() {
        assert_eq!(judge("ねえ、大豆の価格って今どのくらい？").query, "大豆の価格って今どのくらい");
        assert_eq!(judge("あのさ、米価はいくら？").query, "米価はいくら");
    }

    #[test]
    fn follows_up_on_earlier_topic() {
        let mut r = Recent::default();
        assert!(!r.judge("経営開始資金っていうのがあるらしいよ").search());
        let j = r.judge("それっていくらもらえるの？");
        assert!(j.search() && j.follow, "{j:?}");
        assert_eq!(j.query, "経営開始資金っていうのがあるらしいよ。それっていくらもらえるの");
        assert!(!Recent::default().judge("それっていくらもらえるの？").search());
        assert!(!judge("それっていくら？").search());
    }

    #[test]
    fn year_counts_as_fresh() {
        assert_eq!(fresh_of("2026年の米価"), 2);
        assert_eq!(fresh_of("２０２６年の米価"), 2);
        assert_eq!(fresh_of("米価"), 0);
    }

    #[test]
    fn eval_counts_lines() {
        let src = concat!(
            "{\"text\":\"米価はいくら？\",\"want\":\"search\",\"kind\":\"価格\"}\n",
            "{\"text\":\"今日は寒いね\",\"want\":\"skip\",\"kind\":\"雑談\"}\n",
            "{\"text\":\"それっていくら？\",\"want\":\"search\",\"kind\":\"支援\",\"before\":\"経営開始資金の話\"}\n",
            "{\"text\":\"大豆の歴史を調べて\",\"want\":\"search\",\"kind\":\"依頼\"}\n",
            "{\"text\":\"値段高くない？\",\"want\":\"search\",\"kind\":\"価格\"}\n",
            "壊れた行\n",
        );
        let o = eval_jsonl(src);
        assert_eq!(o.all, Tally { hit: 3, miss: 1, extra: 0, calm: 1 });
        assert_eq!(o.bad_lines, 1);
        assert_eq!(o.wrong.len(), 1);
        assert!(o.wrong[0].starts_with("漏れ\t価格\t値段高くない"));
        assert_eq!(o.by_kind.iter().find(|(k, _)| k == "価格").unwrap().1.miss, 1);
    }

    #[test]
    fn tally_counts() {
        let mut t = Tally::default();
        t.add(true, true);
        t.add(true, false);
        t.add(false, true);
        t.add(false, false);
        t.add(false, false);
        assert_eq!(t.total(), 5);
        assert!((t.recall() - 0.5).abs() < 1e-9);
        assert!((t.precision() - 0.5).abs() < 1e-9);
        assert!(t.line().contains("5 件"));
    }
}
