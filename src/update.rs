//! Android-only "Update available" check. Asks GitHub for the latest release once at startup,
//! in a background thread, and shows a tappable banner on the Menu if it is newer than this build.
//! Every failure (offline, 404, rate limit, bad JSON) is silent. Nothing is downloaded or installed:
//! tapping the banner opens the release page in the phone browser.

use std::sync::{mpsc, Mutex};

use bevy::{
    prelude::*,
    ui_widgets::{Activate, Button},
};

use crate::GameState;

const REPO_PREFIX: &str = "https://github.com/JagerWayne/x-police/";
const CURRENT: &str = env!("CARGO_PKG_VERSION");

/// Parses `vX.Y.Z` (or `X.Y.Z`). Anything else, including pre-release suffixes, gives `None`.
pub fn parse_version(tag: &str) -> Option<(u64, u64, u64)> {
    let mut parts = tag.strip_prefix('v').unwrap_or(tag).split('.');
    let version = (parts.next()?.parse().ok()?, parts.next()?.parse().ok()?, parts.next()?.parse().ok()?);
    parts.next().is_none().then_some(version)
}

/// True only when `tag` parses and is strictly newer than `current`.
pub fn is_newer(tag: &str, current: &str) -> bool {
    matches!((parse_version(tag), parse_version(current)), (Some(latest), Some(now)) if latest > now)
}

/// Only release pages of this repository may be opened.
pub fn is_release_url(url: &str) -> bool {
    url.starts_with(REPO_PREFIX)
}

#[derive(Resource)]
struct Pending(Mutex<mpsc::Receiver<Option<(String, String)>>>);

#[derive(Resource)]
struct Available {
    url: String,
}

#[derive(Component)]
pub struct UpdateBanner;

pub struct UpdatePlugin;

impl Plugin for UpdatePlugin {
    fn build(&self, app: &mut App) {
        // Desktop builds never ask the network; the check is for the Android APK only.
        if !cfg!(target_os = "android") {
            return;
        }
        app.add_systems(Startup, start_check).add_systems(Update, (poll_check, show_banner));
    }
}

fn start_check(mut commands: Commands) {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let found = fetch_latest().filter(|(tag, url)| is_newer(tag, CURRENT) && is_release_url(url));
        // The receiver may already be gone if the app is shutting down; nothing to report then.
        let _ = tx.send(found);
    });
    commands.insert_resource(Pending(Mutex::new(rx)));
}

fn poll_check(mut commands: Commands, pending: Option<Res<Pending>>) {
    let Some(pending) = pending else { return };
    let result = match pending.0.lock() {
        Ok(rx) => rx.try_recv(),
        Err(_) => Err(mpsc::TryRecvError::Disconnected),
    };
    match result {
        Err(mpsc::TryRecvError::Empty) => {}
        Ok(Some((tag, url))) => {
            commands.remove_resource::<Pending>();
            commands.spawn((
                UpdateBanner,
                Button,
                Visibility::Hidden,
                GlobalZIndex(100),
                Node {
                    position_type: PositionType::Absolute,
                    bottom: px(40),
                    left: percent(20),
                    width: percent(60),
                    padding: UiRect::all(px(14)),
                    justify_content: JustifyContent::Center,
                    ..default()
                },
                BackgroundColor(Color::srgba(0.01, 0.05, 0.04, 0.9)),
                children![(
                    Text::new(format!("Update available: {tag}  (tap)")),
                    TextFont { font_size: FontSize::Px(26.0), ..default() },
                    TextColor(Color::srgb(0.4, 1.0, 0.6)),
                )],
            ))
            .observe(open_release);
            commands.insert_resource(Available { url });
        }
        _ => commands.remove_resource::<Pending>(),
    }
}

/// The banner only shows on the Menu, so it never covers the HUD in flight.
fn show_banner(state: Res<State<GameState>>, mut banners: Query<&mut Visibility, With<UpdateBanner>>) {
    let want = if *state.get() == GameState::Menu { Visibility::Inherited } else { Visibility::Hidden };
    for mut visibility in &mut banners {
        visibility.set_if_neq(want);
    }
}

fn open_release(_: On<Activate>, available: Option<Res<Available>>) {
    if let Some(available) = available {
        if is_release_url(&available.url) {
            open_url(&available.url);
        }
    }
}

