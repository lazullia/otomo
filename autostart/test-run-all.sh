#!/bin/zsh
# r139: autostart/run-all.sh の立て直しの輪（keep）を、偽の companion と偽の osascript で確かめる（実際の通知は出さない）。
#   zsh autostart/test-run-all.sh        （作業の場所は DC_TEST_TMP、無ければ mktemp -d）
# run-all.sh を DC_RUNALL_TEST=1・DC_RUNALL_SOURCE_ONLY=1 で読み、関数だけ使う。$T はこの中の作業の場所に向くので、
# 常駐（$HOME/desk-companion）には触れない。DC_COMPANION_CMD はテスト専用（open -W の代わりに動かす）。
set -u
HERE=${0:A:h}
RUNALL=$HERE/run-all.sh
BASE=${DC_TEST_TMP:-$(mktemp -d)}
mkdir -p $BASE
fails=0 passes=0
ok() { passes=$((passes + 1)); print -r -- "ok   $*"; }
ng() { fails=$((fails + 1)); print -r -- "FAIL $*"; }
check() { local what=$1; shift; if "$@"; then ok "$what"; else ng "$what"; fi; }

# 1 つの試しの場所を作る。偽の osascript は引数を 1 行ずつ書くだけ
setup() {
  W=$BASE/$1
  rm -rf $W; mkdir -p $W/bin $W/t/autostart $W/t/logs
  cat > $W/bin/osascript <<EOF
#!/bin/zsh
print -r -- "\${@[-1]}" >> $W/osascript.calls
EOF
  chmod +x $W/bin/osascript
  : > $W/osascript.calls
  HOOK="print -r -- \"\$1 \$2 \$3 env=\$DC_CRASH_REASON/\$DC_CRASH_NAME/\$DC_CRASH_COUNT\" >> $W/hook.calls"
  : > $W/hook.calls
}
# keep を裏で動かす（環境変数は呼ぶ前に決める）
run_keep() {
  PATH=$W/bin:$PATH DC_RUNALL_TEST=1 DC_RUNALL_TEST_T=$W/t DC_RUNALL_SOURCE_ONLY=1 \
    zsh -c 'source "$1"; keep live; print -r -- $? > "$2"' run "$RUNALL" $W/keep.rc
}
lines() { local n=0; [[ -s $1 ]] && n=$(wc -l < $1); print $(( n )); }
# 裏で動かした知らせが書き終わるのを待つ（最大 3 秒）
wait_lines() { local f=$1 want=$2 i; for i in $(seq 1 30); do (( $(lines $f) >= want )) && return 0; sleep 0.1; done; return 0; }
logc() { grep -c -- "$1" $W/t/logs/autostart.log 2>/dev/null || true; }
waits() { grep -o '思いがけず終わったので [0-9.]* 秒' $W/t/logs/autostart.log | awk '{print $2}' | tr '\n' ' '; }

# 偽物の osascript が先に見つかること（本物の通知を出さないため）
setup guard
[[ "$(PATH=$W/bin:$PATH command -v osascript)" == $W/bin/osascript ]] || { print "偽の osascript が先に見つからない。やめる"; exit 1; }

