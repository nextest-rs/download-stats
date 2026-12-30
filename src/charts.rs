// Copyright (c) The nextest Contributors
// SPDX-License-Identifier: MIT OR Apache-2.0

//! Chart generation for download statistics visualization.

use crate::canvas::{Canvas, HEIGHT, Point, Typeface, WIDTH};
use anyhow::{Context, Result};
use camino::Utf8Path;
use chrono::{Datelike, Days, Months, NaiveDate};
use plotters::style::{Color, RGBColor, text_anchor::HPos};
use rusqlite::Connection;

// Colors: based on the nexte.st theme, which uses a deep teal with a muted rose accent.
const TEXT_PRIMARY: RGBColor = RGBColor(0, 68, 85); // The site's primary color, #045.
const TEXT_SECONDARY: RGBColor = RGBColor(79, 106, 115);
const GRID_COLOR: RGBColor = RGBColor(220, 230, 233);
const AXIS_COLOR: RGBColor = RGBColor(150, 172, 180);

const TEAL: RGBColor = RGBColor(0, 122, 153);
const ROSE: RGBColor = RGBColor(166, 58, 80);
const AMBER: RGBColor = RGBColor(208, 117, 10);
const VIOLET: RGBColor = RGBColor(156, 123, 210);
const GREEN: RGBColor = RGBColor(73, 164, 120);
const GRAY: RGBColor = RGBColor(138, 153, 158);

// Each source has the same color in every chart.
const GITHUB_COLOR: RGBColor = TEAL;
const CRATES_COLOR: RGBColor = ROSE;

// A band can shrink until the bands on either side of it touch, so every pair of these colors
// must be easy to tell apart, including for people with red-green color blindness.
const VERSION_COLORS: [RGBColor; 5] = [TEAL, ROSE, AMBER, VIOLET, GREEN];
const OTHER_VERSIONS_COLOR: RGBColor = GRAY;

// About four months.
const VERSION_CHART_WEEKS: usize = 18;

const LINE_WIDTH: f64 = 3.0;
// The area under a line is a faint wash, so that the line itself stands out.
const WASH_OPACITY: f64 = 0.08;
const BAND_OPACITY: f64 = 0.22;

/// Generate all charts from the database.
pub fn generate_all_charts(conn: &Connection, output_dir: &Utf8Path) -> Result<()> {
    std::fs::create_dir_all(output_dir.as_std_path())
        .with_context(|| format!("failed to create output directory at {}", output_dir))?;

    println!("\nGenerating charts...");

    generate_weekly_trends(conn, &output_dir.join("weekly-trends.png"))?;
    generate_cumulative_github(conn, &output_dir.join("cumulative-total.png"))?;
    generate_github_by_version(conn, &output_dir.join("github-by-version.png"))?;
    generate_source_comparison(conn, &output_dir.join("source-comparison.png"))?;
    generate_downloads_badge(conn, &output_dir.join("downloads-badge.svg"))?;

    println!("  Charts saved to {}.", output_dir);
    Ok(())
}

/// The coordinate system of a chart, with dates from left to right and downloads from bottom
/// to top.
struct Plot<'a, 'b> {
    canvas: &'a Canvas<'b>,
    min_date: NaiveDate,
    max_date: NaiveDate,
    max_downloads: i64,
}

impl<'a, 'b> Plot<'a, 'b> {
    const MARGIN: f64 = 60.0;
    const LEFT: f64 = 130.0;
    // This leaves space for labels at the ends of the lines.
    const RIGHT: f64 = WIDTH - 190.0;
    const TOP: f64 = 190.0;
    const BOTTOM: f64 = HEIGHT - 90.0;

