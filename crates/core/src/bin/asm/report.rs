//! `report`: one ISO week's report (core `report`) as a self-contained HTML file or JSON.

use std::io::Write;
use std::path::PathBuf;

use agent_session_core::report::{self, WeeklyReport, WeeklyReportOptions};
use anyhow::{Context, Result, bail};
use chrono::NaiveDate;
use clap::Args;

use crate::App;
use crate::agent::{now_ms, usage};

#[derive(Args)]
pub struct ReportArgs {
    /// The ISO week to report, e.g. 2026-W49 [default: the week of the current usage day]
    #[arg(long, value_name = "YYYY-Www", conflicts_with = "date")]
    week: Option<String>,
    /// Report the ISO week that holds this date
    #[arg(long, value_name = "YYYY-MM-DD")]
    date: Option<NaiveDate>,
    /// Print the report's data as JSON instead of writing HTML
    #[arg(long, conflicts_with_all = ["open", "template"])]
    json: bool,
    /// Where to write [default: reports/weekly-YYYY-Www.html beside the index, weekly-YYYY-Www-redacted.html with --redact]
    #[arg(long, value_name = "PATH")]
    out: Option<PathBuf>,
    /// Open the written HTML in the default browser
    #[arg(long)]
    open: bool,
    /// Replace project names and session titles with placeholders
    #[arg(long)]
    redact: bool,
    /// Remove every dollar amount
    #[arg(long)]
    hide_cost: bool,
    /// Render with this HTML template instead of the built-in one
    #[arg(long, value_name = "PATH")]
    template: Option<PathBuf>,
    /// Do not refresh the index first: write no database at all
    #[arg(long)]
    no_scan: bool,
}

impl App {
    pub(crate) fn report(&mut self, args: ReportArgs) -> Result<()> {
        let options = WeeklyReportOptions {
            week: args.week.clone(),
            date: args.date,
            now_ms: now_ms(),
            redact: args.redact,
            hide_cost: args.hide_cost,
        };
        // a week that is no ISO week or has not started: refused before anything is touched
        report::report_week(&options, &chrono::Local).map_err(usage)?;
        let json = args.json;
        let result = self.write_report(args, &options);
        self.fail_as_json(json, result)
    }

    fn write_report(&mut self, args: ReportArgs, options: &WeeklyReportOptions) -> Result<()> {
        // read before the scan: a wrong path fails at once
        let template = args
            .template
            .as_ref()
            .map(|path| std::fs::read_to_string(path).with_context(|| format!("read {}", path.display())).map_err(plain))
            .transpose()?;
        // brings the index up to date; the report itself reads it read-only, so with --no-scan
        // nothing opens it for writing (`open_db` would create, rebuild or salvage)
        if !args.no_scan {
            drop(self.open_db_refreshed(true)?);
        }
        let data = report::build_weekly_report(&self.db_path, options).map_err(plain)?;
        if args.json {
            return self.report_json(&data, args.out);
        }
        let path = report::write_weekly_report(&self.db_path, &data, args.out.as_deref(), template.as_deref()).map_err(plain)?;
        writeln!(self.out, "{}\n{}", path.display(), report::headline(&data))?;
        if args.open {
            open_in_browser(&path)?;
        }
        Ok(())
    }

    fn report_json(&mut self, data: &WeeklyReport, out: Option<PathBuf>) -> Result<()> {
        let text = serde_json::to_string_pretty(data)? + "\n";
        match out {
            Some(path) => {
                report::write_file(&path, text.as_bytes()).map_err(plain)?;
                writeln!(self.out, "{}", path.display())?;
            }
            None => self.out.write_all(text.as_bytes())?,
        }
        Ok(())
    }
}

/// `main` prints only the outermost message: put the causes in it.
fn plain(e: anyhow::Error) -> anyhow::Error {
    anyhow::anyhow!("{}", crate::with_causes(&e))
}

fn open_in_browser(path: &std::path::Path) -> Result<()> {
    let status = std::process::Command::new("open").arg(path).status().context("run open")?;
    if !status.success() {
        bail!("open {} failed", path.display());
    }
    Ok(())
}