print "== 1. すぐ落ちる → 待ちが伸びる → 上限であきらめる（知らせとフック）"
setup crash
DC_COMPANION_CMD='exit 3' DC_RESTART_DELAYS="0.1 0.2" DC_RESTART_MAX_PER_HOUR=3 DC_CRASH_HOOK=$HOOK run_keep
wait_lines $W/osascript.calls 4; wait_lines $W/hook.calls 4
check "keep は 1 で終わる" [ "$(cat $W/keep.rc)" = 1 ]
check "立ち上げは 4 回（初め + 立て直し 3）" [ "$(logc 'live: 立ち上げ')" = 4 ]
check "待ちは 0.1 0.2 0.2" [ "$(waits)" = "0.1 0.2 0.2 " ]
check "あきらめのログ" [ "$(logc '立て直すのをやめる')" = 1 ]
check "終わりの数を書く" [ "$(logc 'live: 終わった（3）')" = 4 ]
check "通知は 4 回（立て直し 3 + あきらめ 1）" [ "$(lines $W/osascript.calls)" = 4 ]
# 知らせは裏で動かすので、届く順は決まらない
check "通知の文は決めた言葉だけ" grep -qx "companion が落ちたので立て直しました（1 時間で 1 回目）" $W/osascript.calls
check "あきらめの通知の文" grep -qx "companion が 1 時間に 3 回落ちたので、立て直すのをやめました" $W/osascript.calls
check "通知はほかの文を含まない" [ "$(grep -cv -e '^companion が落ちたので立て直しました（1 時間で [123] 回目）$' -e '^companion が 1 時間に 3 回落ちたので、立て直すのをやめました$' $W/osascript.calls)" = 0 ]
check "フックに理由・名前・回数（引数と環境変数）" grep -qx 'giveup companion 3 env=giveup/companion/3' $W/hook.calls
check "フックは 4 回" [ "$(lines $W/hook.calls)" = 4 ]
check "フックの立て直し 1 回目" grep -qx 'restart companion 1 env=restart/companion/1' $W/hook.calls

print "== 2. しばらく動いてから落ちたら初めの待ちに戻る"
setup stable
CNT=$W/count
DC_COMPANION_CMD="n=\$(( \$(cat $CNT 2>/dev/null || echo 0) + 1 )); print \$n > $CNT; (( n == 3 )) && sleep 2.2; exit 1" \
  DC_RESTART_DELAYS="0.1 0.2 0.3" DC_RESTART_STABLE_SECS=2 DC_RESTART_MAX_PER_HOUR=4 DC_CRASH_NOTIFY=0 run_keep
check "待ちは 0.1 0.2（3 回目は 2 秒動いた）0.1 0.2" [ "$(waits)" = "0.1 0.2 0.1 0.2 " ]
check "DC_CRASH_NOTIFY=0 で通知なし" [ "$(lines $W/osascript.calls)" = 0 ]
check "フック無しでも動く" [ "$(cat $W/keep.rc)" = 1 ]

print "== 3. 動いている間に止める印（run-all.sh stop が書く）→ 立て直さない・知らせない"
setup flag
( sleep 0.4; : > $W/t/autostart/stopping ) &
DC_COMPANION_CMD='sleep 1; exit 0' DC_RESTART_DELAYS="0.1" DC_CRASH_HOOK=$HOOK run_keep
sleep 0.5
check "keep は 0 で終わる" [ "$(cat $W/keep.rc)" = 0 ]
check "立ち上げは 1 回" [ "$(logc 'live: 立ち上げ')" = 1 ]
check "止める印のログ" [ "$(logc '止める印があるので立て直さない')" = 1 ]
check "通知なし" [ "$(lines $W/osascript.calls)" = 0 ]
check "フックなし" [ "$(lines $W/hook.calls)" = 0 ]

print "== 4. 待っている間に止める印 → 立て直さない・知らせない"
setup flagwait
( sleep 0.4; : > $W/t/autostart/stopping ) &
DC_COMPANION_CMD='exit 1' DC_RESTART_DELAYS="1.5" DC_CRASH_HOOK=$HOOK run_keep
sleep 0.5
check "keep は 0 で終わる" [ "$(cat $W/keep.rc)" = 0 ]
check "立ち上げは 1 回" [ "$(logc 'live: 立ち上げ')" = 1 ]
check "通知なし" [ "$(lines $W/osascript.calls)" = 0 ]
check "フックなし" [ "$(lines $W/hook.calls)" = 0 ]