    /// Draws the title and axes for a chart.
    fn new(
        canvas: &'a Canvas<'b>,
        title: &str,
        subtitle: &str,
        (min_date, max_date): (NaiveDate, NaiveDate),
        max_downloads: i64,
    ) -> Result<Self> {
        let plot = Self {
            canvas,
            min_date,
            max_date,
            max_downloads: max_downloads.max(1),
        };

        canvas.text(
            title,
            (Self::MARGIN, 88.0),
            HPos::Left,
            Typeface::FigtreeLight,
            42.0,
            TEXT_PRIMARY,
        )?;
        canvas.text(
            subtitle,
            (Self::MARGIN, 128.0),
            HPos::Left,
            Typeface::Inter,
            20.0,
            TEXT_SECONDARY,
        )?;
        plot.draw_downloads_axis()?;
        plot.draw_date_axis()?;

        Ok(plot)
    }

    fn draw_downloads_axis(&self) -> Result<()> {
        let step = tick_step(self.max_downloads);
        for downloads in (0..=self.max_downloads).step_by(step as usize) {
            let y = self.y(downloads);
            let color = if downloads == 0 {
                AXIS_COLOR
            } else {
                GRID_COLOR
            };
            self.canvas
                .line(&[(Self::LEFT, y), (Self::RIGHT, y)], color, 1.0)?;
            self.canvas.text(
                &format_compact(downloads as u64),
                (Self::MARGIN, y + 6.0),
                HPos::Left,
                Typeface::Inter,
                17.0,
                TEXT_SECONDARY,
            )?;
        }
        Ok(())
    }

    fn draw_date_axis(&self) -> Result<()> {
        const MAX_LABELS: usize = 8;

        let first_of_month = self.min_date - Days::new(self.min_date.day0().into());
        let months: Vec<NaiveDate> = (0..)
            .map_while(|months| first_of_month.checked_add_months(Months::new(months)))
            .skip_while(|month| *month < self.min_date)
            .take_while(|month| *month <= self.max_date)
            .collect();

        let step = months.len().div_ceil(MAX_LABELS).max(1);
        for month in months.into_iter().step_by(step) {
            self.canvas.text(
                &month.format("%b %Y").to_string(),
                (self.x(month), Self::BOTTOM + 34.0),
                HPos::Center,
                Typeface::Inter,
                17.0,
                TEXT_SECONDARY,
            )?;
        }
        Ok(())
    }

    /// Fills the area between two lines, which must have the same dates.
    fn draw_band(
        &self,
        lower: &[(NaiveDate, i64)],
        upper: &[(NaiveDate, i64)],
        color: RGBColor,
        opacity: f64,
    ) -> Result<()> {
        let mut outline = self.points(upper);
        outline.extend(self.points(lower).into_iter().rev());
        self.canvas.fill(&outline, color.mix(opacity))
    }

    /// Fills the area under a line.
    fn draw_wash(&self, series: &[(NaiveDate, i64)], color: RGBColor) -> Result<()> {
        let baseline: Vec<_> = series.iter().map(|(date, _)| (*date, 0)).collect();
        self.draw_band(&baseline, series, color, WASH_OPACITY)
    }

    fn draw_line(&self, series: &[(NaiveDate, i64)], color: RGBColor) -> Result<()> {
        self.canvas.line(&self.points(series), color, LINE_WIDTH)
    }

    /// Draws a line with a dot at the end, labeled with the last value.
    fn draw_labeled_line(
        &self,
        name: &str,
        series: &[(NaiveDate, i64)],
        color: RGBColor,
    ) -> Result<()> {
        self.draw_line(series, color)?;
        if let Some(&(date, downloads)) = series.last() {
            self.canvas.dot((self.x(date), self.y(downloads)), color)?;
            self.draw_end_label(name, downloads, downloads)?;
        }
        Ok(())
    }

    /// Draws a name and value to the right of the chart, at the height of `position`.
    fn draw_end_label(&self, name: &str, downloads: i64, position: i64) -> Result<()> {
        let x = Self::RIGHT + 22.0;
        let y = self.y(position);
        self.canvas.text(
            name,
            (x, y - 8.0),
            HPos::Left,
            Typeface::Inter,
            17.0,
            TEXT_SECONDARY,
        )?;
        self.canvas.text(
            &format_compact(downloads as u64),
            (x, y + 22.0),
            HPos::Left,
            Typeface::FigtreeLight,
            32.0,
            TEXT_PRIMARY,
        )
    }

