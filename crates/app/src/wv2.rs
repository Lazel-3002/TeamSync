//! WebView2 configuration that Tauri does not expose directly.
//!
//! * Media permissions are granted to the app window only (the old
//!   `setPermissionRequestHandler`): microphone, camera, autoplay and
//!   automatic downloads. Everything else is denied without a prompt.
//! * `-webkit-app-region: drag` (the frameless titlebar in style.css) needs
//!   WebView2's non-client region support.
//! * Browser accelerators (F5, Ctrl+R/F/P, …) and the default context menu
//!   are disabled — Electron with a null menu had none either, and the app
//!   binds Ctrl+F itself.
//! * YouTube rejects the embedded player without a referrer (our page sends
//!   `no-referrer`), so YouTube requests get the same headers the old
//!   `onBeforeSendHeaders` hook added.

#[cfg(windows)]
pub mod imp {
    use webview2_com::Microsoft::Web::WebView2::Win32::*;
    use webview2_com::{PermissionRequestedEventHandler, WebResourceRequestedEventHandler};
    use windows::core::{Interface, HSTRING, PCWSTR};

    fn hs(s: &str) -> HSTRING {
        HSTRING::from(s)
    }

    pub struct Options {
        pub grant_media: bool,
        pub app_region: bool,
        pub youtube_headers: bool,
        pub lock_down: bool,
    }

    pub fn configure(controller: &ICoreWebView2Controller, opts: Options) -> windows::core::Result<()> {
        unsafe {
            let core = controller.CoreWebView2()?;
            let settings = core.Settings()?;
            if opts.lock_down {
                let _ = settings.SetIsStatusBarEnabled(false.into());
                let _ = settings.SetIsZoomControlEnabled(false.into());
                if !cfg!(debug_assertions) {
                    let _ = settings.SetAreDefaultContextMenusEnabled(false.into());
                    if let Ok(s3) = settings.cast::<ICoreWebView2Settings3>() {
                        let _ = s3.SetAreBrowserAcceleratorKeysEnabled(false.into());
                    }
                }
                if let Ok(s5) = settings.cast::<ICoreWebView2Settings5>() {
                    let _ = s5.SetIsPinchZoomEnabled(false.into());
                }
            }
            if opts.app_region {
                if let Ok(s9) = settings.cast::<ICoreWebView2Settings9>() {
                    let _ = s9.SetIsNonClientRegionSupportEnabled(true.into());
                }
            }

            let grant = opts.grant_media;
            let handler = PermissionRequestedEventHandler::create(Box::new(move |_sender, args| {
                let Some(args) = args else { return Ok(()) };
                let mut kind = COREWEBVIEW2_PERMISSION_KIND::default();
                args.PermissionKind(&mut kind)?;
                let allowed = grant
                    && (kind == COREWEBVIEW2_PERMISSION_KIND_MICROPHONE
                        || kind == COREWEBVIEW2_PERMISSION_KIND_CAMERA
                        || kind == COREWEBVIEW2_PERMISSION_KIND_AUTOPLAY
                        || kind == COREWEBVIEW2_PERMISSION_KIND_MULTIPLE_AUTOMATIC_DOWNLOADS);
                args.SetState(if allowed {
                    COREWEBVIEW2_PERMISSION_STATE_ALLOW
                } else {
                    COREWEBVIEW2_PERMISSION_STATE_DENY
                })?;
                Ok(())
            }));
            let mut token = Default::default();
            core.add_PermissionRequested(&handler, &mut token)?;

            if opts.youtube_headers {
                let patterns = ["*://*.youtube.com/*", "*://*.ytimg.com/*", "*://*.youtube-nocookie.com/*"];
                let ext = core.cast::<ICoreWebView2_22>().ok();
                for p in patterns {
                    let w = hs(p);
                    match &ext {
                        Some(c22) => {
                            let _ = c22.AddWebResourceRequestedFilterWithRequestSourceKinds(
                                PCWSTR(w.as_ptr()),
                                COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL,
                                COREWEBVIEW2_WEB_RESOURCE_REQUEST_SOURCE_KINDS_ALL,
                            );
                        }
                        None => {
                            let _ = core.AddWebResourceRequestedFilter(PCWSTR(w.as_ptr()), COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL);
                        }
                    }
                }
                let handler = WebResourceRequestedEventHandler::create(Box::new(|_sender, args| {
                    let Some(args) = args else { return Ok(()) };
                    let req = args.Request()?;
                    let headers = req.Headers()?;
                    let r = hs("Referer");
                    let rv = hs("https://www.youtube.com/");
                    headers.SetHeader(PCWSTR(r.as_ptr()), PCWSTR(rv.as_ptr()))?;
                    let o = hs("Origin");
                    let ov = hs("https://www.youtube.com");
                    let _ = headers.SetHeader(PCWSTR(o.as_ptr()), PCWSTR(ov.as_ptr()));
                    Ok(())
                }));
                let mut token = Default::default();
                core.add_WebResourceRequested(&handler, &mut token)?;
            }
            Ok(())
        }
    }

