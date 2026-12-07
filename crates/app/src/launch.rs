//! How the app comes up: which scripted tour (autoplay) the environment asks for, and whether the
//! app takes the foreground.
//!
//! A normal launch activates the app and gives its window the keys. A tour runs while someone may
//! be typing in another app (on 2026-11-25 a tour that came to the front took the user's keys and
//! went off its script), so every tour but the menu bar one comes up in the background: the app
//! is not activated and its window never becomes key, and the scripts capture it by window id.
//! Its window floats above the other apps' windows (`float_window`): GPUI stops drawing a window
//! that is covered entirely, and an app that is not active orders its window in behind the front
//! app's. The menu bar tour (`screenshot-resident`) checks that Open Sessions brings the window
//! forward with the keys, so it keeps the foreground.

use std::ffi::OsString;
use std::path::PathBuf;

use gpui_kit::{Bounds, Pixels, TitlebarOptions, Window, WindowBounds, WindowOptions};
use objc2_app_kit::NSFloatingWindowLevel;

/// The scripted tour the environment asks for; `AppRoot::new` starts it (`AppRoot::start_tour`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Tour {
    /// `ASM_FAVORITES_AUTOPLAY` (favorites.rs)
    Favorites,
    /// `ASM_SPIKE_AUTOPLAY` (`make screenshot`)
    Spike,
    /// `ASM_SEARCH_AUTOPLAY`
    Search,
    /// `ASM_DETAIL_AUTOPLAY`
    Detail,
    /// `ASM_COST_AUTOPLAY`
    Cost,
    /// `ASM_CODEX_AUTOPLAY`, any mode (codex_tour.rs reads it)
    Codex,
    /// `ASM_AGY_AUTOPLAY=read`
    AgyRead,
    /// `ASM_AGY_AUTOPLAY=fav`
    AgyFavorite,
    /// `ASM_AGY_AUTOPLAY=cache`
    AgyCache,
    /// `ASM_AGY_AUTOPLAY`, any other value
    Agy,
    /// `ASM_USAGE_AUTOPLAY=<gate directory>`
    Usage(PathBuf),
    /// `ASM_RESIDENT_AUTOPLAY=<gate directory>`
    Resident(PathBuf),
    /// `ASM_USAGE_VIEW_AUTOPLAY=<gate directory>`
    UsageView(PathBuf),
}

impl Tour {
    pub(crate) fn from_env() -> Option<Tour> {
        Self::from_vars(|name| std::env::var_os(name))
    }

    /// The first tour asked for, in this order; the three gate-driven ones only with a directory.
    pub(crate) fn from_vars(var: impl Fn(&str) -> Option<OsString>) -> Option<Tour> {
        let set = |name: &str| var(name).is_some();
        let gate = |name: &str| var(name).filter(|v| !v.is_empty()).map(PathBuf::from);
        if set("ASM_FAVORITES_AUTOPLAY") {
            Some(Tour::Favorites)
        } else if set("ASM_SPIKE_AUTOPLAY") {
            Some(Tour::Spike)
        } else if set("ASM_SEARCH_AUTOPLAY") {
            Some(Tour::Search)
        } else if set("ASM_DETAIL_AUTOPLAY") {
            Some(Tour::Detail)
        } else if set("ASM_COST_AUTOPLAY") {
            Some(Tour::Cost)
        } else if set("ASM_CODEX_AUTOPLAY") {
            Some(Tour::Codex)
        } else if let Some(mode) = var("ASM_AGY_AUTOPLAY") {
            Some(match mode.to_str() {
                Some("read") => Tour::AgyRead,
                Some("fav") => Tour::AgyFavorite,
                Some("cache") => Tour::AgyCache,
                _ => Tour::Agy,
            })
        } else if let Some(dir) = gate("ASM_USAGE_AUTOPLAY") {
            Some(Tour::Usage(dir))
        } else if let Some(dir) = gate("ASM_RESIDENT_AUTOPLAY") {
            Some(Tour::Resident(dir))
        } else {
            gate("ASM_USAGE_VIEW_AUTOPLAY").map(Tour::UsageView)
        }
    }
}

/// Whether this launch may send the Friday weekly report reminder (`LiveConfig::weekly_reminder`):
/// not under a scripted tour, and not when `ASM_NO_WEEKLY_REMINDER` is set (any value; the
/// screenshot scripts that launch without a tour set it). The reminder is on by default, so a
/// screenshot run on a Friday evening would otherwise post one. Nor without an app `bundle`
/// (`make dev`): such a process posts no notification, and marking the week as reminded in the
/// `state.json` it shares with the dev bundle would keep the bundle from reminding it.
pub(crate) fn weekly_reminder_allowed(var: impl Fn(&str) -> Option<OsString>, bundle: bool) -> bool {
    bundle && var("ASM_NO_WEEKLY_REMINDER").is_none() && Tour::from_vars(var).is_none()
}

/// In front with the keys, or behind whatever the user is doing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Launch {
    Front,
    Background,
}