    /// Draws a legend with a value for each entry, in a row between the subtitle and the chart.
    fn draw_legend(&self, entries: &[(String, i64, RGBColor)]) -> Result<()> {
        const ENTRY_WIDTH: f64 = 210.0;
        const BASELINE: f64 = 170.0;

        for (index, (name, downloads, color)) in entries.iter().enumerate() {
            let left = Self::MARGIN + ENTRY_WIDTH * index as f64;
            let middle = BASELINE - 6.0;
            self.canvas
                .line(&[(left, middle), (left + 24.0, middle)], *color, 4.0)?;
            self.canvas.text(
                name,
                (left + 34.0, BASELINE),
                HPos::Left,
                Typeface::Inter,
                17.0,
                TEXT_SECONDARY,
            )?;
            self.canvas.text(
                &format_compact(*downloads as u64),
                (left + 160.0, BASELINE),
                HPos::Right,
                Typeface::Inter,
                17.0,
                TEXT_PRIMARY,
            )?;
        }
        Ok(())
    }

    fn points(&self, series: &[(NaiveDate, i64)]) -> Vec<Point> {
        series
            .iter()
            .map(|(date, downloads)| (self.x(*date), self.y(*downloads)))
            .collect()
    }

    fn x(&self, date: NaiveDate) -> f64 {
        // If there's only one date, any width will do.
        let total_days = (self.max_date - self.min_date).num_days().max(1);
        let days = (date - self.min_date).num_days();
        Self::LEFT + (Self::RIGHT - Self::LEFT) * days as f64 / total_days as f64
    }

    fn y(&self, downloads: i64) -> f64 {
        Self::BOTTOM - (Self::BOTTOM - Self::TOP) * downloads as f64 / self.max_downloads as f64
    }
}

/// Generate weekly download trends chart (line chart).
fn generate_weekly_trends(conn: &Connection, output_path: &Utf8Path) -> Result<()> {
    let mut stmt = conn.prepare(
        "SELECT week_start, SUM(downloads) as total
         FROM weekly_stats
         WHERE source = 'crates'
         GROUP BY week_start
         ORDER BY week_start ASC",
    )?;

    let data: Vec<(NaiveDate, i64)> = stmt
        .query_map([], |row| {
            let date_str: String = row.get(0)?;
            let downloads: i64 = row.get(1)?;
            let date = NaiveDate::parse_from_str(&date_str, "%Y-%m-%d")
                .map_err(|e| rusqlite::Error::ToSqlConversionFailure(Box::new(e)))?;
            Ok((date, downloads))
        })?
        .collect::<Result<Vec<_>, _>>()?;

    if data.is_empty() {
        return Ok(());
    }

    let (min_date, _) = *data.first().unwrap();
    let (max_date, latest) = *data.last().unwrap();
    let max_downloads = data.iter().map(|(_, d)| *d).max().unwrap();

    Canvas::render(output_path, |canvas| {
        let plot = Plot::new(
            canvas,
            "cargo-nextest weekly downloads: crates.io",
            &weekly_subtitle(latest, max_date),
            (min_date, max_date),
            max_downloads,
        )?;
        plot.draw_wash(&data, CRATES_COLOR)?;
        plot.draw_labeled_line("crates.io", &data, CRATES_COLOR)
    })?;
    println!("  • weekly-trends.png");
    Ok(())
}

