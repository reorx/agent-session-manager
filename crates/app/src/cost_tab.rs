//! Detail panel, Cost tab: the selected session's main model with its prices, what each kind
//! of token cost, and the same calls priced as another main model (`cost::compare`). The model
//! picked here also prices the whole table in the status bar while the tab is open.

use std::collections::BTreeSet;
use std::sync::Arc;
use agent_session_core::model::Provider;
use agent_session_core::pricing::{self, Overlay, PriceSource};
use std::time::Duration;

use agent_session_core::cost::{AgyComparison, CodexComparison, Comparison, agy_call_cost, compare, compare_agy, compare_codex};
use agent_session_core::format::{fmt_change, fmt_tokens, fmt_usd};
use agent_session_core::model::{AgyCall, CodexCall, CodexSessionCost, CodexTotals, CostCoverage, SessionId};
use agent_session_core::pricing::{CURRENT_MODELS, EARLIER_MODELS, GEMINI_MODELS, LONG_PROMPT, OPENAI_MODELS, ModelPrice, agy_price, display_name, price};
use gpui_kit::component::menu::{DropdownMenu, PopupMenu};
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::table::ColumnSort;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::*;

use crate::AppRoot;
use crate::detail::DetailTab;
use crate::model::{MainView, SessionRow};
use crate::store::{ReadLane, StoreRequest};
use crate::style::{self, FluentBuilder};
use crate::toolbar::{menu_item, trigger};
use crate::resident::thousands;
use crate::usage_data::{calls_word, count_calls};

/// What a session is compared with until another model is picked.
pub const DEFAULT_COMPARE_MODEL: &str = "claude-fable-5-2";
pub const DEFAULT_CODEX_COMPARE_MODEL: &str = "gpt-6.2-sol";
/// An agy conversation's comparison until another model is picked: Gemini's cheaper everyday
/// model beside agy's default Neon.
pub const DEFAULT_AGY_COMPARE_MODEL: &str = "gemini-3.8-flash";

pub struct CodexCostRead {
    id: SessionId,
    seq: u64,
    result: Option<Result<CodexCostData, String>>,
}

struct CodexCostData {
    calls: Vec<CodexCall>,
    usage: CodexSessionCost,
    comparison: Option<CodexComparison>,
}

/// The calls an agy row counts (`StoreRequest::AgyCost`), read for its Cost tab.
pub struct AgyCostRead {
    id: SessionId,
    seq: u64,
    result: Option<Result<AgyCostData, String>>,
}

struct AgyCostData {
    calls: Vec<AgyCall>,
    comparison: Option<AgyComparison>,
}

/// One model of an agy row's calls, as it ran (effort level and all).
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct AgyModelCost {
    pub model: Option<String>,
    pub responses: u64,
    pub input: u64,
    pub cache_read: u64,
    pub output: u64,
    pub cost: CostCoverage,
}

/// An agy row's calls by model, the costliest first (an unpriced one last), and their coverage.
pub(crate) fn agy_models(calls: &[AgyCall]) -> (CostCoverage, Vec<AgyModelCost>) {
    let mut total = CostCoverage::default();
    let mut models: Vec<AgyModelCost> = Vec::new();
    for call in calls {
        let usd = agy_call_cost(call);
        let coverage = CostCoverage { estimated_usd: usd, complete: u64::from(usd.is_some()), partial: 0, unknown: u64::from(usd.is_none()) };
        total.add(coverage);
        let ix = match models.iter().position(|m| m.model == call.model) {
            Some(ix) => ix,
            None => {
                models.push(AgyModelCost { model: call.model.clone(), ..Default::default() });
                models.len() - 1
            }
        };
        let m = &mut models[ix];
        m.responses += 1;
        (m.input, m.cache_read, m.output) = (m.input + call.input, m.cache_read + call.cache_read, m.output + call.output);
        m.cost.add(coverage);
    }
    models.sort_by(|a, b| b.cost.estimated_usd.unwrap_or(-1.0).total_cmp(&a.cost.estimated_usd.unwrap_or(-1.0)).then(b.responses.cmp(&a.responses)));
    (total, models)
}

/// `3 calls · in 202k · out 5k · cache read 180k · hit 89.1%`: In is uncached + cache read.
pub(crate) fn agy_tokens_line(m: &AgyModelCost) -> String {
    crate::usage_data::codex_tokens_line(m.responses, m.input + m.cache_read, m.output, m.cache_read, 0)
}

#[cfg(test)]
impl AgyCostRead {
    pub fn comparison(&self) -> Option<&AgyComparison> {
        self.result.as_ref()?.as_ref().ok()?.comparison.as_ref()
    }

    pub fn calls(&self) -> Option<&[AgyCall]> {
        self.result.as_ref()?.as_ref().ok().map(|data| &data.calls[..])
    }
}

