# Arco relay controllers

The Windows controller calls `arco-mobile` directly. Android and iOS use its
generated UniFFI bindings. No client needs a local agent. Build all targets
from the same checkout and Cargo.lock. Keep generated sources and native
libraries out of version control. ABI revision 3 adds optional suggested replies
and their dismissal. Revision 4 gives queued messages their IDs, so that one can
be cancelled. Regenerate both bindings and native libraries together.
The controller carries the original project,
thread and text in a confirmed delivery so recovery clears only its own draft.

## Windows

Follow [the Windows build guide](../windows-cpui/README.md) for the CPUI SDK
and toolchain. From the repository root, check the controller and render
synthetic local settings and the computer sidebar in an isolated test home.

```powershell
node apps/windows-cpui/prepare-sdk.mjs
cargo test --locked -p arco-mobile --features ffi --lib
cargo test --locked --manifest-path apps/windows-cpui/Cargo.toml --lib relay_offscreen_local_host_and_controller
```

### Make this computer available

1. Run `arco-relay generate-key` in a private terminal on the
   [relay server](https://github.com/PPBOND/arco-relay). Install the verifier
   line on the server and restart it.
2. Open **Settings → Remote access** on the Windows host. Enter the public
   **Relay address** such as `relay.example.org:50000`, paste the private
   **Access key** starting with `ark_` and choose **Connect**.
   Only the host needs the access key.
3. Wait for **Connected**, then choose **Add device**. Scan or paste the
   temporary invitation on the other device. Compare all five code groups
   on both screens and approve only an exact match. An invitation expires
   after ten minutes or when replaced. The code comparison lasts at most a minute.
4. For a browser invitation choose **Browser** and enter the
   separate HTTPS origin hosting [the Web build](../web/src/relay/README.md).
   Treat the entire invitation link as private, including the fragment.

### Control another computer

Choose a saved computer in the sidebar. For a new connection, open
**Settings → Remote access** and choose **Connect another computer** in
the devices section. If the relay is active, use the **…** beside **Add device**
to find this option. The **+** beside **Devices** in the sidebar also opens
the connection and invitation options.
Paste the complete `ARCO1.` invitation or the complete browser link, for example
`https://web.example.org/relay.html#ARCO1.…`. Windows extracts the invitation
without opening the URL. Check the displayed relay address before pairing.
**Pending** lets you retry authentication after an interrupted pairing.
**Locked** indicates an unavailable device key. Saved entries are local
bookmarks and do not imply that the host is currently online.

Choose a computer to connect. Expand a project and select a conversation
to work in the main pane. **This computer** restores the local conversation.
Collapsing a group or switching computers keeps its connection open.
Up to eight computers can stay open at once. Choose **Disconnect** from
the computer menu before renaming or forgetting a saved computer.
An ordinary reconnect uses the saved pairing. Forgetting a computer only
removes the local record. Revoke access on the host to remove the grant.
Local conversations keep running while you work remotely. Local settings always
manage this computer. The controller uses its own current-user DPAPI directory
under `ARCO_HOME/controllers-v1`. The host profile has independent storage.

## Android

Use Rust 1.100+, Node 24, JDK 17, Gradle 8.11.1, Android SDK 35, NDK r27c or
newer and cargo-ndk 4.1.2. Set Android SDK/NDK paths as required by those
tools. Generate the bindings and package arm64-v8a and x86_64 together.

```text
rustup target add aarch64-linux-android x86_64-linux-android
node apps/mobile/build.mjs android
gradle -p apps/android :app:assembleDebug
```

The debug APK is under `apps/android/app/build/outputs/apk/debug/`. Minimum
API 28. Google Code Scanner needs compatible Play services. Paste works
without the scanner. Cards use a distinct non-exportable Android Keystore
AES-GCM key per host and no-backup storage. Android currently uses the Rust
WebPKI root set, so a private CA installed only in Android may fail validation.

## iOS

Use macOS, Xcode 16+, XcodeGen, the iOS SDK, Node 24 and Rust 1.100+.
Choose either a physical device or an Apple Silicon simulator. The script
writes one architecture at a time to `apps/ios/generated`.

```text
rustup target add aarch64-apple-ios aarch64-apple-ios-sim
node apps/mobile/build.mjs ios --simulator
xcodebuild -project apps/ios/Arco.xcodeproj -scheme Arco -sdk iphonesimulator -destination 'generic/platform=iOS Simulator' build
```

For a device run `node apps/mobile/build.mjs ios`, select the development team
in Xcode, configure a signing identity and run the Arco target. Deployment
target iOS 17. VisionKit QR scanning is hardware-dependent. Paste remains
available when camera permission or scanning is unavailable. File protection,
AES-GCM and device-only Keychain entries protect saved cards.

## Recovery and testing

A pending encrypted card exists before the first pairing frame. Open that
card to retry ordinary authentication after losing the final reply. An
unconfirmed send keeps its exact request in the protected card. A confirmed one
stays there until the app has cleared its draft, even if it was suspended in
between. **Check receipt** always uses `recoverOnly`. If the host lost the
receipt, inspect history before discarding or making a new send. Forgetting
locally destroys this device's key and recovery data. Revoke at the host if
confirmation was lost.

Run `node apps/mobile/build.mjs bindings` for generated-source inspection.
A successful host build checks the Rust ABI only. Use the [release matrix](../../docs/design/relay/release_validation.md)
for device testing, keyboard, accessibility, TLS, suspension, interruption
and multi-host coverage. The native interfaces offer plain text and file
previews. Conversation content is never opened in an embedded browser.
Drafts are in process memory. Secure storage cannot erase copies already
held by the system clipboard, managed runtimes or screenshots.
