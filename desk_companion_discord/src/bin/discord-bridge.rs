//! `discord-bridge --config FILE [--echo]` / `discord-bridge --check-config FILE`。
//!
//! オーナーが Discord のボイスチャンネルにひとりでいるときだけ入り、オーナーの声を companion へ、
//! companion の声（相棒の返事）を通話へ運ぶ。誰か来たら出る。ただし `shared_channel_ids` のチャンネルでは
//! ほかの人がいても居座り、companion に `Company(true)` を伝える（呼びかけが要るようにする）。
//! チャットに「ここにいて」と書けば、オーナーが今いるチャンネルも居座るチャンネルとして覚える（`stay`。「ここは出ていいよ」で忘れる）。
//! ほかの人がいて入らない・出たときは、そのチャンネルにつき 1 回だけ、チャットにその言い方を書いて知らせる。
//! どちらでも、ほかの人の声は聞かない（解いた声もオーナーの分しか使わない）。
//! `chat_channel_id` を書けば、そのテキストチャンネルでオーナーが書いた文を companion へ渡し、相棒の返事をそこに書く
//! （通話の外でも。読むのはオーナーの書き込みだけ。記録には字数だけを出し、文は出さない）。
//! `report_dir` を書けば、task-runner が置いた作業の報告を拾い、全文を `report_channel_id` に、件名と結末だけを
//! `report_brief_channel_id` に書いて消す（記録には結末と字数だけ）。
//! 既定はオフ（enabled: false）。記録は標準エラーに、入った・出た・つながったなどの出来事だけ（声・トークンは出さない）。
//! `--echo` は companion につながず、話した声を話し終えたあとに返す（Discord とのつながりの確かめ用）。
use desk_companion_apps::engine::{Engine, Sample};
use desk_companion_bridge::Sink;
use desk_companion_discord::activity::{self, Kind, Status};
use desk_companion_discord::echo::Echo;
use desk_companion_discord::link::{self, Link};
use desk_companion_discord::play::{Player, Reader};
use desk_companion_discord::presence::{self, Action, View};
use desk_companion_discord::stay::{self, Cmd, Learned};
use desk_companion_discord::{chat, config, report, RX_RATE, RX_TICK_SAMPLES};
use desk_companion_proto::audio_link::Frame;
use serenity::all::{
    ActivityType, ChannelId, Context, CreateAllowedMentions, CreateMessage, EventHandler, GatewayIntents, Guild, GuildId, Http, Message,
    OnlineStatus, Presence, Ready, UserId, VoiceState,
};
use serenity::async_trait;
use songbird::driver::{Channels, DecodeConfig, DecodeMode, SampleRate};
use songbird::events::{CoreEvent, Event, EventContext, EventHandler as VoiceEventHandler, TrackEvent};
use songbird::input::RawAdapter;
use songbird::{Call, SerenityInit};
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Instant;
use tokio::sync::mpsc::UnboundedSender;

fn usage() -> ! {
    eprintln!("使い方: discord-bridge --config FILE [--echo（companion なしで、話した声を返す）]");
    eprintln!("        discord-bridge --check-config FILE（トークンは読まない）");
    std::process::exit(64)
}

struct St {
    cfg: config::Config,
    t0: Instant,
    link: Option<Link>,
    play: UnboundedSender<Frame>,
    owner_ssrc: Mutex<Option<u32>>,
    /// オーナーのいるチャンネルの、オーナーとこの bot のほかの人数（声の流れを推し量ってよいかに使う）
    others: AtomicUsize,
    echo: Mutex<Echo>,
    /// 今いる通話（入る・出るは 1 つずつ）
    cur: tokio::sync::Mutex<Option<(u64, Arc<tokio::sync::Mutex<Call>>)>>,
    call: Mutex<Option<Arc<tokio::sync::Mutex<Call>>>>,
    /// 最後に記録した様子（変わったときだけ書く）
    seen: Mutex<Option<(Option<u64>, usize)>>,
    n: Counts,
    /// チャットの返事を書くための口（Discord につないだあとに入る）
    http: OnceLock<Arc<Http>>,
    /// チャットの「ここにいて」で覚えたチャンネルと、その置き場
    learned: Mutex<Learned>,
    learned_file: PathBuf,
    /// ほかの人がいるので入らない・出たことを、チャットで知らせたチャンネル（このプロセスの間、1 チャンネル 1 回）
    hinted: Mutex<HashSet<u64>>,
    owner_activity: Mutex<Option<Sample>>,
}

