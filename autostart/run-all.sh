#!/bin/zsh
# desk-companion の常駐（companion・ha-bridge・cal-bridge・mail-bridge・ticker-bridge・task-runner・task-cal）をまとめて立ち上げ、落ちたら立て直す。HA 本体は Docker が立ち上げる。
# ログインのときに launchd（~/Library/LaunchAgents/local.desk-companion.plist）から動く。手で動かしてもよい。
# 止めるときは: ./autostart/run-all.sh stop （r110。動いている run-all.sh に TERM を送り、companion と bridge が止まるまで待つ）
#   launchd に登録したときは launchctl bootout gui/$(id -u)/local.desk-companion でも同じく止まる（TERM を受けて止める）
# リポジトリの autostart/run-all.sh が元。$T/autostart/run-all.sh へ写して使う（中身に秘密は入れない）
set -u
T=$HOME/desk-companion
# テスト専用（autostart/test-run-all.sh だけが使う）。DC_RUNALL_TEST=1 のときだけ $T を DC_RUNALL_TEST_T に向け、
#   DC_COMPANION_CMD を companion（open -W）の代わりに動かす。DC_RUNALL_SOURCE_ONLY=1 なら関数を決めるだけで戻る。常駐では付けない
DC_RUNALL_TEST=${DC_RUNALL_TEST:-0}
[[ $DC_RUNALL_TEST == 1 ]] && T=${DC_RUNALL_TEST_T:?DC_RUNALL_TEST_T が要る}
P=$T/repo
LOG=$T/logs/autostart.log
mkdir -p $T/logs
say_log() { print -r -- "$(date '+%m-%d %H:%M:%S') $*" >> $LOG; }
export DC_TRIAL=$T
# テストでは PATH の先の偽の osascript を使うので、PATH を決め直さない
[[ $DC_RUNALL_TEST == 1 ]] || export PATH=/usr/bin:/bin:/usr/sbin:/sbin:/opt/homebrew/bin:/usr/local/bin:$HOME/.docker/bin
EXE=$T/mic-app/DeskCompanion.app/Contents/MacOS/companion
PIDF=$T/autostart/run-all.pid
# r139: わざと止めるときの印（stop・TERM・INT で書く。始めるときに消す）。companion は open -W で動かすので、終わり方
#   （終了コード）からは思いがけない終わりか分からない。この印が無いまま終わったら「思いがけない終わり」とみなす
STOPF=$T/autostart/stopping
KEEP_PIDS=()
# 2026-11-21: Discord で 1 対 1 で話す（docs/discord-bridge.md）。設定 $T/config/discord-bridge.json が enabled: true のときだけ、
#   companion に --discord-audio を付け、discord-bridge（$T/discord-target、本体のワークスペースの外で作る）を立てる
DBIN=$T/discord-target/release/discord-bridge
DCFG=$T/config/discord-bridge.json
DSOCK=/tmp/desk-companion-discord.sock
DISCORD=0
[[ -x $DBIN && -f $DCFG ]] && $DBIN --check-config $DCFG 2>/dev/null | grep -q 'enabled: true' && DISCORD=1
DARGS=()
(( DISCORD )) && DARGS=(--discord-audio $DSOCK)
# task-cal（作業の状態を Google カレンダーへ）は、設定があって enabled で鍵も読めるときだけ立てる
TCCFG=$T/config/task-cal.json
TASKCAL=0
[[ -x $T/app-target/release/task-cal && -f $TCCFG ]] && $T/app-target/release/task-cal --check-config $TCCFG 2>/dev/null | grep -q '^enabled=true' && TASKCAL=1
# 2026-11-22: ble-meter（SwitchBot の CO2 センサーを Mac の Bluetooth で読んで HA に書く。docs/ble-meter.md）は、設定が enabled のときだけ立てる。
#   Bluetooth の許可をアプリが持つように .app（mic-app/BleMeter.app、scripts/ble-meter-app.sh）を open -W で動かす
BLEAPP=$T/mic-app/BleMeter.app
BLEEXE=$BLEAPP/Contents/MacOS/ble-meter
BLECFG=$T/config/ble-meter.json
BLEMETER=0
[[ -x $BLEEXE && -f $BLECFG ]] && $BLEEXE --check-config $BLECFG 2>/dev/null | grep -q '^enabled=true' && BLEMETER=1
# オンデマンド部屋カメラ（RoomCam.app）。普段はカメラを閉じて待機し、視覚依頼時だけ 1 枚撮影
CAMAPP=$T/mic-app/RoomCam.app
CAMEXE=$CAMAPP/Contents/MacOS/room-cam
CAMSOCK=/tmp/desk-companion-cam.sock
ROOMCAM=0
[[ -x $CAMEXE ]] && ROOMCAM=1
CAMARGS=()
(( ROOMCAM )) && CAMARGS=(--room-cam $CAMSOCK --room-watch)