impl Launch {
    pub(crate) fn for_tour(tour: Option<&Tour>) -> Launch {
        match tour {
            None | Some(Tour::Resident(_)) => Launch::Front,
            Some(_) => Launch::Background,
        }
    }

    /// Whether `main()` activates the app: only when it comes to the front.
    pub(crate) fn activates(self) -> bool {
        self == Launch::Front
    }

    /// Whether `main()` floats the window above the other apps' (`float_window`): only in the
    /// background. A normal launch keeps the window at the normal level.
    pub(crate) fn floats(self) -> bool {
        self == Launch::Background
    }

    /// The main window: centered at `bounds`, key only when the app comes to the front.
    pub(crate) fn window_options(self, bounds: Bounds<Pixels>) -> WindowOptions {
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitlebarOptions { title: Some("Agent Session Manager".into()), ..Default::default() }),
            focus: self == Launch::Front,
            ..Default::default()
        }
    }
}

/// A background tour's window above the other apps' windows, still not key and the app still not
/// active: `orderFrontRegardless` puts it in front without activating. Not GPUI's
/// `WindowKind::Floating`: that makes an NSPanel, which looks and hides differently. A test window
/// has no NSWindow, and nothing happens.
pub(crate) fn float_window(window: &Window) {
    let Some(native) = crate::resident::ns_window(window) else { return };
    native.setLevel(NSFloatingWindowLevel);
    native.orderFrontRegardless();
    println!("launch: in the background, the window floats above the others without the keys");
}

#[cfg(test)]
mod tests {
    use core::prelude::v1::test;
    use std::collections::HashMap;

    use gpui_kit::{point, px, size};

    use super::*;

    fn tour(vars: &[(&str, &str)]) -> Option<Tour> {
        let vars: HashMap<String, OsString> = vars.iter().map(|(k, v)| (k.to_string(), OsString::from(v))).collect();
        Tour::from_vars(|name| vars.get(name).cloned())
    }

    fn bounds() -> Bounds<Pixels> {
        Bounds::new(point(px(0.), px(0.)), size(px(1440.), px(900.)))
    }

    /// Run from an app bundle, as the installed app and the dev bundle are.
    fn weekly(vars: &[(&str, &str)]) -> bool {
        let vars: HashMap<String, OsString> = vars.iter().map(|(k, v)| (k.to_string(), OsString::from(v))).collect();
        weekly_reminder_allowed(|name| vars.get(name).cloned(), true)
    }

    /// S3: a bare binary (`make dev`) can post no notification, so it must not mark the week as
    /// reminded either: it shares `state.json` with the dev bundle.
    #[test]
    fn a_bare_binary_never_sends_the_friday_reminder() {
        assert!(!weekly_reminder_allowed(|_| None, false));
        assert!(weekly_reminder_allowed(|_| None, true));
    }

    #[test]
    fn only_a_plain_launch_may_send_the_friday_reminder() {
        assert!(weekly(&[]), "a person's launch");
        assert!(weekly(&[("ASM_DB", "/tmp/x/index.sqlite"), ("ASM_LIVE_CLOCK_OFFSET_MS", "-259200000"), ("ASM_USAGE_AUTOPLAY", "")]), "an empty gate is no tour");
        for vars in [
            &[("ASM_NO_WEEKLY_REMINDER", "1")][..],
            &[("ASM_NO_WEEKLY_REMINDER", "")],
            &[("ASM_SPIKE_AUTOPLAY", "1")],
            &[("ASM_DETAIL_AUTOPLAY", "1")],
            &[("ASM_AGY_AUTOPLAY", "read")],
            &[("ASM_USAGE_VIEW_AUTOPLAY", "/tmp/gate")],
            &[("ASM_RESIDENT_AUTOPLAY", "/tmp/gate")],
        ] {
            assert!(!weekly(vars), "{vars:?}");
        }
    }

    #[test]
    fn a_launch_without_a_tour_comes_to_the_front_with_the_keys() {
        // other variables the scripts set do not start a tour; an empty gate is no gate
        for vars in [
            &[][..],
            &[("ASM_DB", "/tmp/x/index.sqlite"), ("ASM_AUTOPLAY_SESSION", "5f6eea99"), ("ASM_STATE", "/tmp/x/state.json")][..],
            &[("ASM_USAGE_AUTOPLAY", ""), ("ASM_RESIDENT_AUTOPLAY", ""), ("ASM_USAGE_VIEW_AUTOPLAY", "")][..],
        ] {
            assert_eq!(tour(vars), None, "{vars:?}");
            let launch = Launch::for_tour(tour(vars).as_ref());
            assert_eq!(launch, Launch::Front);
            assert!(launch.activates(), "the app comes to the front");
            assert!(!launch.floats(), "the window stays at the normal level");
            let options = launch.window_options(bounds());
            assert!(options.focus, "the window takes the keys");
            assert!(options.show);
            assert_eq!(options.window_bounds, Some(WindowBounds::Windowed(bounds())));
        }
    }