impl St {
    /// チャットのチャンネルに書く（長ければ分ける）。メンションは効かせない（返事に @everyone などが混ざっても誰も呼ばない）
    async fn post_chat(&self, text: &str) {
        let Some(ch) = self.cfg.chat_channel_id else {
            return;
        };
        if let Some(n) = self.post(ch, text, "チャット").await {
            self.log(&format!("チャットに返事を書いた（{} 字、{n} 通）", text.chars().count()));
        }
    }

    /// テキストチャンネルに書く（長ければ分ける）。書けた通数を返す
    async fn post(&self, ch: u64, text: &str, what: &str) -> Option<usize> {
        let http = self.http.get()?;
        let parts = chat::split(text, chat::MAX_POST_CHARS);
        let n = parts.len();
        for p in parts {
            let m = CreateMessage::new().content(p).allowed_mentions(CreateAllowedMentions::new());
            if let Err(e) = ChannelId::new(ch).send_message(http, m).await {
                self.log(&format!("{what}に書けない（{e}）"));
                return None;
            }
        }
        Some(n)
    }
}

/// 通話の間の数え（5 秒ごとに記録へ。声の中身は出さない）
#[derive(Default)]
struct Counts {
    ticks: AtomicU64,
    any_voice: AtomicU64,
    owner_voice: AtomicU64,
    tracks: AtomicU64,
}

impl Counts {
    fn line(&self) -> String {
        let g = |a: &AtomicU64| a.swap(0, Ordering::Relaxed);
        format!(
            "この 5 秒: 刻み {}・誰かの声 {}・オーナーの声 {}・流し始めた声 {}",
            g(&self.ticks),
            g(&self.any_voice),
            g(&self.owner_voice),
            g(&self.tracks)
        )
    }
}

impl St {
    fn log(&self, m: &str) {
        desk_companion_bridge::log("discord-bridge", self.t0, m);
    }
}

struct Handler(Arc<St>);

fn owner_sample(p: &Presence) -> Sample {
    let status = match p.status {
        OnlineStatus::Online | OnlineStatus::DoNotDisturb => Status::Online,
        OnlineStatus::Idle => Status::Idle,
        _ => Status::Away,
    };
    let acts: Vec<(Kind, &str)> = p
        .activities
        .iter()
        .map(|a| {
            let k = match a.kind {
                ActivityType::Playing => Kind::Playing,
                ActivityType::Streaming => Kind::Streaming,
                ActivityType::Watching => Kind::Watching,
                ActivityType::Competing => Kind::Competing,
                _ => Kind::Other,
            };
            (k, a.name.as_str())
        })
        .collect();
    activity::sample(status, &acts)
}

impl St {
    fn note_presence(&self, p: &Presence) {
        if self.cfg.activity.is_none() || p.user.id.get() != self.cfg.owner_user_id {
            return;
        }
        let s = owner_sample(p);
        if let Ok(mut g) = self.owner_activity.lock() {
            *g = Some(s);
        }
    }
}

async fn activity_loop(st: Arc<St>) {
    let Some(cfg) = st.cfg.activity.clone() else {
        return;
    };
    let mut iv = tokio::time::interval(std::time::Duration::from_secs_f64(cfg.poll_s));
    let mut sink = Sink::new(cfg.socket.clone(), false);
    let mut eng = Engine::new(cfg);
    loop {
        iv.tick().await;
        let s = st
            .owner_activity
            .lock()
            .ok()
            .and_then(|g| g.clone())
            .unwrap_or(Sample { front: None, idle_s: 0.0 });
        for f in eng.tick(desk_companion_bridge::unix_now(), &s) {
            let line = desk_companion_apps::event_line(&f, desk_companion_bridge::unix_now());
            match sink.send_event(&f.event(), &line) {
                Ok(()) => st.log(&format!("プレイ中などの一言を渡した: {}", f.kind)),
                Err(e) => st.log(&format!("プレイ中などの一言を渡せなかった（捨てた）: {} {e}", f.kind)),
            }
        }
    }
}