# 2026-11-12: オーナーの話「最初からオンでいいかも」（08:36）・08:41 の了承で、r117 --ext-night-mail-hold（夜のメールを朝に）・r118 --listen-long-ms 45000（長い話しかけ）・
#   r58 --memory-recall・r59 --memory-forget-voice・r53 --mouth-voice-level を足した（r115 の温めと r116 の区切りは既定でオン）
# 2026-11-12: r110 --ask-mailcal（予定・メールを聞かれたら、今日の予定と今日届いたメールの知らせの数を返事の頼みに添える）
# 2026-11-11: r109 --grokbot-digest（$T/grokbot-inbox/ の Grok Bot のまとめ: 重要は朝の一言、残りはラジオ）と r55 --radio-briefing（既定 08:00）
# 2026-11-11: --upper 0.4（顔〜胸の 0.3 から、腰の上まで映す。オーナーの話「枠広げたい」）
# 2026-11-15: r155 --evening-recap --evening-recap-at 21:30（夜のふりかえり）・r156 --sleepy-hours 00:30-05:00（深夜の眠そうな顔）。オーナーの話「5つともマージして反映して」
# 2026-11-15: r150 --background-dir $P/assets/backgrounds（朝・昼・夜 × 部屋の明るさで背景の絵を切り替える。オーナーの話「マージして反映しましょうか」）
# 2026-11-14: --size 800x1000（窓を大きくしたので描く大きさも上げる。既定 400x500 を引き伸ばすとぼやける。1200x1500 は CPU 6 コアほど使ったので下げた。オーナーの話）
# 2026-11-15: r18 --inbox $T/inbox（作業結果の知らせ）・r141 --gap-stretch（文の間を少し延ばす。比率は既定 0.9）。オーナーの話「オフのやつオンにしてもらっていい？」
# 2026-11-15: --ext-quiet を 22:00-07:00 から 23:00-07:00 に（夜の自分から話す知らせの開始を 23 時以降に）。オーナーの話「夜の読み上げの時間を11時以降にずらして」
# 2026-11-15: r158 --task-ask --task-queue $T/task-queue と task-runner（声や打った文で Claude / Gemini に短い作業を頼む。聞き返しのあと札を置き、結果は inbox。既定はオフだったのを、オーナーの話「マージして入れてみてもらえる？」でオン）。設定は $T/config/task-runner.json（timeout_s 0 = 時間の上限なし。止めるときは「さっきの依頼やめて」）
# 2026-11-15: r159 --script-read（iPad の /stories 頁で選んだ台本をその場で読む）。合言葉なし（--web-view-token off）を外し、既定の $T/web-view-token（0600）を使う。オーナーの話「切り替えまでお願いしていい？」。iPad のブックマークは $T/web-view-url.txt の 2 行目に差し替える。iPad で聞くなら今までどおり頁の「音を iPad で鳴らす」。
# 2026-11-28: --heard-doubt（短い一言・小さく短い声・擬音・切れ端のつなぎ・数字で深読みしない。崩れた文は一言聞き返す）。オーナーの話「マージと常駐入れるのは承認します」
# 2026-12-03: --no-split-comma --tail-clean wave --tail-retry（普段の会話で Irodori の末尾に残る言葉にならない音対策）
live() {
  if [[ $DC_RUNALL_TEST == 1 && -n "${DC_COMPANION_CMD:-}" ]]; then eval "$DC_COMPANION_CMD"; return; fi   # テスト専用
  local SYS; SYS="$(cat $P/prompts/system-v6.txt)"
  $P/scripts/app-run.sh live --early-end --early-reply --filler --barge-in --barge-backchannel \
    --delegate-search $P/scripts/web-search.sh --weather $P/scripts/weather-jma.sh \
    --llm-system "$SYS" --llm-examples marked --llm-examples-file $P/prompts/examples-v6.jsonl --llm-lora 0:0.3 --llm-lora-when down --haas-keywords ルナ --wake-log-text --hold-fragments --heard-doubt --wake-tail --llm-history 40 --llm-slot 0 --llm-ext-slot 1 --llm-keep-warm 240 --morning-agenda $T/cal/agenda-today.txt --memory-dir $T/mem --memory-daily --memory-rollup --memory-dream $T/obsidian/CompanionNotes --log-text --window-resizable --window-follow-extra --size 800x1000 --background-dir $P/assets/backgrounds --upper 0.4 --web-view 0.0.0.0:8765 --web-view-story-audio \
    --ext-events /tmp/desk-companion-ext.sock --ext-quiet 23:00-07:00 --ext-log $T/logs/ext-$(date +%m%d).log \
    --radio-briefing --grokbot-digest \
    --ext-night-mail-hold --listen-long-ms 45000 --memory-recall --memory-forget-voice --memory-reflect --memory-impression --memory-notes $T/obsidian/CompanionNotes/調べもの --mouth-voice-level \
    --evening-recap --evening-recap-at 21:30 --sleepy-hours 00:30-05:00 \
    --inbox $T/inbox --gap-stretch --task-ask --task-queue $T/task-queue --script-read \
    --no-split-comma --tail-clean wave --tail-retry \
    --medicine --medicine-report-dir $T/task-report \
    --tone normal --tone-state $T/tone.txt \
    --music \
    "${DARGS[@]}" "${CAMARGS[@]}"
}