print "== 5. TERM を受けた（run-all.sh が止める・launchctl bootout）→ 中身を止めて立て直さない"
setup term
PATH=$W/bin:$PATH DC_RUNALL_TEST=1 DC_RUNALL_TEST_T=$W/t DC_RUNALL_SOURCE_ONLY=1 DC_COMPANION_CMD="exec sleep 30" \
  DC_RESTART_DELAYS="0.1" DC_CRASH_HOOK=$HOOK zsh -c 'source "$1"; keep live' run "$RUNALL" &
kp=$!
sleep 0.5
kill -TERM $kp
t0=$SECONDS
wait $kp; rc=$?
sleep 0.5
check "TERM で 0 で終わる" [ $rc = 0 ]
check "すぐ終わる（中身の sleep 30 を待たない）" [ $(( SECONDS - t0 )) -lt 5 ]
check "立ち上げは 1 回" [ "$(logc 'live: 立ち上げ')" = 1 ]
check "通知なし" [ "$(lines $W/osascript.calls)" = 0 ]
check "フックなし" [ "$(lines $W/hook.calls)" = 0 ]

print "== 6. run-all.sh stop は先に止める印を書く（試しの場所の中だけ）"
setup stopcmd
out=$(PATH=$W/bin:$PATH DC_RUNALL_TEST=1 DC_RUNALL_TEST_T=$W/t zsh $RUNALL stop 2>&1)
check "「止めた」と出る" [ "$out" = "止めた" ]
check "止める印ができる" [ -e $W/t/autostart/stopping ]

print "== 7. 動かした数だけ偽の osascript を数えたか（本物は呼んでいない）"
check "全部の通知は偽物へ" [ "$(cat $BASE/*/osascript.calls | wc -l | tr -d ' ')" = 4 ]

print "== 8. 画面のセッションが落ちた（open -W がすぐ rc=1）→ 上限に数えず GUI が戻るまで待ち、戻ったら立て直す"
setup guidrop
: > $W/gui
CNT=$W/count
# 1 回目: GUI を消してすぐ 1 で終わる（05:44 の落下）。1 秒後に GUI が戻る。2 回目からは GUI があってすぐ 3 で落ちる（本当に壊れている）
DC_COMPANION_CMD="n=\$(( \$(cat $CNT 2>/dev/null || echo 0) + 1 )); print \$n > $CNT; if (( n == 1 )); then rm -f $W/gui; ( sleep 1; : > $W/gui ) &! ; exit 1; fi; exit 3" \
  DC_GUI_CHECK="[[ -e $W/gui ]]" DC_GUI_POLL_SECS=0.2 DC_GUI_SETTLE_SECS=0.1 \
  DC_RESTART_DELAYS="0.1" DC_RESTART_MAX_PER_HOUR=2 DC_CRASH_HOOK=$HOOK DC_CRASH_NOTIFY=0 run_keep
wait_lines $W/hook.calls 3
check "keep は 1 で終わる（GUI があるときの落ちは数えてあきらめる）" [ "$(cat $W/keep.rc)" = 1 ]
check "立ち上げは 4 回（GUI 無しの 1 + 初めの数え 1 + 立て直し 2）" [ "$(logc 'live: 立ち上げ')" = 4 ]
check "GUI 無しの終わりは上限に数えない" [ "$(logc '画面のセッションが無いときの終わりなので、上限に数えない')" = 1 ]
check "GUI を待つログ" [ "$(logc '画面のセッションが無い。戻るまで')" = 1 ]
check "GUI が戻ったログ" [ "$(logc '画面のセッションが戻った')" = 1 ]
check "あきらめは 2 回目の数えで（GUI 無しの分を含まない）" grep -qx 'giveup companion 2 env=giveup/companion/2' $W/hook.calls
check "立て直しの知らせは 2 回だけ（GUI 待ちでは知らせない）" [ "$(grep -c '^restart' $W/hook.calls)" = 2 ]

