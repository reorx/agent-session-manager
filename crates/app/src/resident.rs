//! The menu bar item that keeps the app around once its window is closed: an icon and today's
//! cost in the menu bar (and how many prompt caches are about to expire), a menu with today's
//! numbers, the last scan, the sessions whose cache is still warm, Open Sessions, Open Usage,
//! Open Weekly Report (made and opened in the browser, the window left where it is), Scan Now,
//! the Friday Weekly Report Reminder switch and Quit. Closing the window only hides it (`AppRoot::close_requested`), so the store thread,
//! the automatic scans and everything on screen stay as they were.
//!
//! Neither GPUI nor gpui-component wraps `NSStatusItem`, so the item is built here with
//! `objc2-app-kit`. Its menu items' target (`MenuTarget`, a `define_class!` NSObject) only sends a
//! `ResidentCommand` into a channel; a GPUI task runs it. AppKit callbacks never touch GPUI's
//! `App`, which may be borrowed when they run. `install` runs in `main()` only: tests have no
//! `Resident` global, so nothing here runs under them (and the test window has no NSWindow).
//!
//! Hiding is `orderOut:` on the one window plus the Accessory activation policy (no Dock icon, not
//! in ⌘Tab); showing switches back to Regular, then GPUI activates the app and the window. Both
//! orders were tried 10/10 in the usage-p2-probe experiment. A click on Open Sessions and
//! opening the app again from Finder also ask for the front at once (`bring_forward`): GPUI's
//! activation alone was refused while a game was in front (usage-p2-accept).

use std::cell::{Cell, RefCell};
use std::time::Instant;

use agent_session_core::format::{fmt_tokens, fmt_usd};
use crate::usage_data::{UsageTotals, coverage_note};
use crate::reminder::{WarmMenu, title_with_expiring};
use async_channel::Sender;
use chrono::NaiveTime;
use gpui_kit::{App, Global, Window};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject, NSObjectProtocol, ProtocolObject, Sel};
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use agent_session_core::live::TerminalHint;
use objc2_app_kit::{
    NSControlStateValueOff, NSControlStateValueOn, NSApplication, NSApplicationActivationOptions, NSApplicationActivationPolicy, NSRunningApplication, NSCellImagePosition, NSImage, NSMenu, NSMenuDelegate, NSMenuItem, NSScreen, NSStatusBar, NSStatusItem,
    NSVariableStatusItemLength, NSView, NSWindow,
};
use objc2_foundation::{NSPoint, NSString};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

/// The SF Symbol in the menu bar; a template image, so it follows light and dark menu bars.
const SYMBOL: &str = "chart.bar.xaxis";
/// Lets macOS (and menu bar managers like Thaw) remember where the user put the item.
const AUTOSAVE_NAME: &str = "AgentSessionManagerToday";

/// What a menu item asks the app to do. A menu item's target sends it over a channel; a GPUI
/// task hands it to `AppRoot::on_resident_command`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ResidentCommand {
    /// The window, on the session table.
    OpenSessions,
    /// The window, on the Usage view.
    OpenUsage,
    /// The window as it was: the app opened again from Finder or Spotlight (not a menu item).
    Reopen,
    ScanNow,
    Quit,
    /// A session in the Warm Caches group (or a notification about it): its pane in herdr, else
    /// the session table with the session selected.
    GoToSession(String),
    /// The menu bar menu, as a click on the item would open it (a notification about several sessions).
    ShowMenu,
    /// The session table (`and N more`).
    OpenSessionsList,
    /// The system settings page of this app's notifications (`Notifications Off…`).
    OpenNotificationSettings,
    /// The menu closed: what changed while it was open can be shown.
    MenuClosed,
    /// Make a week's report and open it in the default browser, without bringing the window
    /// forward: `None` is the week under way (`Open Weekly Report`), a week is the one a Friday
    /// notification was about.
    OpenWeeklyReport(Option<String>),
    /// `Friday Weekly Report Reminder`: the switch of the Friday notification.
    ToggleWeeklyReminder,
}

/// The menu bar button's title, the menu's three read-only lines and whether Scan Now is
/// greyed out; `AppRoot::sync_resident` pushes it to the menu bar item when it changes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResidentView {
    pub title: String,
    pub today: String,
    pub tokens: String,
    pub scanned: String,
    pub scanning: bool,
    pub warm: WarmMenu,
    /// The check mark of `Friday Weekly Report Reminder`.
    pub weekly_reminder: bool,
    /// The weeks whose reports are being made (`2026-W50`, or `2026-W50, 2026-W49`).
    pub weekly_making: Option<String>,
}