#[cfg(test)]
impl CodexCostRead {
    pub fn comparison(&self) -> Option<&CodexComparison> {
        self.result.as_ref()?.as_ref().ok()?.comparison.as_ref()
    }

    pub fn usage(&self) -> Option<&CodexSessionCost> {
        self.result.as_ref()?.as_ref().ok().map(|data| &data.usage)
    }
}

const TOKENS_W: f32 = 64.;
const USD_W: f32 = 86.;
const CHANGE_W: f32 = 56.;

/// `$4.00`, `$0.20`, `$0.125`: per-MTok rates keep a third decimal when they have one.
fn fmt_rate(usd: f64) -> String {
    let text = format!("{usd:.3}");
    format!("${}", text.strip_suffix('0').unwrap_or(&text))
}

/// `Input $4.00 · Output $20.00 · …` per million tokens.
fn rates(p: &ModelPrice) -> String {
    format!(
        "Input {} · Output {} · Cache write {} / {} (1h) · Cache read {} per MTok",
        fmt_rate(p.input),
        fmt_rate(p.output),
        fmt_rate(p.cache_write_5m()),
        fmt_rate(p.cache_write_1h()),
        fmt_rate(p.cache_read),
    )
}

/// `$8 / $40`: the hint beside a model in the Compare with menu.
fn menu_rates(p: &ModelPrice) -> String {
    let short = |usd: f64| if usd.fract() == 0.0 { format!("${usd:.0}") } else { fmt_rate(usd) };
    format!("{} / {}", short(p.input), short(p.output))
}

fn change_color(from: f64, to: f64) -> Hsla {
    if from <= 0.0 || (to - from).abs() / from < 0.005 {
        style::text_secondary()
    } else if to > from {
        style::cost_up()
    } else {
        style::cost_down()
    }
}

fn section_label(text: &'static str) -> Div {
    div().text_size(px(10.)).font_weight(FontWeight::SEMIBOLD).text_color(style::muted()).child(text.to_uppercase())
}

/// One line of the cost table: a label, then right-aligned tokens, both costs and the change.
fn cost_row(label: &'static str, tokens: Option<String>, actual: Option<f64>, predicted: f64, strong: bool, cx: &App) -> Div {
    let cell = |w: f32, text: String| div().w(px(w)).flex_none().text_right().child(text);
    let change = actual.map_or_else(|| "—".to_string(), |a| fmt_change(a, predicted));
    let color = actual.map_or(style::text_secondary(), |a| change_color(a, predicted));
    h_flex()
        .h(px(24.))
        .items_center()
        .border_b_1()
        .border_color(style::hairline())
        .font_family(style::mono(cx))
        .text_size(px(11.))
        .when(strong, |el| el.font_weight(FontWeight::SEMIBOLD))
        .child(div().flex_1().min_w_0().truncate().font_family(style::sans(cx)).text_size(px(12.)).child(label))
        .child(cell(TOKENS_W, tokens.unwrap_or_default()).text_color(style::text_secondary()))
        .child(cell(USD_W, actual.map_or_else(|| "—".into(), fmt_usd)))
        .child(cell(USD_W, fmt_usd(predicted)))
        .child(cell(CHANGE_W, change).text_color(color))
}