fn view(ctx: &Context, st: &St) -> Option<View> {
    let g = ctx.cache.guild(GuildId::new(st.cfg.guild_id))?;
    let owner = UserId::new(st.cfg.owner_user_id);
    let me = ctx.cache.current_user().id;
    let oc = g.voice_states.get(&owner).and_then(|v| v.channel_id);
    let others = oc
        .map(|c| g.voice_states.values().filter(|v| v.channel_id == Some(c) && v.user_id != owner && v.user_id != me).count())
        .unwrap_or(0);
    Some(View { owner_channel: oc.map(|c| c.get()), others_in_owner_channel: others })
}

async fn reconcile(ctx: &Context, st: &Arc<St>) {
    let Some(v) = view(ctx, st) else {
        st.log("まだサーバーの様子が届いていない");
        return;
    };
    st.others.store(v.others_in_owner_channel, Ordering::SeqCst);
    {
        let now = (v.owner_channel, v.others_in_owner_channel);
        let mut seen = st.seen.lock().unwrap();
        if *seen != Some(now) {
            *seen = Some(now);
            st.log(&match now {
                (None, _) => "オーナーはボイスチャンネルにいない".to_string(),
                (Some(c), n) => format!("オーナーはボイスチャンネル {c} にいる（ほかに {n} 人）"),
            });
        }
    }
    let Some(mgr) = songbird::get(ctx).await else {
        st.log("songbird が無い（作りの誤り）");
        return;
    };
    let mut cur = st.cur.lock().await;
    let guild = GuildId::new(st.cfg.guild_id);
    let company = v.others_in_owner_channel > 0;
    let shared = stay::merged(&st.cfg.shared_channel_ids, &st.learned.lock().unwrap());
    let was_in = cur.as_ref().map(|c| c.0);
    let act = presence::decide(&v, was_in, &st.cfg.channel_ids, &shared);
    // ほかの人がいるので入らない・出たとき: そのチャンネルにつき 1 回だけ、居座らせる言い方をチャットで知らせる
    let hint = match v.owner_channel {
        Some(c) if company && !shared.contains(&c) && st.cfg.chat_channel_id.is_some() && st.hinted.lock().unwrap().insert(c) => {
            Some(if was_in == Some(c) { "ほかの人が来たので、通話から出たよ。" } else { "ほかの人がいるから、通話には入らないでおくね。" })
        }
        _ => None,
    };
    if let Some(h) = hint {
        st.post_chat(&format!("{h}このチャンネルでも、ほかの人がいるときにいていいなら、ここに「ここにいて」って書いてね。")).await;
    }
    match act {
        Action::Stay => {
            if let (Some(l), Some(_)) = (&st.link, cur.as_ref()) {
                l.set_company(company);
            }
        }
        Action::Leave => {
            let _ = mgr.remove(guild).await;
            *cur = None;
            *st.call.lock().unwrap() = None;
            let _ = st.play.send(Frame::Stop);
            if let Some(l) = &st.link {
                l.set_joined(false);
            }
            st.log(if v.others_in_owner_channel > 0 { "ほかの人が来たので通話から出た" } else { "通話から出た" });
        }
        Action::Join(ch) => {
            if cur.is_some() {
                // 別のチャンネルへ移るときは、前の通話を消してから（同じ Call に見張りが重ならないため）
                let _ = mgr.remove(guild).await;
                *cur = None;
            }
            st.log(&format!("通話に入る（チャンネル {ch}）"));
            // 見張りは通話に入る前に付ける。入ってすぐ届く「この声の流れはこの人」の知らせを取りこぼさないため
            let call = mgr.get_or_insert(guild);
            let stage = {
                let mut c = call.lock().await;
                for ev in [CoreEvent::VoiceTick, CoreEvent::SpeakingStateUpdate, CoreEvent::DriverDisconnect] {
                    c.add_global_event(Event::Core(ev), Voice(st.clone()));
                }
                *st.owner_ssrc.lock().unwrap() = None;
                c.join(ChannelId::new(ch)).await
            };
            let joined = match stage {
                Ok(j) => j.await,
                Err(e) => Err(e),
            };
            match joined {
                Ok(()) => {
                    *st.call.lock().unwrap() = Some(call.clone());
                    *cur = Some((ch, call));
                    if let Some(l) = &st.link {
                        l.set_joined(true);
                        l.set_company(company);
                    }
                    st.log(if company { "通話に入った（ほかの人もいる。居座るチャンネルなので、呼びかけが要る）" } else { "通話に入った" });
                }
                Err(e) => {
                    let _ = mgr.remove(guild).await;
                    st.log(&format!("通話に入れない（{e}）"));
                }
            }
        }
    }
}

