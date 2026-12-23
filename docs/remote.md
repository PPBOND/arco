# Remote access

The computer running Arco hosts every agent session. Open **Settings → Remote access** on the host and pick a connection method. Paired browsers can browse threads, send or steer prompts, answer approval requests, and view read-only diffs and files inside known project folders. They can also add a project: **Add project** shows the folders of the host, where you choose one or create a new one.

Host-only actions (removing projects, changing settings, running agent sign-in, opening external apps, voice model setup, and managing pairings) stay restricted to the computer running Arco. See [SECURITY.md](../SECURITY.md) for the full boundary list.

## Basics

- **Host sign-in:** if an agent asks for sign-in, complete it on the host and click **Check now** in the remote browser.
- **Persistent vs. one-tab pairing:** leave **Remember this browser** checked to reconnect from new tabs, or uncheck it on a shared device to keep the session in the current tab only. Give each device its own pairing so you can revoke one without affecting others.
- **Disconnect resilience:** drafts, file mentions, and pending send receipts stay intact across page reloads; images remain in the current page. If a send cannot be confirmed after a host restart or drop, Arco avoids duplicate sends and offers **Send anyway**.
- **Background host:** in the desktop app, under **Settings → General**, enable **Keep running when the window closes** so closing the window keeps the core online for paired devices, and **Start at sign-in** to have Arco waiting in the tray after the computer starts. Use **Quit** in the tray or menu bar to shut down.
- **Resume at launch:** remote access starts turned off. Turn on **Resume remote access at launch** under Settings → Remote access to have Arco restart it the same way when it was on as Arco last quit. Right after sign-in Arco retries for about a minute while Tailscale or Wi-Fi comes up; if it still fails, the reason appears under the switch. Stopping remote access yourself means it stays off next time.

## Relay