/// Generate cumulative GitHub downloads chart.
fn generate_cumulative_github(conn: &Connection, output_path: &Utf8Path) -> Result<()> {
    use std::collections::{HashMap, HashSet};

    let mut dates_set: HashSet<NaiveDate> = HashSet::new();

    let mut github_stmt = conn.prepare(
        "SELECT date, SUM(download_count) as total
         FROM github_snapshots
         GROUP BY date
         ORDER BY date ASC",
    )?;

    let github_data: HashMap<NaiveDate, i64> = github_stmt
        .query_map([], |row| {
            let date_str: String = row.get(0)?;
            let downloads: i64 = row.get(1)?;
            let date = NaiveDate::parse_from_str(&date_str, "%Y-%m-%d")
                .map_err(|e| rusqlite::Error::ToSqlConversionFailure(Box::new(e)))?;
            Ok((date, downloads))
        })?
        .collect::<Result<HashMap<_, _>, _>>()?;

    dates_set.extend(github_data.keys());

    let mut crates_stmt = conn.prepare(
        "SELECT date, SUM(total_downloads) as total
         FROM crates_metadata
         GROUP BY date
         ORDER BY date ASC",
    )?;

    let crates_data: HashMap<NaiveDate, i64> = crates_stmt
        .query_map([], |row| {
            let date_str: String = row.get(0)?;
            let downloads: i64 = row.get(1)?;
            let date = NaiveDate::parse_from_str(&date_str, "%Y-%m-%d")
                .map_err(|e| rusqlite::Error::ToSqlConversionFailure(Box::new(e)))?;
            Ok((date, downloads))
        })?
        .collect::<Result<HashMap<_, _>, _>>()?;

    dates_set.extend(crates_data.keys());

    if dates_set.is_empty() {
        return Ok(());
    }

    let mut dates: Vec<NaiveDate> = dates_set.into_iter().collect();
    dates.sort();

    let min_date = *dates.first().unwrap();
    let max_date = *dates.last().unwrap();

    let github_series: Vec<(NaiveDate, i64)> = dates
        .iter()
        .map(|d| (*d, github_data.get(d).copied().unwrap_or(0)))
        .collect();

    let stacked_series: Vec<(NaiveDate, i64)> = dates
        .iter()
        .map(|d| {
            let github = github_data.get(d).copied().unwrap_or(0);
            let crates = crates_data.get(d).copied().unwrap_or(0);
            (*d, github + crates)
        })
        .collect();
    let max_total = stacked_series.iter().map(|(_, d)| *d).max().unwrap();

    let baseline: Vec<(NaiveDate, i64)> = dates.iter().map(|d| (*d, 0)).collect();
    let (_, latest_github) = *github_series.last().unwrap();
    let (_, latest_total) = *stacked_series.last().unwrap();

    Canvas::render(output_path, |canvas| {
        let plot = Plot::new(
            canvas,
            "cargo-nextest cumulative downloads: all sources",
            &cumulative_subtitle(latest_total, max_date),
            (min_date, max_date),
            max_total,
        )?;
        plot.draw_band(&baseline, &github_series, GITHUB_COLOR, BAND_OPACITY)?;
        plot.draw_band(&github_series, &stacked_series, CRATES_COLOR, BAND_OPACITY)?;
        plot.draw_line(&stacked_series, CRATES_COLOR)?;
        plot.draw_line(&github_series, GITHUB_COLOR)?;

        // Each label goes next to the middle of its band.
        plot.draw_end_label("GitHub", latest_github, latest_github / 2)?;
        plot.draw_end_label(
            "crates.io",
            latest_total - latest_github,
            (latest_github + latest_total) / 2,
        )
    })?;
    println!("  • cumulative-total.png");
    Ok(())
}

/// Version info for chart categorization.
#[derive(Debug, Clone)]
struct VersionInfo {
    tag: String,
    version: semver::Version,
}