impl ResidentView {
    /// `today`: `None` without a usage ledger (or before it was read). No cache reminders yet:
    /// `with_warm` adds them.
    pub fn new(today: Option<&UsageTotals>, scans: &ScanRecord, scanning: bool) -> Self {
        let cost = match today {
            // Codex's or agy's calls in it: an API estimate, marked when some are unpriced
            Some(t) if t.estimated() && t.coverage().complete_usd().is_none() => crate::usage_data::partial_cost(t.known_cost(), 1.0, |cost| title(Some(cost))),
            Some(t) if t.estimated() => title(Some(t.known_cost())),
            _ => title(today.map(|t| t.claude.cost.total())),
        };
        ResidentView {
            title: cost,
            today: menu_today(today),
            tokens: menu_tokens(today),
            scanned: menu_scanned(scanning, scans),
            scanning,
            warm: WarmMenu::default(),
            weekly_reminder: false,
            weekly_making: None,
        }
    }

    /// With the Friday reminder's switch as the user left it.
    pub fn with_weekly_reminder(mut self, on: bool) -> Self {
        self.weekly_reminder = on;
        self
    }

    /// With the weekly reports being made, in the order asked (a week asked plain and redacted is
    /// named once).
    /// The item's title says so (`$204 · Report…`): seen at once after a click on Open Weekly
    /// Report with the window closed, where no notification is sent for it (U1).
    pub fn with_weekly_making<'a>(mut self, weeks: impl IntoIterator<Item = &'a str>) -> Self {
        let mut named: Vec<&str> = Vec::new();
        for week in weeks {
            if !named.contains(&week) {
                named.push(week);
            }
        }
        if named.is_empty() {
            return self;
        }
        self.title = if self.title.is_empty() { MAKING_MARK.into() } else { format!("{} · {MAKING_MARK}", self.title) };
        self.weekly_making = Some(named.join(", "));
        self
    }
}

/// After the menu bar item's title while a weekly report is being made.
const MAKING_MARK: &str = "Report…";

/// The `Open Weekly Report` item's title: what it does, or what is being made.
pub fn open_weekly_title(view: &ResidentView) -> String {
    match &view.weekly_making {
        None => "Open Weekly Report".into(),
        Some(weeks) if weeks.contains(',') => format!("Making Weekly Reports {weeks}…"),
        Some(week) => format!("Making Weekly Report {week}…"),
    }
}

impl ResidentView {

    /// With the Warm Caches group, and the hour-long caches in their last ten minutes (`expiring`)
    /// counted after the cost: `$204 ⏳2`.
    pub fn with_warm(mut self, warm: &WarmMenu, expiring: usize) -> Self {
        self.title = title_with_expiring(&self.title, expiring);
        self.warm = warm.clone();
        self
    }
}

/// `$204`, `$1,204`: today's cost in whole dollars. Empty without a ledger: only the icon shows.
pub fn title(today_usd: Option<f64>) -> String {
    match today_usd {
        Some(usd) => format!("${}", thousands(usd.max(0.0).round() as u64)),
        None => String::new(),
    }
}

