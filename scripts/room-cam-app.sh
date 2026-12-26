#!/bin/zsh
set -e
T=${DC_TRIAL:-$HOME/desk-companion}
P=${0:A:h:h}
APP=$T/mic-app/RoomCam.app
ID=local.desk-companion.room-cam
K=$T/mic-app/sign/dc-sign.keychain-db
mkdir -p $T/mic-app && chmod 700 $T/mic-app
rm -rf $APP.tmp
mkdir -p $APP.tmp/Contents/MacOS
swiftc -O -o $APP.tmp/Contents/MacOS/room-cam $P/desk_companion_roomcam/main.swift
$APP.tmp/Contents/MacOS/room-cam --self-test
cat > $APP.tmp/Contents/Info.plist <<PL
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleIdentifier</key><string>$ID</string>
  <key>CFBundleName</key><string>RoomCam</string>
  <key>CFBundleExecutable</key><string>room-cam</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>0.1</string>
  <key>CFBundleVersion</key><string>1</string>
  <key>LSMinimumSystemVersion</key><string>13.0</string>
  <key>LSUIElement</key><true/>
  <key>NSCameraUsageDescription</key><string>ルナに部屋の様子を見てもらうよう頼まれたときだけ 1 枚撮影します。画像は保存せず、メモリの中だけで扱います。</string>
</dict>
</plist>
PL
if [ -f $K ] && [ -f $T/mic-app/sign/pass ]; then
  security unlock-keychain -p "$(cat $T/mic-app/sign/pass)" $K
  H=$(security find-identity -p codesigning $K | awk '/^ *1\)/{print $2; exit}')
  codesign --force --keychain $K --sign $H --identifier $ID $APP.tmp
  echo "署名: 自分用の証明書 $H"
else
  codesign --force --sign - --identifier $ID $APP.tmp
  echo "署名: その場の署名（組み立て直すたびにカメラの許可を聞き直す）"
fi
rm -rf $APP && mv $APP.tmp $APP
echo "できた: $APP"