/// Generate weekly GitHub downloads by version chart (stacked area).
fn generate_github_by_version(conn: &Connection, output_path: &Utf8Path) -> Result<()> {
    use std::collections::{BTreeMap, HashMap};

    let mut tag_stmt = conn.prepare(
        "SELECT release_tag, SUM(download_count) as total
         FROM github_snapshots
         WHERE date = (SELECT MAX(date) FROM github_snapshots)
           AND release_tag LIKE 'cargo-nextest-%'
         GROUP BY release_tag
         ORDER BY release_tag DESC",
    )?;

    let all_tags: Vec<(String, i64)> = tag_stmt
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<Result<Vec<_>, _>>()?;

    if all_tags.is_empty() {
        return Ok(());
    }

    let mut versions: Vec<(VersionInfo, i64)> = all_tags
        .into_iter()
        .filter_map(|(tag, downloads)| {
            tag.strip_prefix("cargo-nextest-")
                .and_then(|v| semver::Version::parse(v).ok())
                .map(|version| (VersionInfo { tag, version }, downloads))
        })
        .collect();

    versions.sort_by(|a, b| b.0.version.cmp(&a.0.version));

    // Filter out versions with trivial downloads (<10k or <0.5% of max), keep the most recent ones.
    let max_downloads = versions.iter().map(|(_, d)| *d).max().unwrap_or(0);
    let threshold = (max_downloads as f64 * 0.005).max(10_000.0) as i64;

    let top_versions: Vec<VersionInfo> = versions
        .into_iter()
        .filter(|(_, downloads)| *downloads >= threshold)
        .take(VERSION_COLORS.len())
        .map(|(info, _)| info)
        .collect();

    let mut stmt = conn.prepare(
        "SELECT week_start, identifier, downloads
         FROM weekly_stats
         WHERE source = 'github'",
    )?;
    let rows = stmt.query_map([], |row| {
        let date_str: String = row.get(0)?;
        let tag: String = row.get(1)?;
        let downloads: i64 = row.get(2)?;
        let date = NaiveDate::parse_from_str(&date_str, "%Y-%m-%d")
            .map_err(|e| rusqlite::Error::ToSqlConversionFailure(Box::new(e)))?;
        Ok((date, tag, downloads))
    })?;

    let mut downloads_by_week: BTreeMap<NaiveDate, HashMap<String, i64>> = BTreeMap::new();
    for row in rows {
        let (week_start, tag, downloads) = row?;
        downloads_by_week
            .entry(week_start)
            .or_default()
            .insert(tag, downloads);
    }

    // Only the most recent versions have their own colors, so older weeks would be all gray.
    let skipped_weeks = downloads_by_week.len().saturating_sub(VERSION_CHART_WEEKS);
    let weeks: Vec<(NaiveDate, HashMap<String, i64>)> =
        downloads_by_week.into_iter().skip(skipped_weeks).collect();

    let totals: Vec<(NaiveDate, i64)> = weeks
        .iter()
        .map(|(week_start, downloads)| (*week_start, downloads.values().sum()))
        .collect();
    let (Some(&(min_date, _)), Some(&(max_date, latest_total))) = (totals.first(), totals.last())
    else {
        return Ok(());
    };
    let max_downloads = totals.iter().map(|(_, d)| *d).max().unwrap();

    Canvas::render(output_path, |canvas| {
        let plot = Plot::new(
            canvas,
            "cargo-nextest weekly downloads by version: GitHub releases",
            &weekly_subtitle(latest_total, max_date),
            (min_date, max_date),
            max_downloads,
        )?;

        // Draw the bands from top to bottom, starting with the newest version. Whatever is left
        // at the end belongs to all the other versions.
        let mut legend = Vec::new();
        let mut upper = totals;
        for (info, color) in top_versions.iter().zip(VERSION_COLORS) {
            let version_downloads: Vec<i64> = weeks
                .iter()
                .map(|(_, downloads)| downloads.get(&info.tag).copied().unwrap_or(0))
                .collect();
            let lower: Vec<(NaiveDate, i64)> = upper
                .iter()
                .zip(&version_downloads)
                .map(|((date, total), downloads)| (*date, total - downloads))
                .collect();

            // Start each band just before the version was released. Otherwise, the lines would
            // cover each other along the top of the chart.
            let start = version_downloads
                .iter()
                .position(|downloads| *downloads > 0)
                .unwrap_or(weeks.len())
                .saturating_sub(1);
            plot.draw_band(&lower[start..], &upper[start..], color, BAND_OPACITY)?;
            plot.draw_line(&upper[start..], color)?;

            let latest = version_downloads.last().copied().unwrap_or(0);
            legend.push((info.version.to_string(), latest, color));
            upper = lower;
        }

        let baseline: Vec<(NaiveDate, i64)> = upper.iter().map(|(date, _)| (*date, 0)).collect();
        plot.draw_band(&baseline, &upper, OTHER_VERSIONS_COLOR, BAND_OPACITY)?;
        plot.draw_line(&upper, OTHER_VERSIONS_COLOR)?;
        let latest_other = upper.last().map_or(0, |(_, downloads)| *downloads);
        legend.push(("Other".to_string(), latest_other, OTHER_VERSIONS_COLOR));

        plot.draw_legend(&legend)
    })?;
    println!("  • github-by-version.png");
    Ok(())
}