    /// Mutes/unmutes all audio of a webview (shared browser while hidden).
    pub fn set_muted(controller: &ICoreWebView2Controller, muted: bool) {
        unsafe {
            if let Ok(core) = controller.CoreWebView2() {
                if let Ok(c8) = core.cast::<ICoreWebView2_8>() {
                    let _ = c8.SetIsMuted(muted.into());
                }
            }
        }
    }
}

/// Chromium switches shared by every webview of this profile (WebView2
/// requires identical environment options for webviews sharing a data folder).
pub fn browser_args(hardware_acceleration: bool, dns_provider: &str) -> String {
    let mut features_off = vec![
        // wry's defaults (kept, since passing our own args replaces them)
        "msWebOOUI",
        "msPdfOOUI",
        "msSmartScreenProtection",
        // the Electron build's switches (see the old main.js for the reasons)
        "WebRtcHideLocalIpsWithMdns",
        "CalculateNativeWinOcclusion",
        "IntensiveWakeUpThrottling",
        "HighEfficiencyModeAvailable",
    ];
    features_off.dedup();
    let mut args = vec![
        format!("--disable-features={}", features_off.join(",")),
        "--disable-background-timer-throttling".into(),
        "--disable-renderer-backgrounding".into(),
        "--disable-backgrounding-occluded-windows".into(),
        "--allow-loopback-in-peer-connection".into(),
        "--autoplay-policy=no-user-gesture-required".into(),
    ];
    if !hardware_acceleration {
        args.push("--disable-gpu".into());
    }
    // E2E tests drive the app over the Chrome DevTools Protocol.
    if let Some(port) = std::env::var("TEAMSYNC_REMOTE_DEBUG_PORT").ok().and_then(|p| p.parse::<u16>().ok()) {
        args.push(format!("--remote-debugging-port={port}"));
    }
    // Real devices are not needed in tests: fake mic/camera streams.
    if std::env::var("TEAMSYNC_FAKE_MEDIA").as_deref() == Ok("1") {
        args.push("--use-fake-ui-for-media-stream".into());
        args.push("--use-fake-device-for-media-stream".into());
    }
    let servers = crate::settings::dns_servers(dns_provider);
    if let Some(first) = servers.first() {
        // Secure DNS with an IP-literal DoH endpoint, so a broken system
        // resolver (e.g. Cloudflare WARP's loopback proxy) is bypassed.
        let enc: String = first
            .bytes()
            .map(|b| match b {
                b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => (b as char).to_string(),
                _ => format!("%{b:02X}"),
            })
            .collect();
        args.push(format!(
            "--enable-features=DnsOverHttps:Fallback/false/Templates/{enc}"
        ));
    }
    args.join(" ")
}
