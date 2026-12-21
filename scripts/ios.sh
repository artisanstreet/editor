#!/usr/bin/env bash
set -euo pipefail

die() {
    echo "ios: error: $*" >&2
    exit 1
}

usage() {
    cat <<'USAGE'
Usage: scripts/ios.sh simulator | device [--release]

simulator  Build the Editor, install it in the booted iOS Simulator and open it.
device     Build and sign the Editor for an iPhone or iPad. Needs
           IOS_SIGNING_IDENTITY, IOS_TEAM_ID and IOS_PROVISIONING_PROFILE.

Both need a Mac with Xcode, rustup and CMake. The app lands in target/ios.
IOS_SIMULATOR names the Simulator by its UDID when several are booted.
EDITOR_IOS_ENTITLEMENTS replaces the entitlements built into a Simulator app.
USAGE
}

destination=""
profile=dev
while (($#)); do
    case "$1" in
        simulator | device) destination="$1" ;;
        --release) profile=release ;;
        -h | --help) usage && exit 0 ;;
        *) die "unknown argument '$1'" ;;
    esac
    shift
done
[[ -n "$destination" ]] || { usage >&2 && exit 2; }
[[ "$(uname -s)" == Darwin ]] || die "iOS builds need a Mac with Xcode"

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
ios="$root/crates/editor-aqua/ios"
cd "$root"

case "$destination" in
    simulator)
        target=aarch64-apple-ios-sim platform=iphonesimulator
        booted="$(xcrun simctl list devices booted | grep -oE '[0-9A-F]{8}(-[0-9A-F]{4}){3}-[0-9A-F]{12}' || true)"
        simulator="${IOS_SIMULATOR:-$booted}"
        [[ -n "$simulator" ]] || die "boot a Simulator first"
        [[ "$simulator" != *$'\n'* ]] || die "several Simulators are booted; set IOS_SIMULATOR to one UDID"
        ;;
    device)
        target=aarch64-apple-ios platform=iphoneos
        : "${IOS_SIGNING_IDENTITY:?name the signing identity}"
        : "${IOS_TEAM_ID:?name the Apple team}"
        : "${IOS_PROVISIONING_PROFILE:?point at the provisioning profile}"
        ;;
esac

minimum="$(plutil -extract MinimumOSVersion raw "$ios/Info.plist")"
export IPHONEOS_DEPLOYMENT_TARGET="$minimum"
export CARGO_PROFILE_DEV_CODEGEN_BACKEND=llvm
rustup target add "$target"
cargo build --locked --profile "$profile" --target "$target" --target-dir "$root/target/ios/cargo" \
    -p editor-aqua --bin editor-aqua

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
app="$root/target/ios/$destination/Artisan Editor.app"
rm -rf "$app"
mkdir -p "$app"
cp "$root/target/ios/cargo/$target/$([[ "$profile" == dev ]] && echo debug || echo release)/editor-aqua" \
    "$app/Artisan Editor"
cp "$ios/Info.plist" "$app/Info.plist"
xcrun actool "$root/crates/editor-assets/app/artisan-editor.icon" --compile "$app" \
    --platform "$platform" --minimum-deployment-target "$minimum" \
    --target-device iphone --target-device ipad --app-icon artisan-editor \
    --output-partial-info-plist "$work/icon.plist" --output-format human-readable-text
/usr/libexec/PlistBuddy -c "Merge $work/icon.plist" "$app/Info.plist"
version="$(sed -n 's/^version = "\(.*\)"/\1/p' "$root/Cargo.toml" | head -n1)"
plutil -replace CFBundleShortVersionString -string "$version" "$app/Info.plist"
plutil -replace CFBundleVersion -string "$(git rev-list --count HEAD)" "$app/Info.plist"

case "$destination" in
    simulator)
        codesign --force --sign - "$app"
        xcrun simctl install "$simulator" "$app"
        xcrun simctl launch --terminate-running-process "$simulator" com.artisanstreet.editor
        ;;
    device)
        sed "s/ARTISANDEV\./$IOS_TEAM_ID./" "$ios/Editor.entitlements" > "$work/Editor.entitlements"
        plutil -insert 'com\.apple\.developer\.team-identifier' -string "$IOS_TEAM_ID" "$work/Editor.entitlements"
        security cms -D -i "$IOS_PROVISIONING_PROFILE" > "$work/profile.plist"
        if environment="$(plutil -extract Entitlements.aps-environment raw "$work/profile.plist" 2>/dev/null)"; then
            case "$environment" in
                development|production)
                    plutil -insert aps-environment -string "$environment" "$work/Editor.entitlements"
                    plutil -insert ArtisanPushEnvironment -string "$environment" "$app/Info.plist"
                    ;;
                *)
                    echo "ios: unknown push environment in the provisioning profile" >&2
                    exit 1
                    ;;
            esac
        fi
        cp "$IOS_PROVISIONING_PROFILE" "$app/embedded.mobileprovision"
        codesign --force --options runtime --sign "$IOS_SIGNING_IDENTITY" \
            --entitlements "$work/Editor.entitlements" "$app"
        echo "ios: $app"
        ;;
esac