/// `1,234,567`
pub(crate) fn thousands(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (ix, digit) in digits.chars().enumerate() {
        if ix > 0 && (digits.len() - ix) % 3 == 0 {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

/// `Today  $203.69`, with ` (2 unpriced)` when the status bar has it too; `Today  —` without a
/// ledger.
pub fn menu_today(today: Option<&UsageTotals>) -> String {
    let Some(today) = today else { return "Today  —".into() };
    format!("Today  {}", today_cost(today))
}

pub fn today_cost(today: &UsageTotals) -> String {
    if today.estimated() {
        let amount = today.marked_cost(fmt_usd);
        let note = coverage_note(today.coverage());
        return if note.is_empty() { format!("{amount} (API estimate)") } else { format!("{amount} ({note})") };
    }
    let unpriced = match today.claude.unpriced_responses {
        0 => String::new(),
        n => format!(" ({n} unpriced)"),
    };
    format!("{}{unpriced}", fmt_usd(today.claude.cost.total()))
}

/// `In 492.7M · Out 2.4M`: In is every input token (uncached, cache writes, cache reads).
pub fn menu_tokens(today: Option<&UsageTotals>) -> String {
    match today {
        Some(today) => format!("In {} · Out {}", fmt_tokens(today.input()), fmt_tokens(today.output())),
        None => "In — · Out —".into(),
    }
}

/// How the scans went, for the menu's third line: when the last one went through, and how many
/// in a row since then failed or were skipped (the index or the ledger was locked by `asm`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ScanRecord {
    pub done_at: Option<NaiveTime>,
    pub failed_at: Option<NaiveTime>,
    pub failures: u32,
}

impl ScanRecord {
    pub fn done(&mut self, at: NaiveTime) {
        self.done_at = Some(at);
        self.failures = 0;
    }

    pub fn failed(&mut self, at: NaiveTime) {
        self.failed_at = Some(at);
        self.failures += 1;
    }
}

/// `Scanning…` while a scan runs; `Scan failed 16:13` once two scans in a row failed (one is
/// retried 10 minutes later anyway) or when none ever went through; else `Scanned 15:53`.
pub fn menu_scanned(scanning: bool, scans: &ScanRecord) -> String {
    let hm = |t: NaiveTime| t.format("%H:%M").to_string();
    if scanning {
        return "Scanning…".into();
    }
    match (scans.done_at, scans.failed_at) {
        (done, Some(failed)) if scans.failures >= 2 || (done.is_none() && scans.failures > 0) => format!("Scan failed {}", hm(failed)),
        (Some(done), _) => format!("Scanned {}", hm(done)),
        _ => "Scanned —".into(),
    }
}

pub struct TargetIvars {
    commands: Sender<ResidentCommand>,
    /// Between `menuWillOpen:` and `menuDidClose:`.
    menu_open: Cell<bool>,
    /// When it opened: the log says how long it stayed open (an autoplay menu closed at once
    /// while a game was in front, usage-p2-accept).
    opened_at: Cell<Option<Instant>>,
    /// Where `popUp:` puts the menu (AppKit screen coordinates, the menu's top-left corner).
    pop_up_at: Cell<NSPoint>,
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements and MenuTarget does not implement Drop.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "AsmMenuTarget"]
    #[ivars = TargetIvars]
    pub struct MenuTarget;

    impl MenuTarget {
        #[unsafe(method(openSessions:))]
        fn open_sessions(&self, _sender: Option<&AnyObject>) {
            // now, while the click is the latest thing the user did (`bring_forward`)
            bring_forward();
            self.send(ResidentCommand::OpenSessions);
        }

        #[unsafe(method(openUsage:))]
        fn open_usage(&self, _sender: Option<&AnyObject>) {
            bring_forward();
            self.send(ResidentCommand::OpenUsage);
        }

        /// Not `bring_forward`: the report opens in the browser, the window stays where it is.
        #[unsafe(method(openWeeklyReport:))]
        fn open_weekly_report(&self, _sender: Option<&AnyObject>) {
            self.send(ResidentCommand::OpenWeeklyReport(None));
        }

        #[unsafe(method(toggleWeeklyReminder:))]
        fn toggle_weekly_reminder(&self, _sender: Option<&AnyObject>) {
            self.send(ResidentCommand::ToggleWeeklyReminder);
        }

        #[unsafe(method(scanNow:))]
        fn scan_now(&self, _sender: Option<&AnyObject>) {
            self.send(ResidentCommand::ScanNow);
        }

        #[unsafe(method(quit:))]
        fn quit(&self, _sender: Option<&AnyObject>) {
            self.send(ResidentCommand::Quit);
        }

        /// A row of the Warm Caches group: its `representedObject` is the session id and its
        /// `tag` says whether herdr has the session's pane (1) or not (0).
        #[unsafe(method(goToSession:))]
        fn go_to_session(&self, sender: Option<&AnyObject>) {
            let Some(item) = sender.and_then(|s| s.downcast_ref::<NSMenuItem>()) else { return };
            let Some(id) = item.representedObject().and_then(|o| o.downcast_ref::<NSString>().map(|s| s.to_string())) else { return };
            // not in herdr: our own window is what comes forward, now, while the click is fresh. In
            // herdr the terminal comes forward instead, once herdr has switched panes
            if item.tag() == 0 {
                bring_forward();
            }
            self.send(ResidentCommand::GoToSession(id));
        }

        #[unsafe(method(openSessionsList:))]
        fn open_sessions_list(&self, _sender: Option<&AnyObject>) {
            bring_forward();
            self.send(ResidentCommand::OpenSessionsList);
        }

        #[unsafe(method(openNotificationSettings:))]
        fn open_notification_settings(&self, _sender: Option<&AnyObject>) {
            self.send(ResidentCommand::OpenNotificationSettings);
        }

        /// The autoplay's stand-in for a click on the menu bar item (`Resident::pop_up_later`):
        /// menu tracking is a nested run loop, so this runs from the run loop, never inside a
        /// GPUI update.
        #[unsafe(method(popUp:))]
        fn pop_up(&self, menu: &NSMenu) {
            menu.popUpMenuPositioningItem_atLocation_inView(None, self.ivars().pop_up_at.get(), None);
        }
    }

    unsafe impl NSObjectProtocol for MenuTarget {}

    unsafe impl NSMenuDelegate for MenuTarget {
        #[unsafe(method(menuWillOpen:))]
        fn menu_will_open(&self, _menu: &NSMenu) {
            self.ivars().menu_open.set(true);
            self.ivars().opened_at.set(Some(Instant::now()));
            println!("menu bar: menu open");
        }

        #[unsafe(method(menuDidClose:))]
        fn menu_did_close(&self, _menu: &NSMenu) {
            self.ivars().menu_open.set(false);
            let open_for = self.ivars().opened_at.take().map_or(0.0, |at| at.elapsed().as_secs_f64());
            println!("menu bar: menu closed (open {open_for:.2} s)");
            self.send(ResidentCommand::MenuClosed);
        }
    }
);

impl MenuTarget {
    fn new(mtm: MainThreadMarker, commands: Sender<ResidentCommand>) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(TargetIvars { commands, menu_open: Cell::new(false), opened_at: Cell::new(None), pop_up_at: Cell::new(NSPoint::new(0.0, 0.0)) });
        // SAFETY: NSObject's designated initializer.
        unsafe { msg_send![super(this), init] }
    }

    /// AppKit sends the action after the menu closed (`menuDidClose:` first), so whatever the
    /// command does, no menu is tracking by then.
    fn send(&self, command: ResidentCommand) {
        // unbounded: fails only once the app's task is gone, and then nobody is left to tell
        let _ = self.ivars().commands.try_send(command);
    }
}

