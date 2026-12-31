#!/usr/bin/env bash
set -euo pipefail

output=${1:?Expected an output IPA path}
root=src-tauri/gen/apple
edition=${BILLOW_EDITION:?Set BILLOW_EDITION to mihomo or rust}
config=()
case "$edition" in
  mihomo) host_id=app.billow.client; tunnel_name=BillowMihomo ;;
  rust) host_id=app.billow.client.rust; tunnel_name=BillowRust ;;
  *) echo "Invalid iOS edition" >&2; exit 1 ;;
esac

# The configured project says which extensions this source tree has. A recovery
# build runs this script on an older tag, which only has the packet tunnel.
release_extensions() {
  [[ -f "$1" ]] || return 1
  echo "$tunnel_name"
  if node -e 'process.exit("BillowWidget" in JSON.parse(require("node:fs").readFileSync(process.argv[1], "utf8")).targets ? 0 : 1)' "$1"; then
    echo BillowWidget
  fi
}
# The app must contain exactly these extensions.
check_extensions() {
  local plugins=$1 expected=$2 found
  found=$(cd "$plugins" && for item in *; do echo "${item%.appex}"; done | LC_ALL=C sort)
  if [[ "$found" != "$(LC_ALL=C sort <<< "$expected")" ]]; then
    printf 'Unexpected app extensions:\n%s\n' "$found" >&2
    return 1
  fi
}
if [[ "$output" == --check-extensions ]]; then
  check_extensions "${3:?Expected a PlugIns directory}" "$(release_extensions "${2:?Expected a project file}")"
  exit
fi

# App Store Connect rejects apps built with an older iOS SDK.
minimum_sdk=26.2
sdk=$(xcrun --sdk iphoneos --show-sdk-version)
if [[ $(printf '%s\n%s\n' "$minimum_sdk" "$sdk" | sort -t. -k1,1n -k2,2n | head -1) != "$minimum_sdk" ]]; then
  echo "iOS SDK $sdk is older than $minimum_sdk; select a newer Xcode" >&2
  exit 1
fi

scratch=$(mktemp -d "${RUNNER_TEMP:-${TMPDIR:-/tmp}}/billow-ios.XXXXXX")
cp src-tauri/Cargo.toml "$scratch/Cargo.toml"
cleanup() {
  cp "$scratch/Cargo.toml" src-tauri/Cargo.toml
  rm -f "$root/project.release.json"
  rm -rf "$scratch"
}
trap cleanup EXIT

if [[ "$edition" == rust ]]; then
  # Xcode's Tauri subprocess reloads the overlay from a different directory.
  node -e 'const fs = require("node:fs"); const overlay = require("./src-tauri/tauri.rust.conf.json"); overlay.version = require("./src-tauri/tauri.rust.mobile.conf.json").version; fs.writeFileSync(process.argv[1], JSON.stringify(overlay))' "$scratch/rust.json"
  config=(--config "$scratch/rust.json")
  node tool/ios/build-rust-kernel.mjs --platform device
  (cd "$root" && SRCROOT="$PWD" SDKROOT="$(xcrun --sdk iphoneos --show-sdk-path)" \
    sh network-extension/RustExtension/resolve-mihomo.sh)
else
  node tool/ios/build-mihomo-ios.mjs --platform device
