// Property test of the weekly report template: render many random reports (fixed seed) through
// window.__ASM_RENDER_REPORT__ and check what must hold for any data. Loaded by fuzz.sh in front
// of the template's own script; window.__fuzz(seed, count) returns the failures as JSON.
(() => {
  'use strict';
  // xorshift32, so a seed always gives the same reports
  function rng(seed) {
    let s = seed >>> 0 || 1;
    const next = () => {
      s ^= s << 13;
      s >>>= 0;
      s ^= s >>> 17;
      s ^= s << 5;
      s >>>= 0;
      return s / 4294967296;
    };
    return {
      next,
      below: (n) => Math.floor(next() * n),
      pick: (a) => a[Math.floor(next() * a.length)],
      chance: (p) => next() < p,
    };
  }
  // no digits after `$`, no `null` / `NaN` / `undefined` words: the page must not invent those
  const PIECES = [
    '<',
    '>',
    '&',
    '"',
    "'",
    '\\',
    '/',
    '<img src=x onerror="window.__pwned=1">',
    '</script><script>window.__pwned=1</script>',
    '{{x}}',
    '${x}',
    '<!--',
    '-->',
    '周报',
    '🚀',
    ' ',
    '\n',
    '\t',
    '$',
    'cw_edge',
    '/Users/someone/Code/project/tmp/2026-11-26-product-features/brief.md',
    'a'.repeat(120),
    '项目名很长很长很长很长很长很长很长很长很长很长',
    ' ',
    '\u0000',
    'Project A',
    '会话 7',
  ];

  function gen(seed) {
    const r = rng(seed);
    const text = () => Array.from({ length: r.below(6) }, () => r.pick(PIECES)).join('');
    const count = () => r.pick([0, 0, 1, 7, r.below(1000), r.below(1e6), r.below(1e9), 2e12]);
    const share = () => r.pick([0, 0.1, 3, 49.95, 50, 99.95, 100, Math.round(r.next() * 1000) / 10]);
    const hours = () => r.pick([0, 0.1, 12.3, 345.6, 9999.9]);
    const amount = () => r.pick([0, 0.001, 0.005, 1.5, 4508.12, 123456789.99, Math.round(r.next() * 1e6) / 100]);
    const signed = () => (r.chance(0.2) ? -amount() : amount());
    const maybe = (f) => (r.chance(0.3) ? null : f());
    const hourStr = () => (r.chance(0.2) ? null : String(r.below(24)).padStart(2, '0') + ':00');
    const provider = () => r.pick(['claude', 'codex', 'agy']);
    const providerName = (k) => ({ claude: 'Claude Code', codex: 'Codex', agy: 'Antigravity' })[k];
    const color = () => r.pick(['#2340D8', '#141414', '#F0A23B', '#E3E3E6', 'red;background:url(x)', '', '#12']);
    const list = (max, f) => Array.from({ length: r.below(max + 1) }, f);
    const session = () => {
      const p = provider();
      return {
        provider: p,
        provider_name: providerName(p),
        id: text(),
        short_id: text(),
        project: text(),
        title: text(),
        cost: amount(),
        uncached_cost: amount(),
        uncached_share: maybe(share),
        saved: amount(),
        calls: count(),
        hit_rate: maybe(share),
        span_hours: hours(),
        active_mins: r.below(10000),
        main_model: maybe(text),
        tools: maybe(count),
        lines_added: maybe(count),
        lines_removed: maybe(count),
        start_str: '12/02 06:45',
        end_str: '12/03 20:56',
      };
    };
    const calls = r.chance(0.2) ? 0 : count();
    const report = {
      schema_version: 1,
      meta: {
        iso_week: '2026-W' + r.below(54),
        week_start: '2026-11-30',
        week_end: '2026-12-0' + (4 + r.below(3)),
        period_label: '2026.11.30 – 12.04',
        generated_at: '2026-12-04 17:50',
        day_start_hour: r.pick([4, 4, 0, 6]),
        week_complete: r.chance(0.5),
        missing: list(4, () => r.pick(['claude_ledger', 'codex_ledger', 'agy_ledger', 'index', 'other'])),
      },
      overview: {
        total_cost: amount(),
        total_saved: signed(),
        total_tokens: count(),
        input_tokens: count(),
        cache_write_tokens: count(),
        cache_read_tokens: count(),
        output_tokens: count(),
        total_calls: calls,
        total_sessions: count(),
        total_projects: count(),
        active_providers_count: r.below(4),
        hit_rate: maybe(share),
        prev_same_cost: amount(),
        prev_full_cost: amount(),
        wow_cost_pct: maybe(() => r.pick([-100, -0.04, 0, 0.04, 17.1, 2500])),
        wow_calls_pct: maybe(share),
        wow_tokens_pct: maybe(share),
        top3_projects_share: maybe(share),
        unpriced_calls: r.pick([0, 0, 3]),
        partial_calls: r.pick([0, 0, 5]),
      },
      time_and_leverage: {
        human_wall_hours: hours(),
        total_agent_hours: hours(),
        leverage: r.pick([0, 1.99, 2, 3.5, 44.44]),
        peak_concurrency: r.below(50),
        peak_concurrency_at: maybe(() => '12/02 20:45'),
        peak_concurrency_weekday: maybe(() => '周三'),
        multi_session_pct: maybe(share),
        wall_longest_provider: maybe(() => providerName(provider())),
        agent_hours_longest_provider: maybe(() => providerName(provider())),
      },
      providers: (r.chance(0.9) ? ['claude', 'codex', 'agy'] : list(3, provider)).map((k) => ({
        key: k,
        name: providerName(k),
        cost: amount(),
        cost_share: share(),
        calls: r.chance(0.3) ? 0 : count(),
        calls_share: share(),
        sessions: count(),
        sessions_share: share(),
        wall_hours: hours(),
        agent_hours: hours(),
        hit_rate: maybe(share),
        saved: amount(),
        tokens: count(),
        output_tokens: count(),
      })),
      days: Array.from({ length: 5 + r.below(3) }, (_, n) => ({
        date: '2026-12-0' + n,
        label: '12/0' + n,
        weekday: '周' + '一二三四五六日'[n],
        cost: amount(),
        claude: amount(),
        codex: amount(),
        agy: amount(),
        calls: count(),
        cost_share: share(),
        claude_share: share(),
        codex_share: share(),
        agy_share: share(),
        future: r.chance(0.2),
      })),
      projects: list(8, () => ({
        name: text(),
        cost: amount(),
        share: share(),
        calls: count(),
        sessions: count(),
        tokens: count(),
        claude: amount(),
        codex: amount(),
        agy: amount(),
        model_segments: list(7, () => ({ label: text(), color: color(), cost: amount(), pct: share() })),
      })),
      project_model_legend: list(7, () => ({
        label: text(),
        color: color(),
        share: share(),
        provider: maybe(provider),
      })),
      other_models: list(4, text),
      models: list(8, () => {
        const p = provider();
        return {
          provider: p,
          provider_name: providerName(p),
          model_key: text(),
          label: text(),
          cost: amount(),
          cost_share: share(),
          calls: count(),
          calls_share: share(),
          tokens: count(),
          output_tokens: count(),
        };
      }),
      sessions: {
        most_expensive: list(5, session),
        longest_span: list(5, session),
        deepest_grind: list(5, session),
        lowest_hit_rate: list(5, session),
        highest_non_cache: list(5, session),
        top_rebuild_bleeders: list(5, () => ({
          provider: 'claude',
          provider_name: 'Claude Code',
          id: text(),
          short_id: text(),
          project: text(),
          title: text(),
          rebuild_cost: amount(),
          rebuilds: count(),
          unpriced_rebuilds: r.below(3),
          dropped: count(),
          causes: list(3, text),
          cause_labels: list(3, text),
          session_cost: amount(),
          hit_rate: maybe(share),
        })),
      },
      cache_anatomy: {
        rebuild_count: count(),
        rebuild_cost: amount(),
        rebuild_dropped: count(),
        unpriced_rebuilds: r.below(3),
        causes: list(6, () => ({
          cause: text(),
          label: text(),
          count: count(),
          dropped: count(),
          written: count(),
          cost: amount(),
          cost_share: share(),
        })),
        keep_warm: {
          calls: r.pick([0, 0, 12]),
          cost_usd: amount(),
          saved_usd: signed(),
          idle_bleed_count: r.pick([0, 46]),
          idle_bleed_cost: amount(),
        },
      },
      rhythm: {
        hours: Array.from({ length: r.chance(0.9) ? 24 : r.below(24) }, (_, h) => ({
          hour: h,
          calls: count(),
          cost: amount(),
          cost_share: share(),
        })),
        peak_hour: hourStr(),
        peak_cost: amount(),
        morning_peak_hour: hourStr(),
        morning_peak_cost: amount(),
        evening_peak_hour: hourStr(),
        evening_peak_cost: amount(),
        quiet_hour: hourStr(),
        quiet_cost: amount(),
        late_night_calls: count(),
        late_night_cost: amount(),
        latest_night: maybe(() => ({
          time_str: '12/02 03:40',
          hour_min: r.pick(['03:40', '00:05']),
          weekday: '周三',
          provider: 'claude',
          provider_name: 'Claude Code',
          project: text(),
          title: text(),
          id: text(),
          short_id: text(),
        })),
      },
      craft: {
        user_messages: count(),
        tool_uses: count(),
        subagents: count(),
        lines_added: count(),
        lines_removed: count(),
        novel_equivalents: count(),
        code_line_equivalents: count(),
      },
      persona: {
        title: text(),
        tag: text(),
        desc: text(),
        rule: text(),
        top_provider: maybe(text),
        top_project: maybe(text),
        top_model: maybe(text),
        summary_markdown: text(),
      },
      redacted: r.chance(0.3),
      hide_cost: r.chance(0.3),
    };
    if (report.hide_cost) hideAmounts(report);
    else priceGaps(report, r);
    if (report.redacted) redactIds(report, { n: 0 });
    // an older or broken writer: drop some keys altogether
    if (r.chance(0.15))
      for (const key of ['overview', 'rhythm', 'sessions', 'persona', 'meta', 'providers', 'days'])
        if (r.chance(0.3)) delete report[key];
    return report;
  }
  // what --hide-cost does: every dollar amount null, and no amount in the texts
  const AMOUNT_KEYS =
    /^(total_cost|total_saved|prev_same_cost|prev_full_cost|cost|claude|codex|agy|uncached_cost|saved|rebuild_cost|session_cost|cost_usd|saved_usd|idle_bleed_cost|peak_cost|morning_peak_cost|evening_peak_cost|quiet_cost|late_night_cost)$/;
  function hideAmounts(value) {
    if (Array.isArray(value)) {
      value.forEach(hideAmounts);
      return;
    }
    if (!value || typeof value !== 'object') return;
    let amounts = false;
    for (const key of Object.keys(value)) {
      if (AMOUNT_KEYS.test(key) && typeof value[key] === 'number') {
        value[key] = null;
        amounts = true;
      } else hideAmounts(value[key]);
    }
    if (amounts) value.partial_amounts = [];
  }
  // without --hide-cost: amounts no call could price (`null`), amounts that leave calls out
  // (`partial_amounts`), and the shares of unknown amounts (`null`)
  const SHARE_KEYS = /^(cost_share|share|claude_share|codex_share|agy_share|uncached_share)$/;
  function priceGaps(value, r) {
    if (Array.isArray(value)) {
      value.forEach((v) => priceGaps(v, r));
      return;
    }
    if (!value || typeof value !== 'object') return;
    const partial = [];
    let amounts = false;
    for (const key of Object.keys(value)) {
      if (AMOUNT_KEYS.test(key) && typeof value[key] === 'number') {
        amounts = true;
        if (r.chance(0.1)) value[key] = null;
        else if (r.chance(0.2)) {
          if (r.chance(0.2)) value[key] = 0;
          partial.push(key);
        }
      } else if (SHARE_KEYS.test(key) && r.chance(0.1)) value[key] = null;
      else priceGaps(value[key], r);
    }
    if (amounts) value.partial_amounts = partial;
  }
  // --redact: no short ids, ids that only tell sessions apart
  function redactIds(value, counter) {
    if (Array.isArray(value)) {
      value.forEach((v) => redactIds(v, counter));
      return;
    }
    if (!value || typeof value !== 'object') return;
    if ('short_id' in value) {
      value.short_id = '';
      value.id = 'session-' + ++counter.n;
    }
    for (const key of Object.keys(value)) redactIds(value[key], counter);
  }

  // the deepest element past the window's edge, outside the tables that scroll (below 720px)
  function overflowing(app) {
    if (document.documentElement.scrollWidth <= window.innerWidth + 1) return null;
    const scrolls = (el) => {
      const tw = el.closest('.tw');
      return tw && getComputedStyle(tw).overflowX === 'auto';
    };
    const wide = [...app.querySelectorAll('*')]
      .reverse()
      .find((el) => !scrolls(el) && el.getBoundingClientRect().right > window.innerWidth + 1);
    return wide ? wide.tagName + '.' + wide.className + ' ' + JSON.stringify(wide.textContent.slice(0, 40)) : '?';
  }

  function check(report, seed, failures) {
    const fail = (what) => failures.push({ seed, what });
    try {
      window.__ASM_RENDER_REPORT__(report);
    } catch (e) {
      fail('render threw ' + e);
      return;
    }
    const app = document.getElementById('app');
    const texts = [];
    const look = (where) => {
      texts.push(app.innerText);
      const wide = overflowing(app);
      if (wide) fail('overflows at ' + window.innerWidth + 'px ' + where + ': ' + wide);
    };
    // on a narrow screen one page at a time: walk the pager
    const next = app.querySelector('button[aria-label="下一页"]');
    const rhythm = report.rhythm && typeof report.rhythm === 'object' ? report.rhythm : {};
    const hourCount = Array.isArray(rhythm.hours) ? rhythm.hours.length : 0;
    let opened = 0;
    const paged = next && next.offsetParent !== null;
    for (let page = 1; page <= (paged ? 8 : 1); page++) {
      look('page ' + page);
      // every tab of the efficiency page
      for (const tab of app.querySelectorAll('button.tb')) {
        if (tab.offsetParent === null) continue;
        tab.click();
        look('page ' + page + ' tab ' + tab.textContent);
      }
      // the hour list behind its toggle (phones, crowded bars): open it, every hour is there
      for (const toggle of app.querySelectorAll('button.hx')) {
        if (toggle.offsetParent === null) continue;
        toggle.click();
        opened++;
        look('page ' + page + ' hour list');
        const rows = [...app.querySelectorAll('.hy > *')].filter((el) => el.offsetParent !== null).length;
        if (rows !== hourCount) fail('hour list shows ' + rows + ' of ' + hourCount + ' hours');
      }
      if (paged) next.click();
    }
    // the hours' numbers are on the bars, or one tap away
    const wrap = app.querySelector('.hw');
    if (wrap && wrap.dataset.crowd === '1' && opened === 0) fail('hour numbers hidden and no toggle to show them');
    if (wrap && wrap.dataset.crowd !== '1') {
      const tops = [...wrap.querySelectorAll('.hb')].map((el) => el.getBoundingClientRect()).filter((t) => t.width > 0);
      if (tops.some((t, n) => n > 0 && t.left < tops[n - 1].right)) fail('numbers on the hour bars overlap');
      const hours = report.rhythm.hours;
      const blank = [...wrap.querySelectorAll('.hb')].filter((el, n) => hours[n] && hours[n].calls > 0 && !el.textContent).length;
      if (blank) fail(blank + ' busy hours without a number on the bar');
    }
    const all = texts.join('\n');
    const bad = all.match(/.{0,30}(NaN|undefined|null|Infinity|\[object).{0,30}/);
    if (bad) fail('shows ' + JSON.stringify(bad[0]));
    if (report.hide_cost === true) {
      const dollars = all.match(/.{0,30}\$\d.{0,30}/);
      if (dollars) fail('hidden amounts show ' + JSON.stringify(dollars[0]));
    }
    // a lower bound is marked, and the page says what the mark means
    if (/(\$[\d,]+(\.\d\d)?|<\$0\.01|<\$1)\*/.test(all) && !all.includes('带 * 的金额'))
      fail('a * without its footnote');
    // page 8 always shows the week's total: unknown, it is a `—` the footnote explains
    const overview = report.overview;
    if (!report.hide_cost && overview && overview.total_cost === null && !all.includes('— 表示')) fail('an unknown total without its footnote');
    if (window.__pwned) fail('injected script ran');
    if (app.querySelector('img, script, iframe, object, embed')) fail('injected element');
    if (app.querySelectorAll('section').length !== 8) fail('pages: ' + app.querySelectorAll('section').length);
  }

  window.__fuzz = (seed, count) => {
    const failures = [];
    for (let n = 0; n < count; n++) check(gen(seed + n), seed + n, failures);
    return JSON.stringify({ runs: count, failures: failures.slice(0, 20), failed: failures.length });
  };
  // one random report, for looking into a failure: __ASM_RENDER_REPORT__(__fuzzReport(seed))
  window.__fuzzReport = gen;
  // the page's first render
  window.__ASM_REPORT__ = gen(1);
})();