#[async_trait]
impl EventHandler for Handler {
    async fn ready(&self, ctx: Context, r: Ready) {
        self.0.log("Discord につないだ");
        if r.guilds.iter().any(|g| g.id.get() == self.0.cfg.guild_id) {
            self.0.log("サーバーの様子を待つ");
        } else {
            self.0.log(&format!(
                "bot が guild_id のサーバーに入っていない（入っているサーバー {} 個）。招待と guild_id を確かめる",
                r.guilds.len()
            ));
        }
        reconcile(&ctx, &self.0).await;
    }
    async fn guild_create(&self, ctx: Context, g: Guild, _new: Option<bool>) {
        if g.id.get() == self.0.cfg.guild_id {
            self.0.log(&format!("サーバーの様子を受け取った（ボイスチャンネルにいる人 {}）", g.voice_states.len()));
            if let Some(p) = g.presences.get(&UserId::new(self.0.cfg.owner_user_id)) {
                self.0.note_presence(p);
            }
            reconcile(&ctx, &self.0).await;
        }
    }
    async fn message(&self, ctx: Context, m: Message) {
        let st = &self.0;
        if !chat::accept(st.cfg.chat_channel_id, m.channel_id.get(), m.author.id.get(), st.cfg.owner_user_id, m.author.bot) {
            return;
        }
        let text = m.content.trim();
        if text.is_empty() {
            st.log("チャットの書き込みに文が無い（Message Content Intent が切れていると空で届く）");
            return;
        }
        if let Some(cmd) = stay::parse(text) {
            stay_cmd(&ctx, st, cmd).await;
            return;
        }
        let n = text.chars().count();
        match &st.link {
            Some(l) if l.send_chat(text) => {
                st.log(&format!("チャットの文を companion へ渡した（{n} 字）"));
                let _ = m.channel_id.broadcast_typing(&ctx.http).await;
            }
            Some(_) => {
                st.log("チャットの文を渡せない（companion につながっていない）");
                st.post_chat("（いま相棒につながっていないので、あとでもう一度書いてね）").await;
            }
            None => st.post_chat(text).await, // --echo: そのまま返す
        }
    }
    async fn presence_update(&self, _ctx: Context, p: Presence) {
        if p.guild_id.map(|g| g.get()) == Some(self.0.cfg.guild_id) {
            self.0.note_presence(&p);
        }
    }
    async fn voice_state_update(&self, ctx: Context, _old: Option<VoiceState>, new: VoiceState) {
        if new.guild_id.map(|g| g.get()) == Some(self.0.cfg.guild_id) {
            reconcile(&ctx, &self.0).await;
        }
    }
}

