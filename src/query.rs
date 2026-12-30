// Copyright (c) The nextest Contributors
// SPDX-License-Identifier: MIT OR Apache-2.0

//! Query and export functionality for download statistics.

use crate::{aggregate::WeeklyStats, data::DownloadData, format::format_number};
use anyhow::{Context, Result, bail};
use camino::Utf8Path;
use chrono::NaiveDate;
use clap::ValueEnum;
use serde_json::{Value, json};
use std::{collections::BTreeMap, fs};

/// Where downloads came from.
#[derive(Clone, Copy, Debug, ValueEnum)]
pub enum Source {
    Github,
    Crates,
    All,
}

impl Source {
    fn weekly_totals(self, weekly: &WeeklyStats) -> BTreeMap<NaiveDate, u64> {
        match self {
            Self::Github => weekly.github_totals(),
            Self::Crates => weekly.crates_io_totals(),
            Self::All => weekly.combined_totals(),
        }
    }
}

/// A table that can be exported.
#[derive(Clone, Copy, Debug, ValueEnum)]
pub enum Table {
    /// Weekly downloads of each crate and GitHub release
    Weekly,
    /// Daily downloads from crates.io
    Daily,
    /// Cumulative downloads of each GitHub release asset
    Github,
}

impl Table {
    fn columns(self) -> [&'static str; 4] {
        match self {
            Self::Weekly => ["week_start", "source", "identifier", "downloads"],
            Self::Daily => ["date", "crate_name", "version", "downloads"],
            Self::Github => ["date", "release_tag", "asset_name", "download_count"],
        }
    }

    fn rows(self, data: &DownloadData) -> Vec<[Value; 4]> {
        let mut rows = Vec::new();
        match self {
            Self::Weekly => {
                let weekly = WeeklyStats::new(data);
                for (source, weeks) in [("crates", weekly.crates_io), ("github", weekly.github)] {
                    for (week_start, downloads) in weeks {
                        for (identifier, downloads) in downloads {
                            rows.push([
                                json!(week_start),
                                json!(source),
                                json!(identifier),
                                json!(downloads),
                            ]);
                        }
                    }
                }
            }
            Self::Daily => {
                for downloads in &data.crates_io.crates {
                    let crate_name = &downloads.name;
                    for day in &downloads.daily {
                        let date = day.date;
                        // An empty version stands for all the versions that aren't listed.
                        rows.push([json!(date), json!(crate_name), json!(""), json!(day.other)]);
                        for (version, downloads) in &day.versions {
                            rows.push([
                                json!(date),
                                json!(crate_name),
                                json!(version.to_string()),
                                json!(downloads),
                            ]);
                        }
                    }
                }
            }
            Self::Github => {
                for snapshot in &data.github {
                    for release in &snapshot.releases {
                        for (asset_name, downloads) in &release.assets {
                            rows.push([
                                json!(snapshot.date()),
                                json!(release.tag),
                                json!(asset_name),
                                json!(downloads),
                            ]);
                        }
                    }
                }
            }
        }
        rows
    }
}

pub fn query_weekly(weekly: &WeeklyStats, limit: usize, source: Source) {
    println!("\n{:<12} {:>15}", "Week", "Downloads");
    println!("{}", "=".repeat(30));

    for (week_start, downloads) in source.weekly_totals(weekly).iter().rev().take(limit) {
        println!(
            "{:<12} {:>15}",
            week_start.to_string(),
            format_number(*downloads)
        );
    }
}

pub fn query_total(weekly: &WeeklyStats, source: Source) {
    let description = match source {
        Source::Github => "GitHub releases (tracked period)",
        Source::Crates => "crates.io (tracked period)",
        Source::All => "All sources (tracked period)",
    };
    let total = source.weekly_totals(weekly).values().sum();

    println!("\nTotal downloads");
    println!("  Source: {}", description);
    println!("  Total:  {}", format_number(total));
}

pub fn query_latest(data: &DownloadData, weekly: &WeeklyStats) -> Result<()> {
    let weeks = weekly.combined_totals();
    let (Some((first_week, _)), Some((last_week, _))) =
        (weeks.first_key_value(), weeks.last_key_value())
    else {
        bail!("no complete week has been collected yet");
    };

    println!("\nLatest statistics\n");

    if let Some((week_start, downloads)) = weekly.crates_io_totals().last_key_value() {
        println!("Latest week: {}", week_start);
        println!("  crates.io: {}", format_number(*downloads));
    }
    if let Some(snapshot) = data.github.last() {
        println!(
            "  GitHub (cumulative): {}",
            format_number(snapshot.total_downloads())
        );
    }

    println!("\nData coverage: {} to {}", first_week, last_week);
    Ok(())
}

pub fn export_csv(data: &DownloadData, output: &Utf8Path, table: Table) -> Result<()> {
    let mut csv = table.columns().join(",");
    csv.push('\n');
    for row in table.rows(data) {
        let values = row.map(|value| match value {
            Value::String(s) => s,
            value => value.to_string(),
        });
        csv.push_str(&values.join(","));
        csv.push('\n');
    }
    write_export(output, &csv)
}

pub fn export_json(data: &DownloadData, output: &Utf8Path, table: Table) -> Result<()> {
    let records: Vec<Value> = table
        .rows(data)
        .into_iter()
        .map(|row| {
            let columns = table.columns().map(String::from);
            Value::Object(columns.into_iter().zip(row).collect())
        })
        .collect();
    write_export(output, &serde_json::to_string_pretty(&records)?)
}

fn write_export(output: &Utf8Path, contents: &str) -> Result<()> {
    fs::write(output, contents).with_context(|| format!("failed to write to {}", output))?;
    println!("Exported to {}.", output);
    Ok(())
}