/// Generate source comparison chart (GitHub vs crates.io).
fn generate_source_comparison(conn: &Connection, output_path: &Utf8Path) -> Result<()> {
    let mut stmt = conn.prepare(
        "SELECT week_start, source, SUM(downloads) as total
         FROM weekly_stats
         GROUP BY week_start, source
         ORDER BY week_start ASC, source ASC",
    )?;

    let mut crates_data: Vec<(NaiveDate, i64)> = Vec::new();
    let mut github_data: Vec<(NaiveDate, i64)> = Vec::new();

    let rows = stmt.query_map([], |row| {
        let date_str: String = row.get(0)?;
        let source: String = row.get(1)?;
        let downloads: i64 = row.get(2)?;
        let date = NaiveDate::parse_from_str(&date_str, "%Y-%m-%d")
            .map_err(|e| rusqlite::Error::ToSqlConversionFailure(Box::new(e)))?;
        Ok((date, source, downloads))
    })?;

    for row in rows {
        let (date, source, downloads) = row?;
        match source.as_str() {
            "crates" => crates_data.push((date, downloads)),
            "github" => github_data.push((date, downloads)),
            _ => {}
        }
    }

    if crates_data.is_empty() && github_data.is_empty() {
        return Ok(());
    }

    let all_dates: Vec<_> = crates_data
        .iter()
        .chain(github_data.iter())
        .map(|(d, _)| *d)
        .collect();
    let min_date = *all_dates.iter().min().unwrap();
    let max_date = *all_dates.iter().max().unwrap();

    let max_downloads = crates_data
        .iter()
        .chain(github_data.iter())
        .map(|(_, d)| *d)
        .max()
        .unwrap();

    let latest_total = crates_data
        .iter()
        .chain(github_data.iter())
        .filter(|(date, _)| *date == max_date)
        .map(|(_, downloads)| *downloads)
        .sum();

    Canvas::render(output_path, |canvas| {
        let plot = Plot::new(
            canvas,
            "cargo-nextest weekly downloads by source",
            &weekly_subtitle(latest_total, max_date),
            (min_date, max_date),
            max_downloads,
        )?;
        plot.draw_labeled_line("crates.io", &crates_data, CRATES_COLOR)?;
        plot.draw_labeled_line("GitHub", &github_data, GITHUB_COLOR)
    })?;
    println!("  • source-comparison.png");
    Ok(())
}

/// Generate a downloads badge SVG showing total downloads across all sources.
fn generate_downloads_badge(conn: &Connection, output_path: &Utf8Path) -> Result<()> {
    let github_total: i64 = conn
        .query_row(
            "SELECT COALESCE(SUM(download_count), 0)
             FROM github_snapshots
             WHERE date = (SELECT MAX(date) FROM github_snapshots)",
            [],
            |row| row.get(0),
        )
        .unwrap_or(0);

    let crates_total: i64 = conn
        .query_row(
            "SELECT COALESCE(SUM(total_downloads), 0)
             FROM crates_metadata
             WHERE date = (SELECT MAX(date) FROM crates_metadata)",
            [],
            |row| row.get(0),
        )
        .unwrap_or(0);

    let total = (github_total + crates_total) as u64;
    let total_str = format_number(total);

    let label = "downloads";
    let label_width = 75;
    let value_width = total_str.len() * 7 + 20;
    let total_width = label_width + value_width;
    let label_x = label_width / 2;
    let value_x = label_width + value_width / 2;

    let svg = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{total_width}\" height=\"20\">
  <linearGradient id=\"b\" x2=\"0\" y2=\"100%\">
    <stop offset=\"0\" stop-color=\"#bbb\" stop-opacity=\".1\"/>
    <stop offset=\"1\" stop-opacity=\".1\"/>
  </linearGradient>
  <mask id=\"a\">
    <rect width=\"{total_width}\" height=\"20\" rx=\"3\" fill=\"#fff\"/>
  </mask>
  <g mask=\"url(#a)\">
    <path fill=\"#555\" d=\"M0 0h{label_width}v20H0z\"/>
    <path fill=\"#06677f\" d=\"M{label_width} 0h{value_width}v20H{label_width}z\"/>
    <path fill=\"url(#b)\" d=\"M0 0h{total_width}v20H0z\"/>
  </g>
  <g fill=\"#fff\" text-anchor=\"middle\" font-family=\"Verdana,Geneva,DejaVu Sans,sans-serif\" font-size=\"11\">
    <text x=\"{label_x_shadow}\" y=\"15\" fill=\"#010101\" fill-opacity=\".3\">{label}</text>
    <text x=\"{label_x}\" y=\"14\">{label}</text>
    <text x=\"{value_x_shadow}\" y=\"15\" fill=\"#010101\" fill-opacity=\".3\">{total_str}</text>
    <text x=\"{value_x}\" y=\"14\">{total_str}</text>
  </g>
</svg>",
        label_x_shadow = label_x + 1,
        value_x_shadow = value_x + 1,
    );

    std::fs::write(output_path.as_std_path(), svg)
        .with_context(|| format!("failed to write badge to {}", output_path))?;

    println!("  • downloads-badge.svg ({} total)", total_str);
    Ok(())
}