/// チャットの「ここにいて」「ここは出ていいよ」。オーナーが今いるボイスチャンネルを覚える・忘れる。返事はチャットに書く
async fn stay_cmd(ctx: &Context, st: &Arc<St>, cmd: Cmd) {
    let Some(ch) = view(ctx, st).and_then(|v| v.owner_channel) else {
        st.log("チャットの「ここにいて」などを受けたが、オーナーはボイスチャンネルにいない");
        st.post_chat("ボイスチャンネルに入ってから書いてね。いるチャンネルを覚えるから。").await;
        return;
    };
    let in_cfg = st.cfg.shared_channel_ids.contains(&ch);
    let (changed, reply) = {
        let mut l = st.learned.lock().unwrap();
        match cmd {
            Cmd::Stay if in_cfg || l.ids.contains(&ch) => (false, "ここはもう、ほかの人がいてもいるチャンネルだよ。".to_string()),
            Cmd::Stay => {
                l.add(ch);
                (true, format!("わかった、<#{ch}> ではほかの人がいてもいるね。そのあいだは「ルナ」って呼んでから話しかけてね。やめるときは「ここは出ていいよ」。"))
            }
            Cmd::Go if l.remove(ch) => (true, format!("わかった、<#{ch}> では、ほかの人が来たら出るね。")),
            Cmd::Go if in_cfg => (false, "ここは設定（shared_channel_ids）で決めてあるから、外すときは設定から消してね。".to_string()),
            Cmd::Go => (false, "ここはもともと、ほかの人が来たら出るチャンネルだよ。".to_string()),
        }
    };
    if changed {
        let saved = st.learned.lock().unwrap().save(&st.learned_file);
        st.log(&match (cmd, saved) {
            (Cmd::Stay, Ok(())) => format!("チャットで、居座るチャンネルに {ch} を足した"),
            (Cmd::Go, Ok(())) => format!("チャットで、居座るチャンネルから {ch} を外した"),
            (_, Err(e)) => format!("居座るチャンネルを書けない（{}。立て直すまでは覚えている）", e.kind()),
        });
        if cmd == Cmd::Stay {
            st.hinted.lock().unwrap().remove(&ch);
        }
    }
    st.post_chat(&reply).await;
    if changed {
        reconcile(ctx, st).await;
    }
}

struct Voice(Arc<St>);

#[async_trait]
impl VoiceEventHandler for Voice {
    async fn act(&self, ctx: &EventContext<'_>) -> Option<Event> {
        let st = &self.0;
        match ctx {
            EventContext::SpeakingStateUpdate(sp) => {
                let owner = sp.user_id.map(|u| u.0) == Some(st.cfg.owner_user_id);
                if owner {
                    let mut o = st.owner_ssrc.lock().unwrap();
                    if *o != Some(sp.ssrc) {
                        st.log("オーナーの声の流れが分かった");
                    }
                    *o = Some(sp.ssrc);
                } else if sp.user_id.is_none() {
                    st.log("話し手の分からない声の流れの知らせ（オーナーと結べない）");
                }
            }
            EventContext::VoiceTick(t) => {
                let n = st.n.ticks.fetch_add(1, Ordering::Relaxed) + 1;
                if !t.speaking.is_empty() {
                    st.n.any_voice.fetch_add(1, Ordering::Relaxed);
                }
                let (ssrc, guessed) = {
                    let mut o = st.owner_ssrc.lock().unwrap();
                    let mut guessed = false;
                    if o.is_none() && st.others.load(Ordering::SeqCst) == 0 {
                        // 予備の手: オーナーと 2 人きりなら、声の流れが 1 つだけならそれがオーナー。
                        // ほかの人がいる（居座るチャンネル）ときは、取り違えるので使わない
                        let mut all: Vec<u32> = t.speaking.keys().chain(t.silent.iter()).copied().collect();
                        all.sort_unstable();
                        all.dedup();
                        if let [only] = all[..] {
                            *o = Some(only);
                            guessed = true;
                        }
                    }
                    (*o, guessed)
                };
                if guessed {
                    st.log("声の流れが 1 つだけなので、オーナーの声とみなした");
                }
                let voice = ssrc.and_then(|s| t.speaking.get(&s)).and_then(|d| d.decoded_voice.as_deref());
                if voice.is_some() {
                    st.n.owner_voice.fetch_add(1, Ordering::Relaxed);
                }
                if n % 250 == 0 {
                    st.log(&st.n.line());
                }
                match &st.link {
                    Some(l) => l.send_audio(RX_RATE, voice.map(<[i16]>::to_vec).unwrap_or_else(|| vec![0; RX_TICK_SAMPLES])),
                    None => {
                        if let Some(buf) = st.echo.lock().unwrap().tick(voice) {
                            let _ = st.play.send(Frame::Audio { rate: RX_RATE, samples: buf });
                            let _ = st.play.send(Frame::End);
                        }
                    }
                }
            }
            EventContext::DriverDisconnect(_) => st.log("通話の音の道が切れた"),
            EventContext::Track(ts) => {
                for (state, _) in ts.iter() {
                    st.log(&format!("声を流せなかった（{:?}）", state.playing));
                }
            }
            _ => {}
        }
        None
    }
}

