#!/bin/zsh
# 2026-11-22: ble-meter（SwitchBot の CO2 センサーを Mac の Bluetooth で読んで HA に書く。docs/ble-meter.md）を .app に包む。
# Bluetooth の許可はアプリごとなので、companion と同じく自分用の証明書（mic-app/sign）で署名する。同じ証明書なら組み立て直しても許可は聞き直されない。
# 置き場は $T/mic-app/BleMeter.app。立ち上げは run-all.sh の blemeter（open -W）。
set -e
T=${DC_TRIAL:-$HOME/desk-companion}
P=${0:A:h:h}
APP=$T/mic-app/BleMeter.app
ID=local.desk-companion.ble-meter
K=$T/mic-app/sign/dc-sign.keychain-db
mkdir -p $T/mic-app && chmod 700 $T/mic-app
rm -rf $APP.tmp
mkdir -p $APP.tmp/Contents/MacOS
swiftc -O -o $APP.tmp/Contents/MacOS/ble-meter $P/desk_companion_blemeter/main.swift
$APP.tmp/Contents/MacOS/ble-meter --self-test
cat > $APP.tmp/Contents/Info.plist <<PL
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleIdentifier</key><string>$ID</string>
  <key>CFBundleName</key><string>BleMeter</string>
  <key>CFBundleExecutable</key><string>ble-meter</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>0.1</string>
  <key>CFBundleVersion</key><string>1</string>
  <key>LSMinimumSystemVersion</key><string>13.0</string>
  <key>LSUIElement</key><true/>
  <key>NSBluetoothAlwaysUsageDescription</key><string>机の温湿度計（SwitchBot）の電波を聞いて、室温・湿度・二酸化炭素を Home Assistant に書くために使います。つないだり書き込んだりはしません。</string>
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
  echo "署名: その場の署名（組み立て直すたびに Bluetooth の許可を聞き直す）"
fi
rm -rf $APP && mv $APP.tmp $APP
echo "できた: $APP"
