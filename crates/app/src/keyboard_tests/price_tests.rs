use super::*;
use agent_session_core::prices::Outcome;
use gpui_kit::MenuItem;

#[gpui_kit::test]
fn update_prices_works_without_sparkle_and_returns_focus_to_the_current_view(cx: &mut TestAppContext) {
    let h = launch(cx);
    let (tx, rx) = std::sync::mpsc::channel();
    h.app.update(cx, |app, _| assert!(app.prices.tx.replace(tx).is_none()));
    for (i, (outcome, expected)) in [
        (Outcome::Changed { added: vec!["claude-new".into()], changed: vec![] }, "Price added for claude-new"),
        (Outcome::UpToDate, "Model prices are up to date"),
        (Outcome::Missing { models: vec!["unknown".into()] }, "No published price yet for unknown"),
        (Outcome::Failed { reason: "timeout".into() }, "Couldn't update model prices: timeout"),
    ].into_iter().enumerate() {
        if i == 2 { press(cx, &h, "ctrl-2"); }
        if i == 0 { press(cx, &h, "cmd-f"); }
        let action = crate::app_menu_items(i % 2 == 1).into_iter().find_map(|item| match item {
            MenuItem::Action { name, action, .. } if name == "Update Model Prices" => Some(action),
            _ => None,
        }).unwrap();
        in_window(cx, &h, |window, cx| window.dispatch_action(action, cx));
        cx.run_until_parked();
        assert!(rx.try_recv().unwrap().forced);
        in_window(cx, &h, |window, cx| h.app.update(cx, |app, cx| {
            app.finish_prices(outcome, window, cx);
            assert_eq!(app.notices.last().unwrap().as_ref(), expected);
        }));
        assert_eq!(view_focus(cx, &h), (i >= 2, i < 2));
    }
}