/// The menu bar item and its menu, for the life of the app (a GPUI global, like `Updater`).
pub struct Resident {
    /// Released, the item leaves the menu bar.
    item: Retained<NSStatusItem>,
    menu: Retained<NSMenu>,
    today: Retained<NSMenuItem>,
    tokens: Retained<NSMenuItem>,
    scanned: Retained<NSMenuItem>,
    open_sessions: Retained<NSMenuItem>,
    open_usage: Retained<NSMenuItem>,
    open_weekly: Retained<NSMenuItem>,
    scan_now: Retained<NSMenuItem>,
    weekly_reminder: Retained<NSMenuItem>,
    quit: Retained<NSMenuItem>,
    warm: WarmItems,
    /// What the Warm Caches group should show; it is applied once no menu is open, so that rows
    /// do not change under the pointer.
    warm_wanted: RefCell<WarmMenu>,
    warm_shown: RefCell<Option<WarmMenu>>,
    /// Menu items hold their target and the menu its delegate weakly: this keeps it alive.
    target: Retained<MenuTarget>,
}

/// The Warm Caches group: a fixed set of items between the scan line and the first separator,
/// shown, hidden and retitled as the sessions change (never added or removed, so a menu that
/// is open keeps its shape).
struct WarmItems {
    rows: Vec<Retained<NSMenuItem>>,
    more: Retained<NSMenuItem>,
    empty: Retained<NSMenuItem>,
    notifications_off: Retained<NSMenuItem>,
}

impl Global for Resident {}

/// Puts the item into the menu bar and stores the `Resident` global. Menu items send their
/// commands to `commands`.
pub fn install(cx: &mut App, commands: Sender<ResidentCommand>) {
    let mtm = MainThreadMarker::new().expect("resident::install runs on the main thread");
    let target = MenuTarget::new(mtm, commands);

    let item = NSStatusBar::systemStatusBar().statusItemWithLength(NSVariableStatusItemLength);
    item.setAutosaveName(Some(&NSString::from_str(AUTOSAVE_NAME)));
    if let Some(button) = item.button(mtm) {
        match NSImage::imageWithSystemSymbolName_accessibilityDescription(&NSString::from_str(SYMBOL), Some(&NSString::from_str("Agent Session Manager"))) {
            Some(image) => {
                image.setTemplate(true);
                button.setImage(Some(&image));
            }
            None => eprintln!("menu bar: no system symbol {SYMBOL}"),
        }
        button.setImagePosition(NSCellImagePosition::ImageLeading);
        button.setTitle(&NSString::from_str(""));
    }

    let menu = NSMenu::new(mtm);
    // otherwise AppKit enables every item with a target and `setEnabled` does nothing
    menu.setAutoenablesItems(false);
    let view = ResidentView::new(None, &ScanRecord::default(), true);
    let today = info_item(mtm, &view.today);
    let tokens = info_item(mtm, &view.tokens);
    let scanned = info_item(mtm, &view.scanned);
    let warm = WarmItems {
        rows: (0..crate::reminder::MENU_ROWS).map(|_| hidden(action_item(mtm, "", sel!(goToSession:), &target))).collect(),
        more: hidden(action_item(mtm, "and 0 more", sel!(openSessionsList:), &target)),
        empty: info_item(mtm, "No warm caches"),
        notifications_off: hidden(action_item(mtm, "Notifications Off…", sel!(openNotificationSettings:), &target)),
    };
    let open_sessions = action_item(mtm, "Open Sessions", sel!(openSessions:), &target);
    let open_usage = action_item(mtm, "Open Usage", sel!(openUsage:), &target);
    let open_weekly = action_item(mtm, "Open Weekly Report", sel!(openWeeklyReport:), &target);
    let scan_now = action_item(mtm, "Scan Now", sel!(scanNow:), &target);
    let weekly_reminder = action_item(mtm, "Friday Weekly Report Reminder", sel!(toggleWeeklyReminder:), &target);
    let quit = action_item(mtm, "Quit Agent Session Manager", sel!(quit:), &target);
    let mut entries = vec![today.clone(), tokens.clone(), scanned.clone(), NSMenuItem::separatorItem(mtm), info_item(mtm, "Warm Caches")];
    entries.extend(warm.rows.iter().cloned());
    entries.extend([warm.more.clone(), warm.empty.clone(), warm.notifications_off.clone(), NSMenuItem::separatorItem(mtm)]);
    entries.extend([open_sessions.clone(), open_usage.clone(), open_weekly.clone(), scan_now.clone(), NSMenuItem::separatorItem(mtm)]);
    entries.extend([weekly_reminder.clone(), NSMenuItem::separatorItem(mtm), quit.clone()]);
    for entry in entries {
        menu.addItem(&entry);
    }
    menu.setDelegate(Some(ProtocolObject::from_ref(&*target)));
    item.setMenu(Some(&menu));
    cx.set_global(Resident {
        item,
        menu,
        today,
        tokens,
        scanned,
        open_sessions,
        open_usage,
        open_weekly,
        scan_now,
        weekly_reminder,
        quit,
        warm,
        warm_wanted: RefCell::new(WarmMenu::default()),
        warm_shown: RefCell::new(None),
        target,
    });
}

