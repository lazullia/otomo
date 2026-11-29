#!/bin/zsh
# r70: companion を .app に包む（SSH から `open` で立ち上げても、マイクの許可をアプリ自身が持てるように）。
# 置き場は試しの場所の mic-app/DeskCompanion.app。中身は app-target/release/companion の写し（先に scripts/build.sh）。
# 署名: mic-app/sign/dc-sign.keychain-db（試しの場所の中の専用キーチェーン。自分用の証明書）があればそれで署名する。
#   同じ証明書で署名する限り、組み立て直してもマイクの許可は聞き直されない。無ければその場の署名（-）で、組み立てるたびに許可を聞き直す。
# 立ち上げは scripts/app-run.sh。apps/DeskCompanionProto-v2.app とは別のもの（あちらには触らない）。
set -e
T=${DC_TRIAL:-$HOME/desk-companion}
BIN=$T/app-target/release/companion
APP=$T/mic-app/DeskCompanion.app
ID=local.desk-companion.companion
K=$T/mic-app/sign/dc-sign.keychain-db
[ -x $BIN ] || { echo "先に scripts/build.sh で $BIN を作ってください"; exit 2; }
mkdir -p $T/mic-app && chmod 700 $T/mic-app
rm -rf $APP.tmp
mkdir -p $APP.tmp/Contents/MacOS
cp $BIN $APP.tmp/Contents/MacOS/companion
cat > $APP.tmp/Contents/Info.plist <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleIdentifier</key><string>$ID</string>
  <key>CFBundleName</key><string>DeskCompanion</string>
  <key>CFBundleExecutable</key><string>companion</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>0.1</string>
  <key>CFBundleVersion</key><string>1</string>
  <key>LSMinimumSystemVersion</key><string>13.0</string>
  <key>NSHighResolutionCapable</key><true/>
  <!-- r71: Dock に出さない（mic-check などは窓が無く、Dock のアイコンが起動中のまま跳ね続けて見えるため。live の窓は出る） -->
  <key>LSUIElement</key><true/>
  <key>NSMicrophoneUsageDescription</key><string>話しかけられた声を聞き取るために使います。音はメモリの中だけで、保存しません。</string>
</dict>
</plist>
EOF
if [ -f $K ] && [ -f $T/mic-app/sign/pass ]; then
  security unlock-keychain -p "$(cat $T/mic-app/sign/pass)" $K
  H=$(security find-identity -p codesigning $K | awk '/^ *1\)/{print $2; exit}')
  codesign --force --keychain $K --sign $H --identifier $ID $APP.tmp
  echo "署名: 自分用の証明書 $H"
else
  codesign --force --sign - --identifier $ID $APP.tmp
  echo "署名: その場の署名（組み立て直すたびにマイクの許可を聞き直す）"
fi
rm -rf $APP && mv $APP.tmp $APP
codesign -d -r- $APP 2>&1 | grep designated || true
echo "できた: $APP"