#[cfg(not(target_os = "android"))]
fn fetch_latest() -> Option<(String, String)> {
    None
}

/// Returns `(tag_name, html_url)` of the latest release, or `None` on any failure.
#[cfg(target_os = "android")]
fn fetch_latest() -> Option<(String, String)> {
    const LATEST_API: &str = "https://api.github.com/repos/JagerWayne/x-police/releases/latest";
    let config = ureq::Agent::config_builder()
        .timeout_global(Some(std::time::Duration::from_secs(10)))
        .build();
    let agent = ureq::Agent::new_with_config(config);
    let mut response = agent
        .get(LATEST_API)
        .header("User-Agent", "x-police-update-check")
        .header("Accept", "application/vnd.github+json")
        .call()
        .ok()?;
    let json: serde_json::Value = response.body_mut().read_json().ok()?;
    let tag = json.get("tag_name")?.as_str()?.to_string();
    let url = json.get("html_url")?.as_str()?.to_string();
    Some((tag, url))
}

#[cfg(not(target_os = "android"))]
fn open_url(_url: &str) {}

/// Fires an `ACTION_VIEW` intent through the activity, so the phone browser opens the page.
#[cfg(target_os = "android")]
fn open_url(url: &str) {
    use jni::{jni_sig, jni_str, objects::JObject, sys::jobject, JValue, JavaVM};

    let Some(app) = bevy::android::ANDROID_APP.get() else { return };
    // SAFETY: the VM pointer comes from the running android-activity app and stays valid for its lifetime.
    let vm = unsafe { JavaVM::from_raw(app.vm_as_ptr().cast()) };
    let activity_raw = app.activity_as_ptr() as jobject;
    // A JNI failure (for example no browser installed) is ignored: the banner is only a convenience.
    let _ = vm.attach_current_thread(|env| -> jni::errors::Result<()> {
        // SAFETY: the activity reference is valid while the app runs; `as_cast_raw` does not take ownership.
        let activity = unsafe { env.as_cast_raw::<JObject>(&activity_raw)? };
        let uri_text = env.new_string(url)?;
        let uri = env
            .call_static_method(
                jni_str!("android/net/Uri"),
                jni_str!("parse"),
                jni_sig!("(Ljava/lang/String;)Landroid/net/Uri;"),
                &[JValue::Object(&uri_text)],
            )?
            .l()?;
        let action = env.new_string("android.intent.action.VIEW")?;
        let intent = env.new_object(
            jni_str!("android/content/Intent"),
            jni_sig!("(Ljava/lang/String;Landroid/net/Uri;)V"),
            &[JValue::Object(&action), JValue::Object(&uri)],
        )?;
        env.call_method(
            &*activity,
            jni_str!("startActivity"),
            jni_sig!("(Landroid/content/Intent;)V"),
            &[JValue::Object(&intent)],
        )?;
        Ok(())
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_compare_and_reject_garbage() {
        assert_eq!(parse_version("v0.10.0"), Some((0, 10, 0)));
        assert_eq!(parse_version("1.2.3"), Some((1, 2, 3)));
        assert_eq!(parse_version("v1.2"), None);
        assert_eq!(parse_version("v1.2.3.4"), None);
        assert_eq!(parse_version("v1.2.x"), None);
        assert_eq!(parse_version("v1.2.3-rc1"), None);

        assert!(is_newer("v0.10.0", "0.9.0"));
        assert!(!is_newer("v0.9.0", "0.9.0"));
        assert!(!is_newer("v0.8.9", "0.9.0"));
        assert!(!is_newer("nonsense", "0.9.0"));
        assert!(!is_newer("v1.0.0", "garbage"));
    }

    #[test]
    fn only_this_repos_https_urls_open() {
        assert!(is_release_url("https://github.com/JagerWayne/x-police/releases/tag/v0.2.0"));
        assert!(!is_release_url("http://github.com/JagerWayne/x-police/releases"));
        assert!(!is_release_url("https://github.com/JagerWayne/x-police-evil/releases"));
        assert!(!is_release_url("https://example.com/https://github.com/JagerWayne/x-police/"));
        assert!(!is_release_url(""));
    }
}