fn hidden(item: Retained<NSMenuItem>) -> Retained<NSMenuItem> {
    item.setHidden(true);
    item
}

/// A read-only line: greyed out, does nothing.
fn info_item(mtm: MainThreadMarker, title: &str) -> Retained<NSMenuItem> {
    // SAFETY: no action selector.
    let item = unsafe { NSMenuItem::initWithTitle_action_keyEquivalent(NSMenuItem::alloc(mtm), &NSString::from_str(title), None, &NSString::from_str("")) };
    item.setEnabled(false);
    item
}

fn action_item(mtm: MainThreadMarker, title: &str, action: Sel, target: &MenuTarget) -> Retained<NSMenuItem> {
    // SAFETY: `action` is one of MenuTarget's methods, which take the sender as their argument.
    let item = unsafe { NSMenuItem::initWithTitle_action_keyEquivalent(NSMenuItem::alloc(mtm), &NSString::from_str(title), Some(action), &NSString::from_str("")) };
    let target: &AnyObject = target;
    // SAFETY: the target responds to `action`; `Resident` keeps it alive as long as the item.
    unsafe { item.setTarget(Some(target)) };
    item
}

impl Resident {
    /// Takes effect at once, also while the menu is open.
    pub fn update(&self, view: &ResidentView) {
        let mtm = MainThreadMarker::from(&*self.target);
        if let Some(button) = self.item.button(mtm) {
            button.setTitle(&NSString::from_str(&view.title));
        }
        self.today.setTitle(&NSString::from_str(&view.today));
        self.tokens.setTitle(&NSString::from_str(&view.tokens));
        self.scanned.setTitle(&NSString::from_str(&view.scanned));
        self.scan_now.setEnabled(!view.scanning);
        self.weekly_reminder.setState(if view.weekly_reminder { NSControlStateValueOn } else { NSControlStateValueOff });
        // still clickable while a report is made: another click on the same week asks for nothing
        self.open_weekly.setTitle(&NSString::from_str(&open_weekly_title(view)));
        *self.warm_wanted.borrow_mut() = view.warm.clone();
        self.flush_warm();
    }

    /// Shows the Warm Caches group as wanted, unless a menu is open: then the menu closing asks
    /// again (`ResidentCommand::MenuClosed`).
    pub fn flush_warm(&self) {
        if self.menu_open() {
            return;
        }
        let wanted = self.warm_wanted.borrow();
        if self.warm_shown.borrow().as_ref() == Some(&*wanted) {
            return;
        }
        let items = &self.warm;
        for (ix, item) in items.rows.iter().enumerate() {
            match wanted.rows.get(ix) {
                Some(row) => {
                    item.setTitle(&NSString::from_str(&row.text));
                    let id = NSString::from_str(&row.session_id);
                    let id: &AnyObject = &id;
                    // SAFETY: representedObject is any object; the item retains it.
                    unsafe { item.setRepresentedObject(Some(id)) };
                    item.setTag(isize::from(row.in_herdr));
                    item.setHidden(false);
                }
                None => item.setHidden(true),
            }
        }
        items.more.setTitle(&NSString::from_str(&wanted.more_label()));
        items.more.setHidden(wanted.more == 0);
        items.empty.setHidden(!wanted.rows.is_empty());
        items.notifications_off.setHidden(!wanted.notifications_off);
        *self.warm_shown.borrow_mut() = Some(wanted.clone());
    }

    /// Takes this one window off screen (`NSApp hide:` would hide the whole app, Sparkle's
    /// windows too) and the app out of the Dock and ⌘Tab.
    pub fn hide(&self, window: &Window) {
        match ns_window(window) {
            Some(ns_window) => ns_window.orderOut(None),
            None => eprintln!("menu bar: no NSWindow behind the window"),
        }
        self.set_dock_icon(false);
    }

    /// The Dock icon (and the app's menu bar, ⌘Tab) back; the caller then activates the app and
    /// the window. Before the activation, or the menu bar may not come back.
    pub fn show(&self) {
        self.set_dock_icon(true);
    }