bridge() {
  $T/app-target/release/ha-bridge --config $T/ha/ha-bridge.json >> $T/logs/ha-bridge-$(date +%m%d).log 2>&1
}
# 2026-11-09（r103）: カレンダー。今日の予定を cal/agenda-today.txt に書く。予定の前の一言は設定（pre_event）でオン（10分前、予定名は入れない）
cal() {
  $T/app-target/release/cal-bridge --config $T/config/cal.json >> $T/logs/cal-bridge-$(date +%m%d).log 2>&1
}
# 2026-11-11: メール。登録した送り主などの新着を一言知らせる（読み取りだけ。python の imaplib。夜は本体の --ext-quiet で話さない）
mail() {
  $T/app-target/release/mail-bridge --config $T/config/mail.json >> $T/logs/mail-bridge-$(date +%m%d).log 2>&1
}
# 2026-11-15: r154 株の値動き（Tech Ticker のスナップショットを読む。docs/ticker-bridge-r154.md。オーナーの話「5つともマージして反映して」）
ticker() {
  $T/app-target/release/ticker-bridge --config $T/config/ticker.json >> $T/logs/ticker-bridge-$(date +%m%d).log 2>&1
}
# 2026-11-15: r158 作業の頼み（札を拾って claude -p / agy -p --sandbox を動かし、結果を inbox に置く。本体の --task-ask と対）
task() {
  $T/app-target/release/task-runner --config $T/config/task-runner.json >> $T/logs/task-runner-$(date +%m%d).log 2>&1
}
# 作業の状態を Google カレンダーの予定にする（札の置き場を読むだけ。docs/task-cal.md）
blemeter() {
  open -W -n $BLEAPP --stdout $T/logs/ble-meter-$(date +%m%d).log --stderr $T/logs/ble-meter-$(date +%m%d).log --args --config $BLECFG
}
roomcam() {
  open -W -n $CAMAPP --stdout $T/logs/room-cam-$(date +%m%d).log --stderr $T/logs/room-cam-$(date +%m%d).log --args --sock $CAMSOCK
}
taskcal() {
  $T/app-target/release/task-cal --config $TCCFG >> $T/logs/task-cal-$(date +%m%d).log 2>&1
}
# 2026-11-21: Discord の橋（声だけ。記録は出来事だけで、声もトークンも出さない）
discord() {
  $DBIN --config $DCFG >> $T/logs/discord-bridge-$(date +%m%d).log 2>&1
}
# r139: 思いがけず終わったら、待ってから立て直す。待ちは DC_RESTART_DELAYS（既定「5 15 60」秒。使い切ったら最後の値を繰り返す）の
#   順に伸ばし、DC_RESTART_STABLE_SECS（既定 600 秒）より長く動いてから終わったら初めの待ちに戻す。
#   DC_RESTART_WINDOW_SECS（既定 3600 秒）のうちに立て直すのが DC_RESTART_MAX_PER_HOUR（既定 6 回）に届いていたら、立て直さずにやめて知らせる。
#   （r110 までは「30 秒あけて立て直す。1 分もたずに落ちるのが 5 回続いたらあきらめる」）
# わざと止めたとき（$STOPF がある、または TERM・INT を受けた）は立て直さず、知らせない。
# r172: companion は、画面のセッション（GUI）が無いときの終わりを上限に数えず、GUI が戻るまで待ってから立て直す（gui_wait）。
#   輪は名前ごとに 1 つ（keep_claim）。輪の無い中身がもう動いていれば、二重に立てずに終わるまで見守ってから引き継ぐ
# r110: 中身は裏で動かして wait で待つ（前に動かすと、TERM を受けても中身が終わるまで止まらない）。
# TERM・INT を受けたら中身に TERM を送って、立て直さずに終わる
label_of() {
  case $1 in live) print companion;; bridge) print ha-bridge;; cal) print cal-bridge;; mail) print mail-bridge;; ticker) print ticker-bridge;; task) print task-runner;; taskcal) print task-cal;; blemeter) print ble-meter;; roomcam) print room-cam;; discord) print discord-bridge;; *) print -r -- $1;; esac
}
# 知らせ。文は決めた言葉と名前・回数だけ（ログの中身・秘密は入れない）。待たない（裏で動かして放す）
#   DC_CRASH_NOTIFY=0 で macOS の通知を出さない（既定は出す）。DC_CRASH_HOOK にコマンドがあれば
#   zsh -c で「$1=理由（restart・giveup） $2=名前 $3=回数」と環境変数 DC_CRASH_REASON・DC_CRASH_NAME・DC_CRASH_COUNT で動かす
crash_notify() {
  local reason=$1 label=$2 count=$3 msg
  if [[ $reason == giveup ]]; then
    msg="${label} が 1 時間に ${count} 回落ちたので、立て直すのをやめました"
  else
    msg="${label} が落ちたので立て直しました（1 時間で ${count} 回目）"
  fi
  if [[ "${DC_CRASH_NOTIFY:-1}" != 0 ]]; then
    osascript -e 'on run argv' -e 'display notification (item 1 of argv) with title "desk-companion"' -e 'end run' "$msg" >/dev/null 2>&1 </dev/null &!
  fi
  if [[ -n "${DC_CRASH_HOOK:-}" ]]; then
    DC_CRASH_REASON=$reason DC_CRASH_NAME=$label DC_CRASH_COUNT=$count \
      zsh -c "$DC_CRASH_HOOK" dc-crash-hook "$reason" "$label" "$count" >/dev/null 2>&1 </dev/null &!
  fi
  return 0
}
# r172: 名前ごとの中身のプロセス（pgrep -f の頭）。「もう動いている」の見分けと、見守り（下の keep）に使う
pattern_of() {
  case $1 in live) print -r -- "^$EXE";; bridge) print -r -- "^$T/app-target/release/ha-bridge";; cal) print -r -- "^$T/app-target/release/cal-bridge";;
    mail) print -r -- "^$T/app-target/release/mail-bridge";; ticker) print -r -- "^$T/app-target/release/ticker-bridge";;
    task) print -r -- "^$T/app-target/release/task-runner";; taskcal) print -r -- "^$T/app-target/release/task-cal";; blemeter) print -r -- "^$BLEEXE";; roomcam) print -r -- "^$CAMEXE";; discord) print -r -- "^$DBIN";; esac
}
# r172: 立て直しの輪（keep）は名前ごとに 1 つだけ。$T/autostart/keep-<名前>.lock（mkdir で取る）に自分の pid を置く。
#   前の run-all.sh が残っていても、生きている輪がある名前は二重に立てない（2026-11-20 08:21、ha-bridge だけ残っていた件）
zmodload zsh/system 2>/dev/null
keep_pid_alive() {
  [[ -n "${1:-}" ]] && kill -0 $1 2>/dev/null || return 1
  [[ "$(ps -o command= -p $1 2>/dev/null)" == *run-all* ]]   # pid が別のものに使い回されていないか
}
keep_claim() {
  local d=$T/autostart/keep-$1.lock old i
  for i in 1 2 3; do
    if mkdir $d 2>/dev/null; then print -r -- $sysparams[pid] > $d/pid; return 0; fi
    old=$(cat $d/pid 2>/dev/null)
    [[ -z $old ]] && { sleep 0.3; old=$(cat $d/pid 2>/dev/null); }   # 取ったばかりで pid をまだ書いていない
    keep_pid_alive $old && return 1
    rm -rf $d   # 持ち主が居ない（KILL されたなど）
  done
  return 1
}
keep_release() {
  local d=$T/autostart/keep-$1.lock
  [[ "$(cat $d/pid 2>/dev/null)" == "$sysparams[pid]" ]] && rm -rf $d
  return 0
}
# r172: 生きている輪（ほかの run-all.sh のものも）に TERM を送る（run-all.sh stop・stop_all から）
stop_keeps() {
  local f p
  for f in $T/autostart/keep-*.lock/pid(N); do
    p=$(cat $f 2>/dev/null)
    [[ "$p" == "$sysparams[pid]" ]] && continue
    keep_pid_alive $p && kill -TERM $p 2>/dev/null
  done
  return 0
}
# r172: 画面のセッション（GUI）があるか。WindowServer が動いていて、画面（/dev/console）の持ち主が自分のとき。
#   2026-11-20 05:44 に WindowServer・loginwindow が落ちたあと、open -W がすぐ rc=1 で終わり（画面の分は 0 バイト）、
#   1 時間 6 回の上限に 4 分で届いて本体を立て直すのをやめた。GUI が無い間の失敗は上限に数えず、戻るまで待つ
gui_ready() {
  if [[ $DC_RUNALL_TEST == 1 ]]; then [[ -n "${DC_GUI_CHECK:-}" ]] || return 0; eval "$DC_GUI_CHECK"; return; fi   # テスト専用
  LC_ALL=C pgrep -x WindowServer >/dev/null || return 1
  [[ "$(stat -f %Su /dev/console 2>/dev/null)" == "$(id -un)" ]]
}
# GUI が戻るまで DC_GUI_POLL_SECS（既定 10 秒）ごとに見て待つ。戻ったら DC_GUI_SETTLE_SECS（既定 30 秒）おく（ログインの落ち着き待ち）。
#   止める印が出たら 1 で戻る。ログは状態と時刻と秒数だけ
#   lost=1（GUI が無いときに終わった直後）なら、すぐ GUI があると見えても必ず settle おく（見分けが揺れても速く回し続けない）
gui_wait() {
  local name=$1 lost=${2:-0} poll=${DC_GUI_POLL_SECS:-10} settle=${DC_GUI_SETTLE_SECS:-30} w0
  gui_ready && (( ! lost )) && return 0
  w0=$(date +%s)
  if ! gui_ready; then
    say_log "$name: 画面のセッションが無い。戻るまで ${poll} 秒ごとに見て待つ（上限に数えない）"
    while ! gui_ready; do
      [[ -e $STOPF ]] && return 1
      sleep $poll & child=$!; wait $child; child=0
    done
  fi
  [[ -e $STOPF ]] && return 1
  say_log "$name: 画面のセッションが戻った（$(( $(date +%s) - w0 )) 秒待った）。${settle} 秒おいて立ち上げる"
  sleep $settle & child=$!; wait $child; child=0
  [[ -e $STOPF ]] && return 1
  return 0
}
keep() {
  local name=$1 label t0 t1 rc child=0 step=1 d now pat adopt=0 gui_lost=0
  local -a delays recent kept
  delays=(${=${DC_RESTART_DELAYS:-5 15 60}})
  (( ${#delays} > 0 )) || delays=(5 15 60)
  local stable=${DC_RESTART_STABLE_SECS:-600} cap=${DC_RESTART_MAX_PER_HOUR:-6} win=${DC_RESTART_WINDOW_SECS:-3600}
  local apoll=${DC_ADOPT_POLL_SECS:-30}
  label=$(label_of $name)
  recent=()
  if ! keep_claim $name; then
    say_log "$name: ほかの立て直しの輪が見ているので、ここでは立てない"
    return 0
  fi
  trap '(( child > 0 )) && kill -TERM $child 2>/dev/null; keep_release $name; exit 0' INT TERM
  # r172: 輪の無い中身がもう動いていたら（前の run-all.sh の輪が消えて残ったものなど）、二重に立てずに終わるまで見守る
  pat=$(pattern_of $name)
  [[ -n $pat ]] && LC_ALL=C pgrep -f "$pat" >/dev/null && adopt=1
  while true; do
    if (( adopt )); then
      adopt=0
      t0=$(date +%s)
      say_log "$name: もう動いているので、終わるまで見守る"
      while LC_ALL=C pgrep -f "$pat" >/dev/null && [[ ! -e $STOPF ]]; do
        sleep $apoll & child=$!; wait $child; child=0
      done
      rc=-
    else
      if [[ $name == live ]] && ! gui_wait $name $gui_lost; then
        say_log "$name: 止める印があるので立て直さない"; keep_release $name; return 0
      fi
      gui_lost=0
      t0=$(date +%s)
      say_log "$name: 立ち上げ"
      $name &
      child=$!
      wait $child
      rc=$?
      child=0
    fi
    t1=$(date +%s)
    # open -W の終わりの数はアプリの終わり方を表さない（起動できたかだけ）。止める印で見分ける
    if [[ -e $STOPF ]]; then
      say_log "$name: 終わった（$rc）。止める印があるので立て直さない"
      keep_release $name
      return 0
    fi
    say_log "$name: 終わった（$rc）"
    # r172: 終わったときに GUI が無ければ（セッションごと落ちた・open -W が GUI 無しですぐ rc=1）、上限に数えず知らせない
    #   （次の立ち上げの前に gui_wait で戻るまで待つ）。GUI があるときの落ち（本当に壊れているとき）は、今までどおり数えてあきらめる
    if [[ $name == live ]] && ! gui_ready; then
      say_log "$name: 画面のセッションが無いときの終わりなので、上限に数えない（$(( win / 60 )) 分で ${#recent} 回のまま）"
      step=1 gui_lost=1
      continue
    fi
    (( t1 - t0 >= stable )) && step=1
    kept=()
    for now in $recent; do (( t1 - now < win )) && kept+=($now); done
    recent=($kept)
    if (( ${#recent} >= cap )); then
      say_log "$name: $(( win / 60 )) 分のうちに ${#recent} 回立て直してもまた落ちたので、立て直すのをやめる（直してから手で動かし直す）"
      crash_notify giveup $label ${#recent}
      keep_release $name
      return 1
    fi
    d=${delays[$(( step <= ${#delays} ? step : ${#delays} ))]}
    say_log "$name: 思いがけず終わったので ${d} 秒待って立て直す（$(( win / 60 )) 分で $(( ${#recent} + 1 )) 回目）"
    sleep $d &
    child=$!
    wait $child
    child=0
    # 待っている間にわざと止めたら立て直さない（ログアウトのときなど、companion が先に終わることがある）
    [[ -e $STOPF ]] && { say_log "$name: 止める印があるので立て直さない"; keep_release $name; return 0; }
    recent+=($(date +%s))
    step=$(( step + 1 ))
    crash_notify restart $label ${#recent}
  done
}
# r110: pgrep・pkill は LC_ALL=C で動かす。open -W の引数は日本語が途中で切れて壊れた文字になることがあり、UTF-8 の地域設定の
# pgrep -f は「illegal byte sequence」で何も見つけられない（2026-11-11 23:54、止めても companion が残った元）
# r110: 名前（pgrep -f の頭）に当たるものに sig を送り、secs 秒のうちに消えなければ TERM、さらに 5 秒で KILL
stop_one() {
  local pat=$1 sig=$2 secs=$3 i
  LC_ALL=C pgrep -f "$pat" >/dev/null || return 0
  LC_ALL=C pkill -$sig -f "$pat" 2>/dev/null
  for i in $(seq 1 $secs); do LC_ALL=C pgrep -f "$pat" >/dev/null || return 0; sleep 1; done
  say_log "止める: $sig から $secs 秒たっても残ったので TERM（${pat##*/}）"
  LC_ALL=C pkill -TERM -f "$pat" 2>/dev/null
  for i in 1 2 3 4 5; do LC_ALL=C pgrep -f "$pat" >/dev/null || return 0; sleep 1; done
  say_log "止める: TERM でも残ったので KILL（${pat##*/}）"
  LC_ALL=C pkill -KILL -f "$pat" 2>/dev/null
  return 0
}
stop_procs() {
  # companion は open -W で立ち上げるので、この中の子ではない（親は launchd）。名前で探して INT（保存をすませて止まる）
  stop_one "^$EXE" INT 20
  stop_one "^$T/app-target/release/ha-bridge" INT 5
  stop_one "^$T/app-target/release/cal-bridge" TERM 5
  stop_one "^$T/app-target/release/mail-bridge" TERM 5
  stop_one "^$T/app-target/release/ticker-bridge" TERM 5
  stop_one "^$T/app-target/release/task-runner" TERM 5
  stop_one "^$T/app-target/release/task-cal" TERM 5
  stop_one "^$BLEEXE" TERM 5
  stop_one "^$CAMEXE" TERM 5
  stop_one "^$DBIN" TERM 5
}
stop_all() {
  trap '' INT TERM   # 止めている間に来た TERM・INT では入り直さない
  : > $STOPF 2>/dev/null   # r139: 立て直しの輪に「わざと止めた」と分かるように
  say_log "止める"
  # 先に立て直しの輪を止める（companion が終わったのを見て立て直さないように）
  (( ${#KEEP_PIDS[@]} > 0 )) && kill -TERM ${KEEP_PIDS[@]} 2>/dev/null
  stop_keeps   # r172: ほかの run-all.sh が立てた輪も（前の run-all.sh が残っていたとき）
  stop_procs
  LC_ALL=C pkill -TERM -P $$ 2>/dev/null
  [[ "$(cat $PIDF 2>/dev/null)" == "$$" ]] && rm -f $PIDF
  say_log "止めた"
  exit 0
}
# r110: ./autostart/run-all.sh stop で、動いている run-all.sh を止める（無ければ残っているものだけ止める）
# r139: 関数を決めたところで戻る（テスト専用。autostart/test-run-all.sh が読む）
[[ $DC_RUNALL_TEST == 1 && "${DC_RUNALL_SOURCE_ONLY:-0}" == 1 ]] && return 0
if [[ "${1:-}" == stop ]]; then
  mkdir -p ${STOPF:h}; : > $STOPF   # r139: 先に印を書く（TERM が届く前に companion が終わっても立て直さない）
  pid=$(cat $PIDF 2>/dev/null)
  if [[ -n "$pid" ]] && kill -0 $pid 2>/dev/null; then
    kill -TERM $pid
    for i in $(seq 1 45); do kill -0 $pid 2>/dev/null || break; sleep 1; done
  fi
  stop_keeps   # r172: PIDF に居ない run-all.sh の輪も止める（二つ残っていたとき）
  stop_procs
  LC_ALL=C pgrep -f "^$EXE" >/dev/null && { echo "companion がまだ残っている"; exit 1; }
  echo "止めた"
  exit 0
fi
trap stop_all INT TERM
# r172: 何もしないで終えるのは、本体 companion が生きているときだけ。橋だけ生きているとき（2026-11-20 08:21）は、
#   欠けている本体を立てる。生きている橋は、輪があれば keep が立てずに終わり（keep_claim）、輪が無ければ見守る（二重に立てない）
if LC_ALL=C pgrep -f "^$EXE" >/dev/null; then
  say_log "companion がもう動いているので何もしない（先に止める）"
  exit 0
fi
oldpid=$(cat $PIDF 2>/dev/null)
if keep_pid_alive "$oldpid" && [[ $oldpid != $$ ]]; then
  # 前の run-all.sh が残っている。止めるとき（stop）は PIDF の前のものに TERM を送り、輪は stop_keeps で全部止まる
  say_log "始める（前の run-all.sh が残っている。companion が居ないので、欠けているものだけ立てる）"
else
  say_log "始める"
  ( umask 077; print -r -- $$ > $PIDF )
fi
rm -f $STOPF   # r139: 前に止めたときの印を消す（残っていると落ちても立て直さない）
sleep ${DC_START_SETTLE_SECS:-20} & wait $!   # ログイン直後の落ち着き待ち（マイク・画面・llama-server）
# r140: DC_WAIT_LLM=1 のときだけ、companion の前に llama-server の /health を待つ（既定は待たない。時間切れでも companion は立てる）
if [[ "${DC_WAIT_LLM:-0}" == 1 ]]; then
  $P/autostart/wait-llm.sh >> $LOG 2>&1 & wait $! || say_log "LLM の用意を待ちきれなかった。そのまま companion を立てる"
fi
keep live &
KEEP_PIDS+=($!)
sleep ${DC_BRIDGE_AFTER_SECS:-25} & wait $!   # companion の入口（ソケット）ができるまで（15 秒では 0.1 秒ほど早く、最初の明るさの知らせを捨てていた。2026-11-09）
keep bridge &
KEEP_PIDS+=($!)
keep cal &
KEEP_PIDS+=($!)
keep mail &
KEEP_PIDS+=($!)
keep ticker &
KEEP_PIDS+=($!)
keep task &
KEEP_PIDS+=($!)
if (( TASKCAL )); then
  keep taskcal &
  KEEP_PIDS+=($!)
fi
if (( BLEMETER )); then
  keep blemeter &
  KEEP_PIDS+=($!)
fi
if (( ROOMCAM )); then
  keep roomcam &
  KEEP_PIDS+=($!)
fi
if (( DISCORD )); then
  keep discord &
  KEEP_PIDS+=($!)
fi
wait