fn weekly_subtitle(downloads: i64, week_start: NaiveDate) -> String {
    format!(
        "{} downloads in the week of {}",
        format_compact(downloads as u64),
        week_start.format("%B %-d, %Y")
    )
}

fn cumulative_subtitle(downloads: i64, date: NaiveDate) -> String {
    format!(
        "{} downloads as of {}",
        format_compact(downloads as u64),
        date.format("%B %-d, %Y")
    )
}

/// Returns a round number that divides the range from 0 to `max` into at most five parts.
fn tick_step(max: i64) -> i64 {
    let mut power = 1;
    loop {
        for multiple in [1, 2, 5] {
            let step = multiple * power;
            if max / step < 5 {
                return step;
            }
        }
        power *= 10;
    }
}

/// Format a number with up to three significant digits, such as `3.56M`.
fn format_compact(n: u64) -> String {
    // These limits are where rounding would otherwise produce `1000` or `1000K`.
    let (value, suffix) = if n < 1_000 {
        return n.to_string();
    } else if n < 999_500 {
        (n as f64 / 1e3, "K")
    } else {
        (n as f64 / 1e6, "M")
    };

    let decimals = if value < 9.995 {
        2
    } else if value < 99.95 {
        1
    } else {
        0
    };
    let number = format!("{value:.decimals$}");
    let number = if number.contains('.') {
        number.trim_end_matches('0').trim_end_matches('.')
    } else {
        &number
    };
    format!("{number}{suffix}")
}

/// Format a number with thousands separators.
fn format_number(n: u64) -> String {
    let s = n.to_string();
    let mut result = String::new();
    let mut count = 0;

    for c in s.chars().rev() {
        if count > 0 && count % 3 == 0 {
            result.push(',');
        }
        result.push(c);
        count += 1;
    }

    result.chars().rev().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_format_compact() {
        let cases = [
            (0, "0"),
            (999, "999"),
            (1_000, "1K"),
            (128_906, "129K"),
            (200_000, "200K"),
            (999_499, "999K"),
            (999_500, "1M"),
            (3_561_548, "3.56M"),
            (9_995_000, "10M"),
            (62_050_211, "62.1M"),
            (100_000_000, "100M"),
        ];
        for (n, expected) in cases {
            assert_eq!(format_compact(n), expected, "formatted {n}");
        }
    }

    #[test]
    fn test_tick_step() {
        let cases = [
            (1, 1),
            (4, 1),
            (5, 2),
            (257_780, 100_000),
            (3_561_548, 1_000_000),
            (77_012_088, 20_000_000),
        ];
        for (max, expected) in cases {
            assert_eq!(tick_step(max), expected, "computed step for {max}");
        }
    }
}