Use the [standalone relay](https://github.com/PPBOND/arco-relay) and matching v3 clients. Update the proxy routes, relay, host, native controllers and WebAssembly client together. V3 requires the `arco.relay.v3` WebSocket subprotocol, `/v3/` routes and binary control messages. Invitations still begin with `ARCO1.`. The invitation format does not select the transport protocol.

On the Windows computer running the agents, open **Settings → Remote access** or choose **Add device** in the sidebar and allow access to this computer. Ask your relay administrator for the address and access key over a secure channel. If you operate the relay, see [server setup](https://github.com/PPBOND/arco-relay#build-and-configure).

1. Enter the **Relay address**, for example `relay.example.org:50000`. Arco uses HTTPS automatically. You can also enter `https://relay.example.org:50000`.
2. Paste the full Arco **Access key** and choose **Connect**. Keep the key on the host. Give other devices only the temporary invitation described below.

Arco remembers this relay after you stop access. Choose **Connect** to use it again. To rotate the key, choose **Change…** beside **Access key**. Existing paired devices can reconnect to the same address. If you change the address, provide the key for the new relay and pair devices again. Arco never forwards a saved key to a different address.

When the host shows **Connected**, choose **Add device**. The QR code and countdown appear in place. Use one of these methods on the device you are adding.

- **Phone** — Open Arco and scan the QR code inside the app.
- **Windows computer** — Choose **Copy invitation** on the host. On the other computer, open **Settings → Remote access** and choose **Connect another computer** in the devices section. If that computer already hosts a relay, use the menu beside **Add device**. Paste the entire invitation. The sidebar **+** menu offers the same shortcut.
- **Browser** — Select **Browser** on the host. Enter the HTTPS origin of your [trusted Arco Web deployment](../apps/web/src/relay/README.md), which must be in the relay's `web_origins`. Scan the updated QR code with a system camera or copy the full link including `#ARCO1.…`.

Keep the invitation private, including any clipboard copies. It expires after ten minutes. **Regenerate** immediately replaces the previous invitation. Leaving settings hides the code but does not revoke a copy already shared. Stop the relay to disable access.

On Windows, each paired computer appears under **Devices** at the top of the sidebar. Select it and the window shows that computer with the full Arco interface: its projects and conversations, the native timeline, side chat, files and diffs, and the built-in browser. Select **This computer** to return. An opened computer stays connected in the background, so switching back is immediate and its approvals still mark it in the list. Its notifications appear on this PC. Theme, fonts, layout and terminals belong to this PC and look the same on every computer. Drafts of a computer's conversations stay on this PC. Use the menu beside a computer to disconnect it or revoke this device's access. Side chat from this PC needs a current Arco on the paired computer as well.

Check the relay address on the receiving device before connecting. Within one minute, compare all five code groups there and in **Remote access** on the host. Allow access only if you initiated the request and every group matches. Otherwise deny it. Paired devices can reconnect without a new code or bringing the host window forward.

## Tailscale Serve

Tailscale puts your devices on a private network (a *tailnet*) that works across Wi-Fi, mobile data, and NAT without opening router ports. The free personal plan is enough. Settings → Remote access shows these steps until it detects the first two are done, and rechecks when you switch back to Arco.

1. **Both devices on one tailnet.** Install Tailscale from [tailscale.com/download](https://tailscale.com/download) on the computer running Arco and on your phone (App Store or Google Play), and sign in to the same account on both. Keep the phone's Tailscale VPN switched on while you use Arco remotely.
2. **HTTPS certificates.** In the [admin console's DNS page](https://login.tailscale.com/admin/dns), turn on **MagicDNS** (on by default for new tailnets) and, under **HTTPS Certificates**, click **Enable HTTPS**. This is a one-time setting for the tailnet; it publishes your machine names in the public certificate transparency log.
3. **Start and pair.** In Arco, click **Start Tailscale Serve**, then **Pair a device**. On the phone, scan the QR code (or open the copied link, or visit the shown `https://<machine>.<tailnet>.ts.net:8443` address and enter the code). The code works once and expires in 10 minutes.

Arco serves over HTTPS port `8443` and leaves any existing service on that port untouched. Stopping remote access or quitting Arco tears down its Serve entry. Previously paired devices reconnect automatically once Serve is started again.

If pairing times out while the host already enrolled the device, click **Connect** again with the same code and device name to recover the session.

## Local network

For a phone on the same Wi-Fi as the computer, with nothing else to install. Click **Start** next to **Local network**, then **Pair a device**, and scan the code with the phone.

- The connection is plain HTTP and **not encrypted**: anyone on the same network can read the traffic. Use it only on networks you trust, such as at home. The pairing code still keeps other devices from taking control.
- Phone browsers allow the microphone only over HTTPS, so voice input is unavailable over the local network.
- Arco listens on the computer's private IPv4 address only (the interface that carries its internet route, same port as the desktop app when free). Windows asks about the firewall the first time; allow private networks.
- If the computer's address changes (another Wi-Fi network, a new DHCP lease), stop and start local network access again, and reopen the new address on the phone. **Resume remote access at launch** brings local network access back only at the address it was turned on at.
- A phone paired over the local network works only there. To use Tailscale or a reverse proxy from it, pair it again over that connection.
- Away from home, use Tailscale instead.

## Your own HTTPS reverse proxy

Point a private DNS name with a trusted TLS certificate at your reverse proxy, and forward HTTP plus WebSocket upgrades (`/api/ws`) to the loopback address shown in Settings. Keep the browser's `Host` header intact and let the proxy set `X-Forwarded-For`.

Minimal Caddy config:

```caddyfile
arco.example.net {
    tls /path/to/fullchain.pem /path/to/key.pem
    reverse_proxy 127.0.0.1:47600
}
```

Enter `https://arco.example.net` under **HTTPS reverse proxy**, click **Start**, and pair your client.

For unattended or headless use:

```sh
arco serve --port 47600 --remote-url https://arco.example.net
```

To keep the desktop app on a fixed loopback port across restarts, set `"port": 47600` in `~/.arco/config.json`. Desktop launches start with remote access turned off; once you click **Start** again with the same URL, already paired devices reconnect.

## Disconnecting devices

- **Stop remote access** closes active remote sessions and invalidates the current pairing code, while keeping paired devices registered.
- **Revoke** deletes a device's session token so it must pair again (a remote browser can also revoke itself).
- Arco binds `127.0.0.1`, plus the private LAN address only while local network access is on; reachability otherwise stays bounded by your tailnet or private proxy ACLs.