    #[test]
    fn every_tour_but_the_menu_bar_one_stays_behind_the_front_app() {
        for (vars, expected) in [
            (&[("ASM_FAVORITES_AUTOPLAY", "1")][..], Tour::Favorites),
            (&[("ASM_SPIKE_AUTOPLAY", "1")][..], Tour::Spike),
            (&[("ASM_SEARCH_AUTOPLAY", "1")][..], Tour::Search),
            (&[("ASM_DETAIL_AUTOPLAY", "1")][..], Tour::Detail),
            (&[("ASM_COST_AUTOPLAY", "1")][..], Tour::Cost),
            (&[("ASM_CODEX_AUTOPLAY", "1")][..], Tour::Codex),
            (&[("ASM_CODEX_AUTOPLAY", "read")][..], Tour::Codex),
            (&[("ASM_CODEX_AUTOPLAY", "favorite-save")][..], Tour::Codex),
            (&[("ASM_AGY_AUTOPLAY", "1")][..], Tour::Agy),
            (&[("ASM_AGY_AUTOPLAY", "read")][..], Tour::AgyRead),
            (&[("ASM_AGY_AUTOPLAY", "fav")][..], Tour::AgyFavorite),
            (&[("ASM_AGY_AUTOPLAY", "cache")][..], Tour::AgyCache),
            (&[("ASM_USAGE_AUTOPLAY", "/tmp/gate")][..], Tour::Usage("/tmp/gate".into())),
            (&[("ASM_USAGE_VIEW_AUTOPLAY", "/tmp/gate")][..], Tour::UsageView("/tmp/gate".into())),
        ] {
            assert_eq!(tour(vars), Some(expected.clone()), "{vars:?}");
            let launch = Launch::for_tour(Some(&expected));
            assert_eq!(launch, Launch::Background, "{expected:?}");
            assert!(!launch.activates(), "{expected:?}: the app must not come to the front");
            assert!(launch.floats(), "{expected:?}: the window floats, not to be covered while captured");
            let options = launch.window_options(bounds());
            assert!(!options.focus, "{expected:?}: the window must not take the keys");
            assert!(options.show, "{expected:?}: the window is shown, to be captured by id");
        }
    }

    #[test]
    fn the_menu_bar_tour_comes_to_the_front() {
        let resident = tour(&[("ASM_RESIDENT_AUTOPLAY", "/tmp/gate")]);
        assert_eq!(resident, Some(Tour::Resident("/tmp/gate".into())));
        let launch = Launch::for_tour(resident.as_ref());
        assert_eq!(launch, Launch::Front);
        assert!(launch.activates());
        assert!(!launch.floats());
        assert!(launch.window_options(bounds()).focus);
    }

    #[test]
    fn the_first_tour_asked_for_wins_in_the_old_order() {
        // the order of the if chain `AppRoot::new` had before launch.rs; every pair, either way
        // round (the variables are a map, so which one is listed first does not matter)
        let order = [
            ("ASM_FAVORITES_AUTOPLAY", "1", Tour::Favorites),
            ("ASM_SPIKE_AUTOPLAY", "1", Tour::Spike),
            ("ASM_SEARCH_AUTOPLAY", "1", Tour::Search),
            ("ASM_DETAIL_AUTOPLAY", "1", Tour::Detail),
            ("ASM_COST_AUTOPLAY", "1", Tour::Cost),
            ("ASM_CODEX_AUTOPLAY", "1", Tour::Codex),
            ("ASM_AGY_AUTOPLAY", "read", Tour::AgyRead),
            ("ASM_USAGE_AUTOPLAY", "/u", Tour::Usage("/u".into())),
            ("ASM_RESIDENT_AUTOPLAY", "/r", Tour::Resident("/r".into())),
            ("ASM_USAGE_VIEW_AUTOPLAY", "/v", Tour::UsageView("/v".into())),
        ];
        for (i, (first, first_value, wins)) in order.iter().enumerate() {
            for (later, later_value, _) in &order[i + 1..] {
                assert_eq!(tour(&[(later, later_value), (first, first_value)]), Some(wins.clone()), "{first} with {later}");
            }
        }
        assert_eq!(tour(&[("ASM_USAGE_VIEW_AUTOPLAY", "/v"), ("ASM_AGY_AUTOPLAY", "1")]), Some(Tour::Agy));
        // an empty gate is skipped for the next one
        assert_eq!(tour(&[("ASM_USAGE_AUTOPLAY", ""), ("ASM_USAGE_VIEW_AUTOPLAY", "/v")]), Some(Tour::UsageView("/v".into())));
        // a tour without a gate still runs in the background when another one asks for the front
        let both = tour(&[("ASM_SEARCH_AUTOPLAY", "1"), ("ASM_RESIDENT_AUTOPLAY", "/r")]);
        assert_eq!(both, Some(Tour::Search));
        assert_eq!(Launch::for_tour(both.as_ref()), Launch::Background);
    }
}