/// companion（または `--echo`）からの声を、今の通話で鳴らす。
async fn playback(st: Arc<St>, mut rx: tokio::sync::mpsc::UnboundedReceiver<Frame>) {
    let mut p = Player::default();
    while let Some(f) = rx.recv().await {
        match f {
            Frame::Audio { rate, samples } => {
                if let Some((u, rate)) = p.audio(rate, &samples) {
                    let call = st.call.lock().unwrap().clone();
                    match call {
                        Some(c) => {
                            let h = c.lock().await.play_input(RawAdapter::new(Reader::new(u, rate), rate, 1).into());
                            let _ = h.add_event(Event::Track(TrackEvent::Error), Voice(st.clone()));
                            st.n.tracks.fetch_add(1, Ordering::Relaxed);
                            st.log(&format!("声を流し始めた（{rate} Hz）"));
                        }
                        None => p.stop(),
                    }
                }
            }
            Frame::End => p.end(),
            Frame::Stop | Frame::Leave => p.stop(),
            Frame::ChatOut(t) => st.post_chat(&t).await,
            _ => {}
        }
    }
}

/// task-runner の報告を拾って書き、消す（書けなくても消す。同じ報告を何度も書かないため。声の inbox には残っている）
async fn reports(st: Arc<St>) {
    let Some(dir) = st.cfg.report_dir.clone() else {
        return;
    };
    let dir = std::path::PathBuf::from(dir);
    let mut tick = tokio::time::interval(std::time::Duration::from_secs(REPORT_POLL_S));
    loop {
        tick.tick().await;
        if st.http.get().is_none() {
            continue;
        }
        for p in report::pending(&dir) {
            let r = report::read(&p);
            let _ = std::fs::remove_file(&p);
            let Some(r) = r else {
                st.log("作業の報告が読めないので捨てた");
                continue;
            };
            let mut wrote = Vec::new();
            if let Some(ch) = st.cfg.report_channel_id {
                if st.post(ch, &report::full(&r), "作業の報告（全文）").await.is_some() {
                    wrote.push("全文");
                }
            }
            if let Some(ch) = st.cfg.report_brief_channel_id.filter(|_| !r.private) {
                if st.post(ch, &report::brief(&r), "作業の報告（件名だけ）").await.is_some() {
                    wrote.push("件名だけ");
                }
            }
            st.log(&format!(
                "作業の報告を書いた（{}・本文 {} 字・{}）",
                r.status,
                r.body.chars().count(),
                if wrote.is_empty() { "どこにも書けなかった".to_string() } else { wrote.join("と") }
            ));
        }
    }
}

/// 報告の置き場を見る間隔（秒）
const REPORT_POLL_S: u64 = 3;