fn header_row(source: &str, target: &str, cx: &App) -> Div {
    let cell = |w: f32, text: String| div().w(px(w)).flex_none().text_right().truncate().child(text);
    h_flex()
        .h(px(22.))
        .items_center()
        .border_b_1()
        .border_color(style::border_soft())
        .text_size(px(11.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(style::head_fg())
        .child(div().flex_1())
        .child(cell(TOKENS_W, "Tokens".into()))
        .child(cell(USD_W, display_name(source)))
        .child(cell(USD_W, display_name(target)))
        .child(cell(CHANGE_W, "Change".into()))
        .font_family(style::sans(cx))
}

fn source_line<'a>(book: &Overlay, provider: Provider, models: impl IntoIterator<Item = &'a str>) -> Option<String> {
    let mut sources = BTreeSet::new();
    let mut built_in = BTreeSet::new();
    for model in models {
        let Some(source) = book.origin(provider, model).0 else { continue };
        if source == PriceSource::BuiltIn {
            built_in.insert(pricing::catalog_key(provider, model).1);
            continue;
        }
        let date = book.fetched_at_ms(provider, model)
            .and_then(chrono::DateTime::from_timestamp_millis)
            .map(|time| time.with_timezone(&chrono::Local).date_naive());
        sources.insert((source == PriceSource::Backup, date));
    }
    if sources.is_empty() { return None; }
    let mut parts: Vec<_> = sources.into_iter().map(|(backup, date)| {
        let site = if backup { "models.dev" } else { "pi.dev" };
        match date {
            Some(d) => format!("{site}, fetched {}", d.format("%b %-d")),
            None => site.to_owned(),
        }
    }).collect();
    if !built_in.is_empty() {
        parts.push(format!("built-in for {}", built_in.into_iter().collect::<Vec<_>>().join(", ")));
    }
    Some(format!("Prices from {}", parts.join(" · ")))
}

fn note(text: String) -> Div {
    div().text_size(px(11.)).line_height(px(15.)).text_color(style::muted()).child(text)
}

/// What the table's notes say about the calls that were not simply re-priced.
fn notes(c: &Comparison) -> Vec<String> {
    let target = display_name(&c.target);
    let mut notes = Vec::new();
    for other in &c.others {
        let usd = other.cost_usd.map_or_else(|| "no price".to_string(), fmt_usd);
        notes.push(format!("{} keeps its price: {} calls, {usd}, in both totals.", display_name(&other.model), other.responses));
    }
    if c.fast_responses > 0 {
        let fast = price(&c.target).is_some_and(|p| p.fast_mult > 1.0);
        notes.push(match fast {
            true => format!("{} calls ran in fast mode and are priced at {target}'s fast rate too.", c.fast_responses),
            false => format!("{} calls ran in fast mode; {target} has none, so they are priced at its standard rate.", c.fast_responses),
        });
    }
    if c.long_prompt_responses > 0 && price(&c.target).is_some_and(|p| p.long_prompt.is_some()) {
        notes.push(format!("{} calls had prompts over {}, which {target} prices higher.", c.long_prompt_responses, fmt_tokens(LONG_PROMPT)));
    }
    notes.push("Same token counts at another price: a different model would not have run the same conversation.".into());
    notes
}

pub(crate) fn codex_cost_label(coverage: CostCoverage) -> String {
    let amount = if coverage.partial + coverage.unknown > 0 {
        crate::usage_data::partial_cost(coverage.estimated_usd.unwrap_or_default(), 0.01, fmt_usd)
    } else {
        coverage.estimated_usd.map_or_else(|| "—".into(), fmt_usd)
    };
    let coverage = crate::usage_data::coverage_note(coverage);
    if coverage.is_empty() { amount } else { format!("{amount} · {coverage}") }
}

pub(crate) fn codex_model_tokens(t: CodexTotals) -> String {
    crate::usage_data::codex_tokens_line(t.responses, t.input + t.cache_read + t.cache_write, t.output, t.cache_read, t.unsplit)
}

impl AppRoot {
    /// Ask the store for the calls of the Cost tab's Codex thread or agy conversation (read once
    /// for each; a Claude session's tab prices its rows' groups).
    pub(crate) fn request_api_cost(&mut self) {
        if self.shown_detail().tab != DetailTab::Cost
            || !match self.view { MainView::Sessions => self.detail_visible, MainView::Usage => self.usage_drawer.open }
        {
            return;
        }
        let Some(row) = self.shown_session().filter(|row| row.is_codex() || row.is_agy()) else { return };
        let (id, agy) = (row.session_id.clone(), row.is_agy());
        let lane = match self.view { MainView::Sessions => ReadLane::Table, MainView::Usage => ReadLane::Usage };
        if agy {
            if self.shown_detail().agy_cost.as_ref().is_some_and(|read| read.id == id) {
                return;
            }
            self.codex_cost_seq += 1;
            let seq = self.codex_cost_seq;
            let sent = self.store.request(StoreRequest::AgyCost { lane, seq, id: id.clone() });
            self.shown_detail_mut().agy_cost = Some(AgyCostRead { id, seq, result: (!sent).then(|| Err("Usage store unavailable".into())) });
            return;
        }
        if self.shown_detail().codex_cost.as_ref().is_some_and(|read| read.id == id) {
            return;
        }
        self.codex_cost_seq += 1;
        let seq = self.codex_cost_seq;
        let sent = self.store.request(StoreRequest::CodexCost { lane, seq, id: id.clone() });
        self.shown_detail_mut().codex_cost = Some(CodexCostRead {
            id, seq, result: (!sent).then(|| Err("Usage store unavailable".into())),
        });
    }

    pub(crate) fn show_agy_cost(&mut self, lane: ReadLane, seq: u64, id: SessionId, calls: Result<Vec<AgyCall>, String>) {
        let detail = match lane { ReadLane::Table => &mut self.detail, ReadLane::Usage => &mut self.usage_drawer.detail };
        if let Some(read) = detail.agy_cost.as_mut().filter(|read| read.seq == seq && read.id == id) {
            read.result = Some(calls.map(|calls| AgyCostData { comparison: compare_agy(&calls, &self.compare_agy_model), calls }));
        }
    }

    fn set_agy_compare_model(&mut self, model: &'static str, cx: &mut Context<Self>) {
        self.compare_agy_model = model.into();
        for detail in [&mut self.detail, &mut self.usage_drawer.detail] {
            if let Some(Ok(data)) = detail.agy_cost.as_mut().and_then(|read| read.result.as_mut()) {
                data.comparison = compare_agy(&data.calls, model);
            }
        }
        cx.notify();
    }

    pub(crate) fn show_codex_cost(&mut self, lane: ReadLane, seq: u64, id: SessionId, calls: Result<Vec<CodexCall>, String>) {
        let detail = match lane { ReadLane::Table => &mut self.detail, ReadLane::Usage => &mut self.usage_drawer.detail };
        if let Some(read) = detail.codex_cost.as_mut().filter(|read| read.seq == seq && read.id == id) {
            read.result = Some(calls.map(|calls| CodexCostData {
                usage: agent_session_core::cost::codex_session_cost(&calls),
                comparison: compare_codex(&calls, &self.compare_codex_model),
                calls,
            }));
        }
    }

    pub(crate) fn api_cost_settled(&self) -> bool {
        let detail = self.shown_detail();
        detail.codex_cost.as_ref().is_none_or(|read| read.result.is_some()) && detail.agy_cost.as_ref().is_none_or(|read| read.result.is_some())
    }

    fn set_codex_compare_model(&mut self, model: &'static str, cx: &mut Context<Self>) {
        self.compare_codex_model = model.into();
        for detail in [&mut self.detail, &mut self.usage_drawer.detail] {
            if let Some(Ok(data)) = detail.codex_cost.as_mut().and_then(|read| read.result.as_mut()) {
                data.comparison = compare_codex(&data.calls, model);
            }
        }
        cx.notify();
    }

    pub fn set_compare_model(&mut self, model: SharedString, cx: &mut Context<Self>) {
        self.compare_model = model;
        self.sync_projection(cx);
        self.persist(cx);
        cx.notify();
    }

    /// The status bar prices the table with the compared model while the Cost tab is in view.
    pub(crate) fn sync_projection(&mut self, cx: &mut Context<Self>) {
        let target = (self.detail_visible && self.detail.tab == DetailTab::Cost && self.selected.as_ref().is_none_or(|r| r.is_claude()))
            .then(|| self.compare_model.clone());
        self.table.update(cx, |table, _| table.delegate_mut().set_compare_model(target));
        self.request_api_cost();
    }

    fn compare_menu(&self, cx: &Context<Self>) -> impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static {
        let this = cx.entity().downgrade();
        let current = self.compare_model.clone();
        move |menu, _, _| {
            let mut menu = menu.min_w(px(200.));
            for (ix, model) in CURRENT_MODELS.iter().chain(EARLIER_MODELS).enumerate() {
                if ix == CURRENT_MODELS.len() {
                    menu = menu.separator();
                }
                let Some(p) = price(model) else { continue };
                let this = this.clone();
                let checked = current.as_ref() == *model;
                menu = menu.item(menu_item(display_name(model).into(), menu_rates(&p).into(), true, checked, move |cx| {
                    this.update(cx, |app, cx| app.set_compare_model((*model).into(), cx)).ok();
                }));
            }
            menu
        }
    }

    pub(crate) fn render_cost(&self, row: &Arc<SessionRow>, cx: &mut Context<Self>) -> AnyElement {
        if row.is_codex() {
            return self.render_codex_cost(row, cx);
        }
        if row.is_agy() {
            return self.render_agy_cost(row, cx);
        }
        let Some(c) = compare(&row.model_usage, &self.compare_model) else {
            return div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .text_color(style::muted())
                .child("No API usage recorded for this session")
                .into_any_element();
        };
        let source_price = price(&c.source);
        let target_price = price(&c.target);
        let calls = match c.fast_responses {
            0 => format!("{} calls", c.responses),
            fast => format!("{} calls ({fast} fast)", c.responses),
        };
        let a = c.actual;
        let p = c.predicted;
        let t = c.tokens;
        let tokens = |n: u64| Some(fmt_tokens(n));
        let line = |label, n: u64, actual: Option<f64>, predicted: f64| cost_row(label, tokens(n), actual, predicted, false, cx);
        div()
            .id("cost")
            .flex_1()
            .min_h_0()
            .overflow_y_scrollbar()
            .child(
                v_flex()
                    .px(px(14.))
                    .pt(px(12.))
                    .pb(px(16.))
                    .gap(px(4.))
                    .child(section_label("Model"))
                    .child(
                        h_flex()
                            .gap(px(8.))
                            .items_baseline()
                            .child(div().text_size(px(13.)).font_weight(FontWeight::SEMIBOLD).child(display_name(&c.source)))
                            .child(div().font_family(style::mono(cx)).text_size(px(11.)).text_color(style::text_secondary()).child(format!("{} · {calls}", c.source))),
                    )
                    .child(note(source_price.as_ref().map_or_else(|| format!("No price for {}", c.source), rates)))
                    .child(
                        h_flex()
                            .mt(px(10.))
                            .gap(px(8.))
                            .items_center()
                            .child(section_label("Compare with"))
                            .child(trigger("compare-model", "", display_name(&c.target).into(), cx).dropdown_menu(self.compare_menu(cx))),
                    )
                    .child(note(target_price.as_ref().map(rates).unwrap_or_default()))
                    .child(div().mt(px(12.)).child(section_label("Cost")))
                    .child(header_row(&c.source, &c.target, cx))
                    .child(line("Input", t.input, a.map(|a| a.input), p.input))
                    .when(t.cache_write_5m > 0, |el| el.child(line("Cache write 5m", t.cache_write_5m, a.map(|a| a.cache_write_5m), p.cache_write_5m)))
                    .when(t.cache_write_1h > 0, |el| el.child(line("Cache write 1h", t.cache_write_1h, a.map(|a| a.cache_write_1h), p.cache_write_1h)))
                    .when(t.cache_read > 0, |el| el.child(line("Cache read", t.cache_read, a.map(|a| a.cache_read), p.cache_read)))
                    .child(cost_row("Input total", tokens(t.input_total()), a.map(|a| a.input_total()), p.input_total(), true, cx))
                    .child(cost_row("Output", tokens(t.output), a.map(|a| a.output), p.output, true, cx))
                    .when(t.web_search > 0, |el| el.child(cost_row("Web search", Some(t.web_search.to_string()), a.map(|a| a.web_search), p.web_search, false, cx)))
                    .when(!c.others.is_empty(), |el| el.child(cost_row("Other models", None, a.map(|_| c.others_usd), c.others_usd, false, cx)))
                    .child(cost_row("Total", None, c.actual_total(), c.predicted_total(), true, cx).border_b_0().border_t_1().border_color(style::border_soft()))
                    .child(v_flex().mt(px(10.)).gap(px(4.)).children(notes(&c).into_iter().map(note))
                        .children(source_line(&pricing::overlay(), Provider::Claude, row.model_usage.iter().map(|m| m.model.as_str())).map(note))),
            )
            .into_any_element()
    }

    fn render_codex_cost(&self, row: &SessionRow, cx: &mut Context<Self>) -> AnyElement {
        let this = cx.entity().downgrade();
        let target = self.compare_codex_model.clone();
        let menu = trigger("compare-codex-model", "", target.clone(), cx).dropdown_menu(move |menu, _, _| {
            OPENAI_MODELS.iter().fold(menu.min_w(px(200.)), |menu, &model| {
                let this = this.clone();
                menu.item(menu_item(model.into(), "".into(), false, target.as_ref() == model, move |cx| {
                    this.update(cx, |app, cx| app.set_codex_compare_model(model, cx)).ok();
                }))
            })
        });
        let result = self.shown_detail().codex_cost.as_ref().filter(|read| read.id == row.session_id).and_then(|read| read.result.as_ref());
        let mut body = v_flex().px(px(14.)).py(px(12.)).gap(px(6.));
        let Some(result) = result else {
            return body.child(note("Loading API usage…".into())).into_any_element();
        };
        let data = match result {
            Ok(data) if data.calls.is_empty() => return body.child(note("No per-response API usage recorded for this session".into())).into_any_element(),
            Ok(data) => data,
            Err(error) => return body.child(note(format!("Could not read API usage · {error}"))).into_any_element(),
        };
        let usage = &data.usage;
        body = body.child(section_label("API-equivalent estimate"))
            .child(div().font_weight(FontWeight::SEMIBOLD).child(codex_cost_label(usage.cost)))
            .when(row.codex.as_deref().is_some_and(|s| s.has_codex_client_total()), |body| {
                body.child(note("These API calls ran in subagents. This thread has a client token total in Metadata.".into()))
            })
            .children(usage.models.iter().map(|model| {
                let t = model.totals;
                let label = format!("{} · {}", model.model.as_deref().unwrap_or("Unknown model"), model.model_provider.as_deref().unwrap_or("Unknown provider"));
                v_flex().gap(px(2.)).border_t_1().border_color(style::hairline()).pt(px(5.))
                    .child(div().font_weight(FontWeight::MEDIUM).child(label))
                    .child(note(codex_model_tokens(t)))
                    .child(note(codex_cost_label(t.cost)))
            }));
        if let Some(c) = &data.comparison {
            let delta = c.actual.complete_usd().zip(c.predicted.complete_usd()).map(|(a, p)| fmt_change(a, p));
            body = body.child(h_flex().mt(px(8.)).gap(px(8.)).child(section_label("Compare with")).child(menu))
                .child(note(format!("Reprices {} {} calls. Other models retain their estimates.", c.switched_responses, c.source)))
                .child(div().font_weight(FontWeight::SEMIBOLD).child(codex_cost_label(c.predicted)))
                .when_some(delta, |el, delta| el.child(note(format!("Change {delta}"))));
        } else {
            body = body.child(note("Comparison requires a priced primary model".into()));
        }
        let models = usage.models.iter().filter(|m| m.model_provider.as_deref() == Some("openai")).filter_map(|m| m.model.as_deref());
        body = body.children(source_line(&pricing::overlay(), Provider::Codex, models).map(note));
        div().id("codex-cost").flex_1().min_h_0().overflow_y_scrollbar().child(body).into_any_element()
    }

    /// An agy conversation's Cost tab, as a Codex thread's: the API estimate of the calls it
    /// counts (its subagents' too) by model as they ran, and the main model (a base name) priced
    /// as another Gemini or Claude model (`cost::compare_agy`).
    fn render_agy_cost(&self, row: &SessionRow, cx: &mut Context<Self>) -> AnyElement {
        let this = cx.entity().downgrade();
        let target = self.compare_agy_model.clone();
        let label: SharedString = display_name(&target).into();
        let menu = trigger("compare-agy-model", "", label, cx).dropdown_menu(move |menu, _, _| {
            let mut menu = menu.min_w(px(220.));
            for (ix, &model) in GEMINI_MODELS.iter().chain(CURRENT_MODELS.iter()).enumerate() {
                if ix == GEMINI_MODELS.len() {
                    menu = menu.separator();
                }
                let rates = agy_price(model).map_or_else(String::new, |p| menu_rates(&p));
                let this = this.clone();
                menu = menu.item(menu_item(display_name(model).into(), rates.into(), true, target.as_ref() == model, move |cx| {
                    this.update(cx, |app, cx| app.set_agy_compare_model(model, cx)).ok();
                }));
            }
            menu
        });
        let result = self.shown_detail().agy_cost.as_ref().filter(|read| read.id == row.session_id).and_then(|read| read.result.as_ref());
        let mut body = v_flex().px(px(14.)).py(px(12.)).gap(px(6.));
        let Some(result) = result else {
            return body.child(note("Loading API usage…".into())).into_any_element();
        };
        let data = match result {
            Ok(data) if data.calls.is_empty() => return body.child(note(agy_no_calls(row))).into_any_element(),
            Ok(data) => data,
            Err(error) => return body.child(note(format!("Could not read API usage · {error}"))).into_any_element(),
        };
        let (total, models) = agy_models(&data.calls);
        let native = row.session_id.native();
        let others = data.calls.iter().filter(|c| c.conversation_id != native).count();
        body = body.child(section_label("API-equivalent estimate"))
            .child(div().font_weight(FontWeight::SEMIBOLD).child(codex_cost_label(total)))
            .when(others > 0, |body| body.child(note(format!("Includes {} of its subagents.", count_calls(others as u64)))))
            .when_some(agy_counted_under(row), |body, text| body.child(note(text)))
            .children(models.iter().map(|m| {
                v_flex().gap(px(2.)).border_t_1().border_color(style::hairline()).pt(px(5.))
                    .child(div().font_weight(FontWeight::MEDIUM).child(m.model.clone().unwrap_or_else(|| "Unknown model".into())))
                    .child(note(agy_tokens_line(m)))
                    .child(note(codex_cost_label(m.cost)))
            }));
        if let Some(c) = &data.comparison {
            let delta = c.actual.complete_usd().zip(c.predicted.complete_usd()).map(|(a, p)| fmt_change(a, p));
            let unpriced_target = agy_price(&c.target).is_none();
            body = body.child(h_flex().mt(px(8.)).gap(px(8.)).child(section_label("Compare with")).child(menu))
                .child(note(agy_reprices(c.switched_responses, &c.source, &c.target)))
                .child(div().font_weight(FontWeight::SEMIBOLD).child(codex_cost_label(c.predicted)))
                .when_some(delta, |el, delta| el.child(note(format!("Change {delta}"))))
                .when(unpriced_target, |el| el.child(note(format!("{} has no price.", display_name(&c.target)))));
        } else {
            body = body.child(note("Comparison requires a priced primary model".into()));
        }
        body = body.children(source_line(&pricing::overlay(), Provider::Agy, models.iter().filter_map(|m| m.model.as_deref())).map(note));
        div().id("agy-cost").flex_1().min_h_0().overflow_y_scrollbar().child(body).into_any_element()
    }
}

/// `Reprices 1 gemini-4-argon call as gemini-3.8-flash.`, one call or more.
fn agy_reprices(n: u64, source: &str, target: &str) -> String {
    format!("Reprices {} {source} {} as {}. Other models retain their estimates.", thousands(n), calls_word(n), display_name(target))
}

/// A subagent's row: its calls are in its parent's cost too.
pub(crate) fn agy_counted_under(row: &SessionRow) -> Option<String> {
    let owner = row.agy.as_deref()?.usage_owner.as_ref().filter(|owner| **owner != row.session_id)?;
    Some(format!("Also counted in the cost of {}, the conversation it ran under.", owner.native().chars().take(8).collect::<String>()))
}

/// Why an agy row's Cost tab has no call: under its parent, or no log ASM could read.
pub(crate) fn agy_no_calls(row: &SessionRow) -> String {
    match agy_counted_under(row) {
        Some(_) => "No API usage of its own: its calls are counted under the conversation it ran under".into(),
        None => "No API usage recorded for this conversation".into(),
    }
}

type Step = Box<dyn Fn(&mut AppRoot, &mut Context<AppRoot>) -> bool>;

impl AppRoot {
    /// Scripted tour of the Cost tab for screenshots (`make screenshot-cost`): Opus 5.5 sessions
    /// by context, compared with Fable 5.2 then Sonnet 5.5; a session whose subagents ran on
    /// another model, compared with Haiku 5.5; the same filter sorted by In, then by Hit% from the
    /// lowest; `ASM_AUTOPLAY_CACHE_SESSION`'s conversation at its first lost cache (skipped
    /// without it), its Metadata, then Started / Size / Kind hidden. Once the start-up
    /// scan is over, every step prints `autoplay-cost: <step>` (or `… skipped`) and holds the
    /// view for a capture.
    pub(crate) fn cost_autoplay(&self, window: &Window, cx: &mut Context<Self>) -> Task<()> {
        let steps: Vec<(&str, Step)> = vec![
            ("opus-by-context", Box::new(|this, cx| {
                this.set_model_filter(Some("claude-opus-5-5".into()), cx);
                this.autoplay_sort_and_select("context", ColumnSort::Descending, cx);
                this.set_detail_tab(DetailTab::Cost, cx);
                this.set_compare_model(DEFAULT_COMPARE_MODEL.into(), cx);
                true
            })),
            ("as-sonnet", Box::new(|this, cx| {
                this.set_compare_model("claude-sonnet-5-5".into(), cx);
                true
            })),
            ("other-models", Box::new(|this, cx| {
                let delegate = this.table.read(cx).delegate();
                let has_others = |ix: &usize| compare(&delegate.row(*ix).model_usage, DEFAULT_COMPARE_MODEL).is_some_and(|c| !c.others.is_empty());
                let Some(ix) = (0..delegate.ix.len()).find(has_others) else { return false };
                this.table.update(cx, |table, cx| table.scroll_to_row(ix, cx));
                this.select_row(ix, cx);
                this.set_compare_model("claude-haiku-5-5".into(), cx);
                true
            })),
            ("by-input", Box::new(|this, cx| {
                this.autoplay_sort_and_select("input", ColumnSort::Descending, cx);
                this.set_compare_model(DEFAULT_COMPARE_MODEL.into(), cx);
                true
            })),
            ("by-hit", Box::new(|this, cx| {
                this.autoplay_sort_and_select("cache_hit", ColumnSort::Ascending, cx);
                true
            })),
            ("cache-breaks", Box::new(|this, cx| {
                let Some(prefix) = std::env::var("ASM_AUTOPLAY_CACHE_SESSION").ok().filter(|v| !v.is_empty()) else { return false };
                this.set_model_filter(None, cx);
                this.set_detail_tab(DetailTab::Conversation, cx);
                this.autoplay_select(Some(&prefix), cx)
            })),
            ("cache-note", Box::new(|this, _| {
                let Some(card) = this.detail.first_cache_note() else { return false };
                this.detail.scroll_to_card(card);
                true
            })),
            ("metadata-hit", Box::new(|this, cx| {
                this.set_detail_tab(DetailTab::Metadata, cx);
                true
            })),
            ("hidden-columns", Box::new(|this, cx| {
                this.update_columns(|d| d.set_hidden_columns(["started", "size", "kind"].map(String::from)), cx);
                true
            })),
        ];
        cx.spawn_in(window, async move |this, cx| {
            for _ in 0..1200 {
                let scanning = this.update(cx, |this, _| matches!(this.index_status, crate::IndexStatus::Loading | crate::IndexStatus::Scanning { .. }));
                if !scanning.unwrap_or(false) {
                    break;
                }
                cx.background_executor().timer(Duration::from_millis(100)).await;
            }
            cx.background_executor().timer(Duration::from_millis(500)).await;
            for (name, step) in steps {
                let Ok(ran) = this.update(cx, |this, cx| step(this, cx)) else { return };
                if !ran {
                    println!("autoplay-cost: {name} skipped");
                    continue;
                }
                this.update(cx, |this, cx| {
                    this.status = format!("autoplay: {name}").into();
                    cx.notify();
                })
                .ok();
                cx.background_executor().timer(Duration::from_millis(800)).await;
                println!("autoplay-cost: {name}");
                cx.background_executor().timer(Duration::from_millis(1500)).await;
            }
        })
    }

    fn autoplay_sort_and_select(&mut self, key: &str, sort: ColumnSort, cx: &mut Context<Self>) {
        self.table.update(cx, |table, cx| {
            table.delegate_mut().set_sort(key, sort);
            table.refresh(cx);
            table.scroll_to_row(0, cx);
        });
        self.select_row(0, cx);
    }
}

#[cfg(test)]
mod tests {
    use core::prelude::v1::test;

    use super::*;

    #[test]
    fn cost_sources_include_dates_backup_and_builtin_only_when_needed() {
        use agent_session_core::model::Provider::*;
        use chrono::{Local, TimeZone};
        let stamp = Local.with_ymd_and_hms(2026,12,21,12,0,0).single().unwrap().timestamp_millis();
        let catalog = |id: &str| serde_json::json!({"fetched_at_ms":stamp, "models":{
            (id): {"input":4,"output":20,"cache_read":0.2,"cache_write":5}
        }});
        let file: agent_session_core::prices::PriceFile = serde_json::from_value(serde_json::json!({
            "version":1, "providers":{
                "anthropic":{"pi":catalog("claude-new")},
                "google":{"backup":catalog("gemini-new")},
                "openai":{"pi":catalog("gpt-new")}
            }
        })).unwrap();
        let book = file.overlay();
        assert_eq!(source_line(&book, Claude, ["claude-opus-4-1"]), None);
        assert_eq!(source_line(&book, Claude, ["claude-new[1m]", "claude-opus-4-1"]).unwrap(),
            "Prices from pi.dev, fetched Dec 21 · built-in for claude-opus-4-1");
        assert_eq!(source_line(&book, Codex, ["gpt-new"]).unwrap(), "Prices from pi.dev, fetched Dec 21");
        assert_eq!(source_line(&book, Agy, ["gemini-new-high"]).unwrap(), "Prices from models.dev, fetched Dec 21");
        assert_eq!(source_line(&book, Agy, ["gemini-new-high","claude-new-low"]).unwrap(),
            "Prices from pi.dev, fetched Dec 21 · models.dev, fetched Dec 21");
    }

    #[test]
    fn rates_keep_a_third_decimal_only_when_there_is_one() {
        assert_eq!(fmt_rate(4.0), "$4.00");
        assert_eq!(fmt_rate(0.2), "$0.20");
        assert_eq!(fmt_rate(0.125), "$0.125");
        let haiku = price("claude-haiku-5-5").unwrap();
        assert_eq!(rates(&haiku), "Input $0.10 · Output $0.50 · Cache write $0.125 / $0.20 (1h) · Cache read $0.01 per MTok");
        assert_eq!(menu_rates(&price("claude-fable-5-2").unwrap()), "$8 / $40");
        assert_eq!(menu_rates(&haiku), "$0.10 / $0.50");
    }

    #[test]
    fn an_agy_comparison_says_how_many_calls_it_reprices() {
        assert_eq!(agy_reprices(1, "gemini-4-argon", "gemini-3.8-flash"), "Reprices 1 gemini-4-argon call as gemini-3.8-flash. Other models retain their estimates.");
        assert_eq!(agy_reprices(3, "gemini-4-neon", "claude-haiku-5-5"), "Reprices 3 gemini-4-neon calls as Haiku 5.5. Other models retain their estimates.");
    }

    #[test]
    fn the_notes_explain_other_models_fast_calls_and_long_prompts() {
        use agent_session_core::model::{ModelUsage, Tokens};
        let tokens = Tokens { output: 1_000_000, ..Tokens::default() };
        let opus = ModelUsage { model: "claude-opus-5-5".into(), fast: true, long_prompt: true, responses: 3, tokens, cost_usd: None };
        let haiku = ModelUsage { model: "claude-haiku-4-5".into(), fast: false, long_prompt: false, responses: 2, tokens: Tokens::default(), cost_usd: None };
        let c = compare(&[opus, haiku], "claude-haiku-5-5").unwrap();
        let notes = notes(&c);
        assert_eq!(notes[0], "Haiku 4.5 keeps its price: 2 calls, $0.00, in both totals.");
        assert_eq!(notes[1], "3 calls ran in fast mode; Haiku 5.5 has none, so they are priced at its standard rate.");
        assert_eq!(notes[2], "3 calls had prompts over 100k, which Haiku 5.5 prices higher.");
        assert_eq!(notes.len(), 4);
    }
}