    /// The Dock icon away again while the window is hidden, after a click on a notification
    /// (`AppRoot::keep_dock_icon_off`). Logs the policy as the app has it and as the system has
    /// it (`NSRunningApplication`), for the next run on a real Mac: which of the two the click
    /// changed is not known (M5). When only the system's changed, setting the app's own value
    /// again would do nothing (AppKit answers NO), so it goes through Regular first.
    pub fn dock_icon_off_again(&self, when: &str) {
        let mtm = MainThreadMarker::from(&*self.target);
        let app = NSApplication::sharedApplication(mtm);
        let ours = app.activationPolicy();
        let system = NSRunningApplication::currentApplication().activationPolicy();
        println!("dock icon: {when}, window hidden · app {ours:?} · system {system:?}");
        if ours == NSApplicationActivationPolicy::Accessory && system != NSApplicationActivationPolicy::Accessory {
            set_policy(&app, NSApplicationActivationPolicy::Regular);
        }
        set_policy(&app, NSApplicationActivationPolicy::Accessory);
    }

    fn set_dock_icon(&self, visible: bool) {
        let mtm = MainThreadMarker::from(&*self.target);
        let policy = if visible { NSApplicationActivationPolicy::Regular } else { NSApplicationActivationPolicy::Accessory };
        set_policy(&NSApplication::sharedApplication(mtm), policy);
    }

    pub fn menu_open(&self) -> bool {
        self.target.ivars().menu_open.get()
    }

    /// Autoplay: open the menu with its top-left corner at `at`, in points from the top-left of
    /// the main screen (cliclick's coordinates), as a click on the item would; by default near
    /// the right end of the menu bar. A menu bar manager may keep the item itself off screen
    /// (Thaw does), so the menu does not open at the item. Runs once the current GPUI update is
    /// over (`performSelector:withObject:afterDelay:`). Returns where it opens.
    pub fn pop_up_later(&self, at: Option<(f64, f64)>) -> (f64, f64) {
        let mtm = MainThreadMarker::from(&*self.target);
        let screen = NSScreen::screens(mtm).firstObject().map(|screen| screen.frame().size);
        let (width, height) = screen.map_or((1440.0, 900.0), |size| (size.width, size.height));
        let (x, y) = at.unwrap_or((width - 420.0, 30.0));
        self.target.ivars().pop_up_at.set(NSPoint::new(x, height - y));
        let menu: &AnyObject = &self.menu;
        // SAFETY: NSObject's performSelector:withObject:afterDelay:; popUp: takes the menu.
        unsafe {
            let _: () = msg_send![&*self.target, performSelector: sel!(popUp:), withObject: menu, afterDelay: 0.0f64];
        }
        (x, y)
    }

    /// Autoplay: close the open menu without choosing anything.
    pub fn close_menu(&self) {
        self.menu.cancelTracking();
    }

    /// Autoplay: what a click on a menu item does (the target sends the command).
    pub fn perform(&self, command: ResidentCommand) {
        let item = match command {
            ResidentCommand::OpenSessions => &self.open_sessions,
            ResidentCommand::OpenUsage => &self.open_usage,
            ResidentCommand::OpenWeeklyReport(None) => &self.open_weekly,
            ResidentCommand::ToggleWeeklyReminder => &self.weekly_reminder,
            ResidentCommand::ScanNow => &self.scan_now,
            ResidentCommand::Quit => &self.quit,
            ResidentCommand::OpenSessionsList => &self.warm.more,
            ResidentCommand::OpenNotificationSettings => &self.warm.notifications_off,
            ResidentCommand::GoToSession(id) => match self.warm.rows.iter().find(|row| row.representedObject().and_then(|o| o.downcast_ref::<NSString>().map(|s| s.to_string())).as_deref() == Some(id.as_str())) {
                Some(row) => row,
                None => return,
            },
            // not menu items
            ResidentCommand::Reopen | ResidentCommand::ShowMenu | ResidentCommand::MenuClosed | ResidentCommand::OpenWeeklyReport(Some(_)) => return,
        };
        let index = self.menu.indexOfItem(item);
        if index >= 0 {
            self.menu.performActionForItemAtIndex(index);
        }
    }
}

/// The app to the front for something the user just asked for: a click on Open Sessions, or
/// opening the app again from Finder (`main()`'s `on_reopen`). Runs right there in the AppKit
/// callback, while the request is fresh: since macOS 14 activation is cooperative, and
/// `NSApp.activate()` is honoured after the user's own input (usage-p2-probe: 1/1 after a real
/// click, 0/4 from a timer). GPUI's `cx.activate(true)` (`activateIgnoringOtherApps:`), which
/// `AppRoot::show_window` still calls next, works without a click while a terminal is in front
/// but was refused while a game was (usage-p2-accept, 3 of 3). The Dock icon comes back first,
/// as in `Resident::show`, so that the activation brings the app's menu bar along.
pub fn bring_forward() {
    let Some(mtm) = MainThreadMarker::new() else { return };
    let app = NSApplication::sharedApplication(mtm);
    let was_active = app.isActive();
    set_policy(&app, NSApplicationActivationPolicy::Regular);
    app.activate();
    println!("window: bring forward (active before: {was_active})");
}