#[tokio::main]
async fn main() {
    let a: Vec<String> = std::env::args().collect();
    let (mut path, mut check, mut echo) = (None, false, false);
    let mut i = 1;
    while i < a.len() {
        match a[i].as_str() {
            "--config" | "--check-config" => {
                check = a[i] == "--check-config";
                path = a.get(i + 1).cloned();
                i += 1;
            }
            "--echo" => echo = true,
            _ => usage(),
        }
        i += 1;
    }
    let Some(path) = path else { usage() };
    let t0 = Instant::now();
    let log = |m: &str| desk_companion_bridge::log("discord-bridge", t0, m);
    let src = std::fs::read_to_string(&path).unwrap_or_else(|e| {
        log(&format!("設定が読めない（{}）", e.kind()));
        std::process::exit(2)
    });
    let cfg = config::parse(&src).unwrap_or_else(|e| {
        log(&format!("設定の誤り: {e}"));
        std::process::exit(2)
    });
    if check {
        for l in config::describe(&cfg) {
            println!("{l}");
        }
        return;
    }
    if !cfg.enabled {
        log("enabled が false なので何もしない");
        return;
    }
    let token = config::read_token(&cfg.token_file).unwrap_or_else(|e| {
        log(&e);
        std::process::exit(2)
    });

    let learned_file = stay::file_for(std::path::Path::new(&path));
    let learned = Learned::load(&learned_file);
    if !learned.ids.is_empty() {
        log(&format!("チャットで覚えた居座るチャンネル: {:?}（{}）", learned.ids, learned_file.display()));
    }
    let (play_tx, play_rx) = tokio::sync::mpsc::unbounded_channel();
    let lk = (!echo).then(|| {
        let tx = play_tx.clone();
        link::spawn(
            cfg.socket.clone(),
            Arc::new(move |f| {
                let _ = tx.send(f);
            }),
            Arc::new(move |m: &str| desk_companion_bridge::log("discord-bridge", t0, m)),
        )
    });
    if echo {
        log("--echo: companion にはつながない。話した声を、話し終えたあとに返す");
    }
    let st = Arc::new(St {
        cfg,
        t0,
        link: lk,
        play: play_tx,
        owner_ssrc: Mutex::new(None),
        others: AtomicUsize::new(0),
        echo: Mutex::new(Echo::default()),
        cur: tokio::sync::Mutex::new(None),
        call: Mutex::new(None),
        seen: Mutex::new(None),
        n: Counts::default(),
        http: OnceLock::new(),
        learned: Mutex::new(learned),
        learned_file,
        hinted: Mutex::new(HashSet::new()),
        owner_activity: Mutex::new(None),
    });
    tokio::spawn(playback(st.clone(), play_rx));

    let sb = songbird::Config::default().decode_mode(DecodeMode::Decode(DecodeConfig::new(Channels::Mono, SampleRate::Hz16000)));
    let mut intents = GatewayIntents::GUILDS | GatewayIntents::GUILD_VOICE_STATES;
    if st.cfg.chat_channel_id.is_some() {
        // MESSAGE_CONTENT は特権の Intent。Developer Portal の Bot の頁で入れていないと、つなぐときに断られる
        intents |= GatewayIntents::GUILD_MESSAGES | GatewayIntents::MESSAGE_CONTENT;
    }
    if st.cfg.activity.is_some() {
        intents |= GatewayIntents::GUILD_PRESENCES;
        st.log("オーナーのプレイ中・視聴中を見る（名前だけ。Presence Intent が要る）");
    }
    let mut client = match serenity::Client::builder(&token, intents)
        .event_handler(Handler(st.clone()))
        .register_songbird_from_config(sb)
        .await
    {
        Ok(c) => c,
        Err(e) => {
            log(&format!("Discord の準備ができない（{e}）"));
            std::process::exit(1)
        }
    };
    drop(token);
    let _ = st.http.set(client.http.clone());
    tokio::spawn(reports(st.clone()));
    tokio::spawn(activity_loop(st.clone()));
    let shards = client.shard_manager.clone();
    let st2 = st.clone();
    tokio::spawn(async move {
        let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()).expect("SIGTERM");
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            _ = term.recv() => {}
        }
        if let Some((_, c)) = st2.cur.lock().await.take() {
            let _ = c.lock().await.leave().await;
        }
        st2.log("止める");
        shards.shutdown_all().await;
    });
    if let Err(e) = client.start().await {
        if st.cfg.chat_channel_id.is_some() && e.to_string().to_lowercase().contains("intent") {
            log("Discord に断られた: Developer Portal の Bot の頁で Message Content Intent を入れる（chat_channel_id を使うときに要る）");
        }
        if st.cfg.activity.is_some() && e.to_string().to_lowercase().contains("intent") {
            log("Discord に断られた: Developer Portal の Bot の頁で Presence Intent を入れる（activity を使うときに要る）");
        }
        log(&format!("Discord から切れた（{e}）"));
        std::process::exit(1)
    }
}