print "== 9. GUI がずっと無い → 立ち上げずに待ち続け、上限であきらめない（止める印で終わる）"
setup guiwait
( sleep 1.5; : > $W/t/autostart/stopping ) &
DC_COMPANION_CMD='exit 1' DC_GUI_CHECK='false' DC_GUI_POLL_SECS=0.2 DC_RESTART_DELAYS="0.1" DC_RESTART_MAX_PER_HOUR=1 \
  DC_CRASH_HOOK=$HOOK DC_CRASH_NOTIFY=0 run_keep
check "keep は 0 で終わる" [ "$(cat $W/keep.rc)" = 0 ]
check "立ち上げは 0 回" [ "$(logc 'live: 立ち上げ')" = 0 ]
check "あきらめない" [ "$(logc '立て直すのをやめる')" = 0 ]
check "知らせなし" [ "$(lines $W/hook.calls)" = 0 ]
check "輪の印を返す" [ ! -e $W/t/autostart/keep-live.lock ]

# run-all.sh を丸ごと動かす試し。中身は偽物（argv[0] を名前にして待つ。pgrep -f "^名前" に当たる）。
#   裏で動かすと INT が無視のまま引き継がれ、stop の INT で止まらず TERM まで待つので、perl で INT を元に戻す
mkfakes() {
  local f
  mkdir -p $W/t/app-target/release $W/t/mic-app/DeskCompanion.app/Contents/MacOS
  for f in $W/t/app-target/release/{ha-bridge,cal-bridge,mail-bridge,ticker-bridge,task-runner} $W/t/mic-app/DeskCompanion.app/Contents/MacOS/companion; do
    print -r -- '#!/bin/zsh
exec -a "$0" /usr/bin/perl -e '"'"'$SIG{INT}="DEFAULT"; sleep 60'"'"'' > $f
    chmod +x $f
  done
}
nprocs() { LC_ALL=C pgrep -f "^$W/t/$1" | wc -l | tr -d ' '; }
# 試しの場所（$W/t）だけを使う。常駐の $HOME/desk-companion には向かない（DC_RUNALL_TEST=1 と DC_RUNALL_TEST_T）
fullenv() { reply=(PATH=$W/bin:$PATH DC_RUNALL_TEST=1 DC_RUNALL_TEST_T=$W/t DC_CRASH_NOTIFY=0 DC_START_SETTLE_SECS=0 DC_BRIDGE_AFTER_SECS=0.2 DC_ADOPT_POLL_SECS=0.2 DC_RESTART_DELAYS=0.1); }
run_all() { fullenv; env $reply "$@" zsh $RUNALL; }
# 裏で動かす。RP は run-all.sh そのものの pid（env は zsh に exec する）
run_all_bg() { fullenv; env $reply "$@" zsh $RUNALL & RP=$!; }
dead() { ! kill -0 $1 2>/dev/null; }
stop_all_test() { fullenv; env $reply zsh $RUNALL stop 2>&1; }

print "== 10. companion が生きている → 何もしないで終える"
setup guardlive
mkfakes
$W/t/mic-app/DeskCompanion.app/Contents/MacOS/companion &!
sleep 0.3
run_all DC_COMPANION_CMD="print x >> $W/live.started; exec sleep 60"; rc=$?
check "0 で終わる" [ $rc = 0 ]
check "「companion がもう動いている」のログ" [ "$(logc 'companion がもう動いているので何もしない')" = 1 ]
check "始めない" [ "$(logc '始める')" = 0 ]
check "本体を立てない" [ ! -e $W/live.started ]
stop_all_test >/dev/null
check "止めたら残らない" [ "$(nprocs mic-app)" = 0 ]