/// Brings the terminal application herdr runs in to the front, after herdr switched panes. The
/// click that asked for it was this app's, and macOS lets the app that got the user's input
/// pass the front on. `false` when no such application runs.
pub fn activate_terminal(hint: &TerminalHint) -> bool {
    let app = match hint {
        TerminalHint::Pid(pid) => NSRunningApplication::runningApplicationWithProcessIdentifier(*pid as i32),
        TerminalHint::Bundle(id) => NSRunningApplication::runningApplicationsWithBundleIdentifier(&NSString::from_str(id)).firstObject(),
    };
    let Some(app) = app else { return false };
    let done = app.activateWithOptions(NSApplicationActivationOptions::ActivateAllWindows);
    println!("menu bar: activate terminal {hint:?} → {done}");
    done
}

fn set_policy(app: &NSApplication, policy: NSApplicationActivationPolicy) {
    // AppKit answers NO when asked for the policy it already has
    if app.activationPolicy() != policy && !app.setActivationPolicy(policy) {
        eprintln!("menu bar: activation policy {policy:?} refused");
    }
}

/// The NSWindow behind a GPUI window: GPUI's AppKit handle is its content view.
pub(crate) fn ns_window(window: &Window) -> Option<Retained<NSWindow>> {
    // fully qualified: GPUI's own `Window::window_handle()` (an AnyWindowHandle) shadows it
    let handle = HasWindowHandle::window_handle(window).ok()?;
    let RawWindowHandle::AppKit(appkit) = handle.as_raw() else { return None };
    // SAFETY: the handle's view is GPUI's content view, alive as long as `window` is.
    let view: &NSView = unsafe { appkit.ns_view.cast::<NSView>().as_ref() };
    view.window()
}

#[cfg(test)]
mod tests {
    use core::prelude::v1::test;

    use agent_session_core::model::Tokens;
    use agent_session_core::pricing::CostLines;

    use super::*;

    fn at(h: u32, m: u32) -> NaiveTime {
        NaiveTime::from_hms_opt(h, m, 0).unwrap()
    }

    fn today(cost: f64, unpriced: u64) -> UsageTotals {
        agent_session_core::usage::Totals {
            responses: 812,
            tokens: Tokens { input: 1_200_000, cache_write_5m: 0, cache_write_1h: 7_500_000, cache_read: 484_000_000, output: 2_400_000, web_search: 0 },
            cost: CostLines { input: cost, ..Default::default() },
            unpriced_responses: unpriced,
        }.into()
    }

    #[test]
    fn the_title_is_todays_cost_rounded_to_dollars() {
        assert_eq!(title(Some(203.69)), "$204");
        assert_eq!(title(Some(0.4)), "$0");
        assert_eq!(title(Some(0.0)), "$0");
        assert_eq!(title(Some(999.5)), "$1,000");
        assert_eq!(title(Some(1203.5)), "$1,204");
        assert_eq!(title(Some(1_234_567.2)), "$1,234,567");
        assert_eq!(title(None), "", "without a ledger only the icon shows");
    }

    #[test]
    fn the_menu_lines_show_cost_tokens_and_the_last_scan() {
        let paid = today(203.69, 0);
        assert_eq!(menu_today(Some(&paid)), "Today  $203.69");
        assert_eq!(menu_today(Some(&today(203.69, 2))), "Today  $203.69 (2 unpriced)", "like the status bar");
        assert_eq!(ResidentView::new(Some(&today(203.69, 2)), &ScanRecord::default(), false).title, "$204");
        assert_eq!(menu_today(Some(&today(0.0, 812))), "Today  $0.00 (812 unpriced)");
        assert_eq!(menu_tokens(Some(&paid)), "In 492.7M · Out 2.4M");
        assert_eq!(menu_today(None), "Today  —");
        assert_eq!(menu_tokens(None), "In — · Out —");

        let mut scans = ScanRecord::default();
        assert_eq!(menu_scanned(true, &scans), "Scanning…", "the start-up scan");
        scans.done(at(15, 53));
        assert_eq!(menu_scanned(false, &scans), "Scanned 15:53");
        assert_eq!(menu_scanned(true, &scans), "Scanning…");
        // asm held the index once: the next scan tries again, nothing to tell
        scans.failed(at(16, 3));
        assert_eq!(menu_scanned(false, &scans), "Scanned 15:53");
        scans.failed(at(16, 13));
        assert_eq!(menu_scanned(false, &scans), "Scan failed 16:13", "two in a row");
        assert_eq!(menu_scanned(true, &scans), "Scanning…");
        scans.done(at(16, 23));
        assert_eq!(menu_scanned(false, &scans), "Scanned 16:23", "one that goes through clears the failures");
    }