fi
mkdir -p "$root/Externals/arm64/device" "$root/assets"
ruby tool/ios/configure-release-project.rb "$edition"
expected=$(release_extensions "$root/project.release.json")
(cd "$root" && xcodegen generate --spec project.release.json)
# The final Xcode executable links the Swift bridge. Rust's intermediate
# static library can reference those symbols, while a standalone dylib cannot.
ruby -e 'path = ARGV.fetch(0); text = File.read(path); original = %q{crate-type = ["staticlib", "cdylib", "rlib"]}; abort "Unexpected app crate types" unless text.scan(original).length == 1; File.write(path, text.sub(original, %q{crate-type = ["staticlib", "rlib"]}))' src-tauri/Cargo.toml
touch "$scratch/build-start"
npm run tauri -- ios build ${config[@]+"${config[@]}"} --target aarch64 --no-sign --ci
find "$root/build" -type f -name '*.ipa' -newer "$scratch/build-start" > "$scratch/ipas"
[[ $(wc -l < "$scratch/ipas" | tr -d ' ') == 1 ]]
ipa=$(cat "$scratch/ipas")
ditto -x -k "$ipa" "$scratch/ipa"
apps=("$scratch/ipa/Payload/"*.app)
[[ ${#apps[@]} == 1 ]]
app=${apps[0]}
check_extensions "$app/PlugIns" "$expected"
tunnel="$app/PlugIns/$tunnel_name.appex"
widget=
if grep -qx BillowWidget <<< "$expected"; then widget="$app/PlugIns/BillowWidget.appex"; fi
plist=/usr/libexec/PlistBuddy
version=$(/usr/bin/plutil -extract CFBundleShortVersionString raw -o - "$app/Info.plist")
build=$(/usr/bin/plutil -extract CFBundleVersion raw -o - "$app/Info.plist")
[[ "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ && "$version" == "${RELEASE_VERSION:-$version}" ]]
[[ $($plist -c 'Print :CFBundleIdentifier' "$app/Info.plist") == "$host_id" ]]
[[ $($plist -c 'Print :DTSDKName' "$app/Info.plist") == "iphoneos$sdk" ]]
[[ $($plist -c 'Print :CFBundleIdentifier' "$tunnel/Info.plist") == "$host_id.$edition" ]]
point=com.apple.networkextension.packet-tunnel
principal="$tunnel_name.${tunnel_name#Billow}TunnelProvider"
# Tagged builds may predate the XcodeGen extension properties. Normalize the
# packaged extension before signing so iOS can load the provider after re-signing.
if "$plist" -c 'Print :NSExtension' "$tunnel/Info.plist" >/dev/null 2>&1; then
  "$plist" -c 'Delete :NSExtension' "$tunnel/Info.plist"
fi
"$plist" \
  -c "Set :CFBundleShortVersionString $version" \
  -c "Set :CFBundleVersion $build" \
  -c 'Add :NSExtension dict' \
  -c "Add :NSExtension:NSExtensionPointIdentifier string $point" \
  -c "Add :NSExtension:NSExtensionPrincipalClass string $principal" \
  "$tunnel/Info.plist"

check_widget() {
  local info="$1/Info.plist"
  [[ $("$plist" -c 'Print :CFBundleIdentifier' "$info") == "$host_id.widget" ]]
  [[ $("$plist" -c 'Print :CFBundleShortVersionString' "$info") == "$version" ]]
  [[ $("$plist" -c 'Print :CFBundleVersion' "$info") == "$build" ]]
  [[ $("$plist" -c 'Print :NSExtension:NSExtensionPointIdentifier' "$info") == com.apple.widgetkit-extension ]]
  [[ $("$plist" -c 'Print :BillowEdition' "$info") == "$edition" ]]
  [[ $("$plist" -c 'Print :BillowTunnelBundleId' "$info") == "$host_id.$edition" ]]
  [[ $("$plist" -c 'Print :BillowAppGroup' "$info") == "$($plist -c 'Print :BillowAppGroup' "$app/Info.plist")" ]]
}
if [[ -n "$widget" ]]; then check_widget "$widget"; fi

# Tauri resolves the iOS resource directory to .app/assets. Stage the same
# checksummed snapshot as Android and desktop before sealing the app bundle.
geo_path=assets/runtime/geo
node --input-type=module - "$app/$geo_path" <<'JS'
import { prepareGeo } from './tool/prepare_geo.mjs'
await prepareGeo(process.argv[2])
JS

# Preserve the signed entitlement metadata for tools that re-sign the app.
codesign --force --sign - --entitlements "$root/network-extension/${tunnel_name#Billow}Extension/$tunnel_name.entitlements" "$tunnel"
if [[ -n "$widget" ]]; then
  codesign --force --sign - --entitlements "$root/widget-extension/BillowWidget.entitlements" "$widget"
fi
codesign --force --sign - --entitlements "$root/billow_iOS/billow_iOS.entitlements" "$app"
codesign --verify --deep --strict "$app"
ditto -c -k --keepParent "$scratch/ipa/Payload" "$scratch/Billow.ipa"
ditto -x -k "$scratch/Billow.ipa" "$scratch/check"
checked_app="$scratch/check/Payload/${app##*/}"
checked_tunnel="$checked_app/PlugIns/$tunnel_name.appex/Info.plist"
[[ $(/usr/bin/plutil -extract CFBundleShortVersionString raw -o - "$checked_tunnel") == "$version" ]]
[[ $(/usr/bin/plutil -extract CFBundleVersion raw -o - "$checked_tunnel") == "$build" ]]
[[ $(/usr/bin/plutil -extract NSExtension.NSExtensionPointIdentifier raw -o - "$checked_tunnel") == "$point" ]]
[[ $(/usr/bin/plutil -extract NSExtension.NSExtensionPrincipalClass raw -o - "$checked_tunnel") == "$principal" ]]
check_extensions "$checked_app/PlugIns" "$expected"
if [[ -n "$widget" ]]; then check_widget "$checked_app/PlugIns/BillowWidget.appex"; fi
diff -qr "$app/$geo_path" "$checked_app/$geo_path"
codesign --verify --deep --strict "$checked_app"
cp "$scratch/Billow.ipa" "$output"