print "== 11. 橋だけ生きていて本体が無い（輪の無い ha-bridge）→ 本体を立て、ha-bridge は二重に立てず見守る"
setup bridgeonly
mkfakes
$W/t/app-target/release/ha-bridge &!
sleep 0.3
run_all_bg DC_COMPANION_CMD="print x >> $W/live.started; exec sleep 60"
rp=$RP
sleep 1.5
check "本体を 1 回立てる" [ "$(lines $W/live.started)" = 1 ]
check "ha-bridge を見守る" [ "$(logc 'bridge: もう動いているので、終わるまで見守る')" = 1 ]
check "ha-bridge を立てない" [ "$(logc 'bridge: 立ち上げ')" = 0 ]
check "ha-bridge は 1 つ" [ "$(nprocs app-target/release/ha-bridge)" = 1 ]
check "ほかの橋は立てる" [ "$(logc 'cal: 立ち上げ')" = 1 ]
LC_ALL=C pkill -TERM -f "^$W/t/app-target/release/ha-bridge"
sleep 1
check "見守っていた ha-bridge が終わったら立て直す" [ "$(logc 'bridge: 立ち上げ')" = 1 ]
check "ha-bridge は 1 つのまま" [ "$(nprocs app-target/release/ha-bridge)" = 1 ]
t0=$SECONDS; out=$(stop_all_test)
wait $rp
check "stop はすぐ終わる" [ $(( SECONDS - t0 )) -lt 10 ]
check "stop で「止めた」" [ "$out" = "止めた" ]
check "run-all.sh も終わる" dead $rp
check "橋は残らない" [ "$(nprocs app-target)" = 0 ]
check "輪の印は残らない" [ -z "$(print -l $W/t/autostart/keep-*.lock(N))" ]

print "== 12. 前の run-all.sh が残っている（本体の輪はあきらめた・橋の輪は生きている）→ 本体だけ立て、橋の輪は二重にしない"
setup twosup
mkfakes
run_all_bg DC_COMPANION_CMD='exit 3' DC_RESTART_MAX_PER_HOUR=1
rp1=$RP
sleep 1.5
check "前の方は本体をあきらめた" [ "$(logc 'live: .*立て直すのをやめる')" = 1 ]
run_all_bg DC_COMPANION_CMD="print x >> $W/live.started; exec sleep 60"
rp2=$RP
sleep 1.5
check "本体を 1 回立てる" [ "$(lines $W/live.started)" = 1 ]
check "前の run-all.sh が残っているログ" [ "$(logc '前の run-all.sh が残っている')" = 1 ]
check "橋の輪は 5 つとも二重にしない" [ "$(logc 'ほかの立て直しの輪が見ているので')" = 5 ]
check "ha-bridge の立ち上げは 1 回だけ" [ "$(logc 'bridge: 立ち上げ')" = 1 ]
check "ha-bridge は 1 つ" [ "$(nprocs app-target/release/ha-bridge)" = 1 ]
check "PIDF は前の方のまま" [ "$(cat $W/t/autostart/run-all.pid)" = $rp1 ]
t0=$SECONDS; out=$(stop_all_test)
wait $rp1 $rp2
check "stop はすぐ終わる" [ $(( SECONDS - t0 )) -lt 10 ]
check "stop で「止めた」" [ "$out" = "止めた" ]
check "前の run-all.sh も終わる" dead $rp1
check "後の run-all.sh も終わる" dead $rp2
check "橋は残らない" [ "$(nprocs app-target)" = 0 ]
check "輪の印は残らない" [ -z "$(print -l $W/t/autostart/keep-*.lock(N))" ]

print "== 13. 本物の GUI の見分けが動く（結果は問わない。試しでは使わない）"
gr=$(zsh -c 'DC_RUNALL_TEST=1 DC_RUNALL_TEST_T=$1 DC_RUNALL_SOURCE_ONLY=1 source $2; DC_RUNALL_TEST=0; gui_ready && print yes || print no' run $W/t $RUNALL)
check "gui_ready は yes か no を返す（ここでは $gr）" [ "$gr" = yes -o "$gr" = no ]

print "合格 $passes、失敗 $fails"
(( fails == 0 ))