    #[test]
    fn a_first_scan_that_fails_says_so_at_once() {
        let mut scans = ScanRecord::default();
        assert_eq!(menu_scanned(false, &scans), "Scanned —");
        scans.failed(at(9, 5));
        assert_eq!(menu_scanned(false, &scans), "Scan failed 09:05", "nothing ever went through");
    }

    #[test]
    fn the_view_greys_scan_now_while_scanning_and_shows_only_the_icon_without_a_ledger() {
        let mut scans = ScanRecord::default();
        scans.done(at(15, 53));
        let view = ResidentView::new(Some(&today(203.69, 0)), &scans, false);
        assert_eq!(view, ResidentView { title: "$204".into(), today: "Today  $203.69".into(), tokens: "In 492.7M · Out 2.4M".into(), scanned: "Scanned 15:53".into(), scanning: false, warm: WarmMenu::default(), weekly_reminder: false, weekly_making: None });
        let on = view.clone().with_weekly_reminder(true);
        assert!(on.weekly_reminder);
        assert_ne!(on, view, "the switch changes the view, so the menu's check mark is pushed again");
        assert_eq!(ResidentView { weekly_reminder: false, ..on }, view, "and nothing else");
        let scanning = ResidentView::new(Some(&today(203.69, 0)), &scans, true);
        assert!(scanning.scanning);
        assert_eq!(scanning.scanned, "Scanning…");
        let no_ledger = ResidentView::new(None, &scans, false);
        assert_eq!((no_ledger.title.as_str(), no_ledger.today.as_str()), ("", "Today  —"));
    }

    /// U1: a report asked for from the menu bar with the window closed shows as being made on the
    /// item itself (no notification), and in its menu; it goes when the answer comes.
    #[test]
    fn a_report_being_made_shows_on_the_menu_bar_item_and_in_its_menu() {
        let mut scans = ScanRecord::default();
        scans.done(at(15, 53));
        let view = ResidentView::new(Some(&today(203.69, 0)), &scans, false);
        assert_eq!(open_weekly_title(&view), "Open Weekly Report");
        let making = view.clone().with_weekly_making(["2026-W50"]);
        assert_eq!(making.title, "$204 · Report…");
        assert_eq!(making.weekly_making.as_deref(), Some("2026-W50"));
        assert_eq!(open_weekly_title(&making), "Making Weekly Report 2026-W50…");
        // plain and redacted of one week are one week; two weeks are both named
        let two = view.clone().with_weekly_making(["2026-W50", "2026-W49", "2026-W50"]);
        assert_eq!(open_weekly_title(&two), "Making Weekly Reports 2026-W50, 2026-W49…");
        assert_eq!(view.clone().with_weekly_making([]), view, "nothing being made changes nothing");
        // after the expiring caches, and alone without a ledger
        let warm = ResidentView::new(Some(&today(203.69, 0)), &scans, false).with_warm(&WarmMenu::default(), 2).with_weekly_making(["2026-W50"]);
        assert_eq!(warm.title, "$204 ⏳2 · Report…");
        assert_eq!(ResidentView::new(None, &scans, false).with_weekly_making(["2026-W50"]).title, "Report…");
    }

    #[test]
    fn expiring_caches_are_counted_after_the_cost_and_listed_in_the_menu() {
        use crate::reminder::MenuRow;
        let scans = ScanRecord::default();
        let warm = WarmMenu {
            rows: vec![MenuRow { session_id: "a".into(), text: "⏳ alpha · Fix  8m · 152k".into(), in_herdr: true }],
            more: 0,
            notifications_off: false,
        };
        let view = ResidentView::new(Some(&today(203.69, 0)), &scans, false).with_warm(&warm, 2);
        assert_eq!(view.title, "$204 ⏳2");
        assert_eq!(view.warm, warm);
        // the other writings of the cost are kept
        let partial = ResidentView::new(Some(&today(0.0, 812)), &scans, false).with_warm(&warm, 1);
        assert!(partial.title.ends_with(" ⏳1"), "{}", partial.title);
        // no cost to show: the count alone
        let none = ResidentView::new(None, &scans, false).with_warm(&warm, 3);
        assert_eq!(none.title, "⏳3");
        // none expiring: the title is as before, the list still shows
        let quiet = ResidentView::new(Some(&today(203.69, 0)), &scans, false).with_warm(&warm, 0);
        assert_eq!(quiet.title, "$204");
        assert_eq!(quiet.warm.rows.len(), 1);
    }

    #[test]
    fn refused_notifications_change_the_menu_not_the_title_or_the_rows() {
        let scans = ScanRecord::default();
        let on = WarmMenu { notifications_off: false, ..Default::default() };
        let off = WarmMenu { notifications_off: true, ..Default::default() };
        let (a, b) = (ResidentView::new(None, &scans, false).with_warm(&on, 1), ResidentView::new(None, &scans, false).with_warm(&off, 1));
        assert_eq!(a.title, b.title);
        assert_ne!(a, b, "the view differs, so the menu is pushed again");
        assert!(b.warm.notifications_off);
    }
}
