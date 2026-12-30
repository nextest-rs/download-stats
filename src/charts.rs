// Copyright (c) The nextest Contributors
// SPDX-License-Identifier: MIT OR Apache-2.0

//! Chart generation for download statistics visualization.

use crate::{
    aggregate::WeeklyStats,
    canvas::{Background, Canvas, Point, Typeface},
    data::{DownloadData, GithubSnapshot, ReleaseDownloads},
    format::{format_compact, format_number},
};
use anyhow::{Context, Result};
use camino::Utf8Path;
use chrono::{Datelike, Days, Months, NaiveDate};
use plotters::style::{Color, RGBColor, text_anchor::HPos};
use std::collections::{BTreeMap, BTreeSet};

const WIDTH: f64 = 1600.0;
const HEIGHT: f64 = 900.0;

// About four months.
const VERSION_CHART_WEEKS: usize = 18;

const LINE_WIDTH: f64 = 3.0;
// The area under a line is a faint wash, so that the line itself stands out.
const WASH_OPACITY: f64 = 0.08;
const BAND_OPACITY: f64 = 0.22;

/// The colors of a chart, based on the nexte.st theme.
struct Theme {
    /// Added to the names of chart files.
    file_suffix: &'static str,
    background: Background,
    text_primary: RGBColor,
    text_secondary: RGBColor,
    grid: RGBColor,
    axis: RGBColor,
    // Each source has the same color in every chart.
    github: RGBColor,
    crates_io: RGBColor,
    // A band can shrink until the bands on either side of it touch, so every pair of these
    // colors must be easy to tell apart, including for people with red-green color blindness.
    versions: [RGBColor; 5],
    other_versions: RGBColor,
}

impl Theme {
    fn light() -> Self {
        let teal = RGBColor(0, 122, 153);
        let rose = RGBColor(166, 58, 80);
        let amber = RGBColor(208, 117, 10);
        let violet = RGBColor(156, 123, 210);
        let green = RGBColor(73, 164, 120);
        Self {
            file_suffix: "",
            background: Background::new(WIDTH, HEIGHT, RGBColor(255, 255, 255), 0.12),
            text_primary: RGBColor(0, 68, 85), // The site's primary color, #045.
            text_secondary: RGBColor(79, 106, 115),
            grid: RGBColor(220, 230, 233),
            axis: RGBColor(150, 172, 180),
            github: teal,
            crates_io: rose,
            versions: [teal, rose, amber, violet, green],
            other_versions: RGBColor(138, 153, 158),
        }
    }

    fn dark() -> Self {
        let teal = RGBColor(51, 162, 185);
        let rose = RGBColor(218, 91, 121);
        let amber = RGBColor(196, 146, 49);
        let violet = RGBColor(128, 110, 208);
        let green = RGBColor(70, 131, 56);
        Self {
            file_suffix: "-dark",
            background: Background::new(WIDTH, HEIGHT, RGBColor(11, 12, 15), 0.3), // The site's dark background.
            text_primary: RGBColor(114, 184, 202), // The site's teal in dark mode.
            text_secondary: RGBColor(143, 163, 170),
            grid: RGBColor(33, 41, 45),
            axis: RGBColor(74, 91, 97),
            github: teal,
            crates_io: rose,
            versions: [teal, rose, amber, violet, green],
            other_versions: RGBColor(122, 136, 141),
        }
    }
}

/// Generate all charts from the collected data.
pub fn generate_all_charts(data: &DownloadData, output_dir: &Utf8Path) -> Result<()> {
    std::fs::create_dir_all(output_dir)
        .with_context(|| format!("failed to create output directory at {}", output_dir))?;

    println!("\nGenerating charts...");
    let weekly = WeeklyStats::new(data);

    for theme in [Theme::light(), Theme::dark()] {
        generate_weekly_trends(&theme, &weekly, output_dir)?;
        generate_cumulative_total(&theme, data, output_dir)?;
        generate_github_by_version(&theme, data, &weekly, output_dir)?;
        generate_source_comparison(&theme, &weekly, output_dir)?;
    }
    generate_social_card(&weekly, output_dir)?;
    generate_downloads_badge(data, &output_dir.join("downloads-badge.svg"))?;

    println!("  Charts saved to {}.", output_dir);
    Ok(())
}

/// The coordinate system of a chart, with dates from left to right and downloads from bottom
/// to top.
struct Plot<'a, 'b> {
    canvas: &'a Canvas<'b>,
    theme: &'a Theme,
    min_date: NaiveDate,
    max_date: NaiveDate,
    max_downloads: u64,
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
        theme: &'a Theme,
        title: &str,
        subtitle: &str,
        (min_date, max_date): (NaiveDate, NaiveDate),
        max_downloads: u64,
    ) -> Result<Self> {
        let plot = Self {
            canvas,
            theme,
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
            theme.text_primary,
        )?;
        canvas.text(
            subtitle,
            (Self::MARGIN, 128.0),
            HPos::Left,
            Typeface::Inter,
            20.0,
            theme.text_secondary,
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
                self.theme.axis
            } else {
                self.theme.grid
            };
            self.canvas
                .line(&[(Self::LEFT, y), (Self::RIGHT, y)], color, 1.0)?;
            self.canvas.text(
                &format_compact(downloads),
                (Self::MARGIN, y + 6.0),
                HPos::Left,
                Typeface::Inter,
                17.0,
                self.theme.text_secondary,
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
                self.theme.text_secondary,
            )?;
        }
        Ok(())
    }

    /// Fills the area between two lines, which must have the same dates.
    fn draw_band(
        &self,
        lower: &[(NaiveDate, u64)],
        upper: &[(NaiveDate, u64)],
        color: RGBColor,
        opacity: f64,
    ) -> Result<()> {
        let mut outline = self.points(upper);
        outline.extend(self.points(lower).into_iter().rev());
        self.canvas.fill(&outline, color.mix(opacity))
    }

    /// Fills the area under a line.
    fn draw_area(&self, series: &[(NaiveDate, u64)], color: RGBColor, opacity: f64) -> Result<()> {
        let baseline: Vec<_> = series.iter().map(|(date, _)| (*date, 0)).collect();
        self.draw_band(&baseline, series, color, opacity)
    }

    fn draw_line(&self, series: &[(NaiveDate, u64)], color: RGBColor) -> Result<()> {
        self.canvas.line(&self.points(series), color, LINE_WIDTH)
    }

    /// Draws a line with a dot at the end, labeled with the last value.
    fn draw_labeled_line(
        &self,
        name: &str,
        series: &[(NaiveDate, u64)],
        color: RGBColor,
    ) -> Result<()> {
        self.draw_line(series, color)?;
        if let Some(&(date, downloads)) = series.last() {
            self.canvas
                .dot((self.x(date), self.y(downloads)), color, 5.0)?;
            self.draw_end_label(name, downloads, downloads)?;
        }
        Ok(())
    }

    /// Draws a name and value to the right of the chart, at the height of `position`.
    fn draw_end_label(&self, name: &str, downloads: u64, position: u64) -> Result<()> {
        let x = Self::RIGHT + 22.0;
        let y = self.y(position);
        self.canvas.text(
            name,
            (x, y - 8.0),
            HPos::Left,
            Typeface::Inter,
            17.0,
            self.theme.text_secondary,
        )?;
        self.canvas.text(
            &format_compact(downloads),
            (x, y + 22.0),
            HPos::Left,
            Typeface::FigtreeLight,
            32.0,
            self.theme.text_primary,
        )
    }

    /// Draws a legend with a value for each entry, in a row between the subtitle and the chart.
    fn draw_legend(&self, entries: &[(String, u64, RGBColor)]) -> Result<()> {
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
                self.theme.text_secondary,
            )?;
            self.canvas.text(
                &format_compact(*downloads),
                (left + 160.0, BASELINE),
                HPos::Right,
                Typeface::Inter,
                17.0,
                self.theme.text_primary,
            )?;
        }
        Ok(())
    }

    fn points(&self, series: &[(NaiveDate, u64)]) -> Vec<Point> {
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

    fn y(&self, downloads: u64) -> f64 {
        Self::BOTTOM - (Self::BOTTOM - Self::TOP) * downloads as f64 / self.max_downloads as f64
    }
}

/// Generate weekly download trends chart (line chart).
fn generate_weekly_trends(
    theme: &Theme,
    weekly: &WeeklyStats,
    output_dir: &Utf8Path,
) -> Result<()> {
    let series = Vec::from_iter(weekly.crates_io_totals());
    let (Some(&(min_date, _)), Some(&(max_date, latest))) = (series.first(), series.last()) else {
        return Ok(());
    };

    let file_name = format!("weekly-trends{}.png", theme.file_suffix);
    Canvas::render(&theme.background, &output_dir.join(&file_name), |canvas| {
        let plot = Plot::new(
            canvas,
            theme,
            "cargo-nextest weekly downloads: crates.io source builds",
            &weekly_subtitle(latest, max_date),
            (min_date, max_date),
            max_value(&series),
        )?;
        plot.draw_area(&series, theme.crates_io, WASH_OPACITY)?;
        plot.draw_labeled_line("crates.io source", &series, theme.crates_io)
    })?;
    println!("  • {file_name}");
    Ok(())
}

/// Generate cumulative downloads chart for all sources (stacked area).
fn generate_cumulative_total(
    theme: &Theme,
    data: &DownloadData,
    output_dir: &Utf8Path,
) -> Result<()> {
    let github_data = data.github_cumulative();
    let crates_data = data.crates_io_cumulative();
    let dates: BTreeSet<NaiveDate> = github_data
        .keys()
        .chain(crates_data.keys())
        .copied()
        .collect();

    let github_series: Vec<(NaiveDate, u64)> = dates
        .iter()
        .map(|d| (*d, github_data.get(d).copied().unwrap_or(0)))
        .collect();

    let stacked_series: Vec<(NaiveDate, u64)> = github_series
        .iter()
        .map(|(d, github)| (*d, github + crates_data.get(d).copied().unwrap_or(0)))
        .collect();

    let (Some(&(_, latest_github)), Some(&(min_date, _)), Some(&(max_date, latest_total))) = (
        github_series.last(),
        stacked_series.first(),
        stacked_series.last(),
    ) else {
        return Ok(());
    };

    let file_name = format!("cumulative-total{}.png", theme.file_suffix);
    Canvas::render(&theme.background, &output_dir.join(&file_name), |canvas| {
        let plot = Plot::new(
            canvas,
            theme,
            "cargo-nextest cumulative downloads: GitHub and crates.io",
            &cumulative_subtitle(latest_total, max_date),
            (min_date, max_date),
            max_value(&stacked_series),
        )?;
        plot.draw_area(&github_series, theme.github, BAND_OPACITY)?;
        plot.draw_band(
            &github_series,
            &stacked_series,
            theme.crates_io,
            BAND_OPACITY,
        )?;
        plot.draw_line(&stacked_series, theme.crates_io)?;
        plot.draw_line(&github_series, theme.github)?;

        // Each label goes next to the middle of its band.
        plot.draw_end_label("GitHub binaries", latest_github, latest_github / 2)?;
        plot.draw_end_label(
            "crates.io source",
            latest_total - latest_github,
            (latest_github + latest_total) / 2,
        )
    })?;
    println!("  • {file_name}");
    Ok(())
}

/// Generate weekly GitHub downloads by version chart (stacked area).
fn generate_github_by_version(
    theme: &Theme,
    data: &DownloadData,
    weekly: &WeeklyStats,
    output_dir: &Utf8Path,
) -> Result<()> {
    let Some(latest_snapshot) = data.github.last() else {
        return Ok(());
    };

    let versions: BTreeMap<semver::Version, &ReleaseDownloads> = latest_snapshot
        .releases
        .iter()
        .filter_map(|release| Some((release.version()?, release)))
        .collect();

    // Filter out versions with trivial downloads (<10k or <0.5% of max), keep the most recent ones.
    let max_downloads = versions
        .values()
        .map(|release| release.total())
        .max()
        .unwrap_or(0);
    let threshold = (max_downloads as f64 * 0.005).max(10_000.0) as u64;
    let top_versions = versions
        .iter()
        .rev()
        .filter(|(_, release)| release.total() >= threshold);

    // Only the most recent versions have their own colors, so older weeks would be all gray.
    let skipped_weeks = weekly.github.len().saturating_sub(VERSION_CHART_WEEKS);
    let weeks: Vec<&BTreeMap<String, u64>> = weekly.github.values().skip(skipped_weeks).collect();
    let totals = Vec::from_iter(weekly.github_totals().into_iter().skip(skipped_weeks));
    let (Some(&(min_date, _)), Some(&(max_date, latest_total))) = (totals.first(), totals.last())
    else {
        return Ok(());
    };

    let file_name = format!("github-by-version{}.png", theme.file_suffix);
    Canvas::render(&theme.background, &output_dir.join(&file_name), |canvas| {
        let plot = Plot::new(
            canvas,
            theme,
            "cargo-nextest weekly downloads by version: GitHub binaries",
            &weekly_subtitle(latest_total, max_date),
            (min_date, max_date),
            max_value(&totals),
        )?;

        // Draw the bands from top to bottom, starting with the newest version. Whatever is left
        // at the end belongs to all the other versions.
        let mut legend = Vec::new();
        let mut upper = totals;
        for ((version, release), color) in top_versions.zip(theme.versions) {
            let version_downloads: Vec<u64> = weeks
                .iter()
                .map(|downloads| downloads.get(&release.tag).copied().unwrap_or(0))
                .collect();
            let lower: Vec<(NaiveDate, u64)> = upper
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
            legend.push((version.to_string(), latest, color));
            upper = lower;
        }

        plot.draw_area(&upper, theme.other_versions, BAND_OPACITY)?;
        plot.draw_line(&upper, theme.other_versions)?;
        let latest_other = upper.last().map_or(0, |(_, downloads)| *downloads);
        legend.push(("Other".to_string(), latest_other, theme.other_versions));

        plot.draw_legend(&legend)
    })?;
    println!("  • {file_name}");
    Ok(())
}

/// Generate source comparison chart (GitHub vs crates.io).
fn generate_source_comparison(
    theme: &Theme,
    weekly: &WeeklyStats,
    output_dir: &Utf8Path,
) -> Result<()> {
    let combined = weekly.combined_totals();
    let (Some((&min_date, _)), Some((&max_date, &latest_total))) =
        (combined.first_key_value(), combined.last_key_value())
    else {
        return Ok(());
    };
    let crates_series = Vec::from_iter(weekly.crates_io_totals());
    let github_series = Vec::from_iter(weekly.github_totals());

    let file_name = format!("source-comparison{}.png", theme.file_suffix);
    Canvas::render(&theme.background, &output_dir.join(&file_name), |canvas| {
        let plot = Plot::new(
            canvas,
            theme,
            "cargo-nextest weekly downloads: GitHub and crates.io",
            &weekly_subtitle(latest_total, max_date),
            (min_date, max_date),
            max_value(&crates_series).max(max_value(&github_series)),
        )?;
        plot.draw_labeled_line("crates.io source", &crates_series, theme.crates_io)?;
        plot.draw_labeled_line("GitHub binaries", &github_series, theme.github)
    })?;
    println!("  • {file_name}");
    Ok(())
}

/// Generate the background of the social media card for the download statistics page.
///
/// The site draws the title and description on top of this image. The size and colors match the
/// other cards on the site.
fn generate_social_card(weekly: &WeeklyStats, output_dir: &Utf8Path) -> Result<()> {
    const CARD_WIDTH: f64 = 2400.0;
    const CARD_HEIGHT: f64 = 1260.0;
    // The space above this is for the number of downloads, so that the line never crosses it.
    const TOP: f64 = 420.0;
    const RIGHT: f64 = CARD_WIDTH - 128.0;

    let background_color = RGBColor(0, 68, 85);
    let line_color = RGBColor(114, 184, 202);
    let dot_color = RGBColor(199, 107, 123);
    let secondary_text_color = RGBColor(179, 199, 204);

    // We have crates.io data from before we started collecting GitHub data. Leave it out, or the
    // total would jump on the first week with both.
    let combined = weekly.combined_totals();
    let Some((&first_github_week, _)) = weekly.github.first_key_value() else {
        return Ok(());
    };
    let totals: Vec<u64> = combined
        .range(first_github_week..)
        .map(|(_, downloads)| *downloads)
        .collect();
    let (Some(&latest), Some(&max)) = (totals.last(), totals.iter().max()) else {
        return Ok(());
    };

    let step = RIGHT / (totals.len() - 1).max(1) as f64;
    let mut points: Vec<Point> = totals
        .iter()
        .enumerate()
        .map(|(week, downloads)| {
            let height = (CARD_HEIGHT - TOP) * *downloads as f64 / max.max(1) as f64;
            (step * week as f64, CARD_HEIGHT - height)
        })
        .collect();
    let end = points[points.len() - 1];

    let background = Background::new(CARD_WIDTH, CARD_HEIGHT, background_color, 0.0);
    Canvas::render(&background, &output_dir.join("social-card.png"), |canvas| {
        canvas.line(&points, line_color, 8.0)?;
        points.extend([(end.0, CARD_HEIGHT), (0.0, CARD_HEIGHT)]);
        canvas.fill(&points, line_color.mix(BAND_OPACITY))?;
        canvas.dot(end, dot_color, 16.0)?;

        canvas.text(
            &format_compact(latest),
            (RIGHT, 250.0),
            HPos::Right,
            Typeface::FigtreeLight,
            170.0,
            RGBColor(255, 255, 255),
        )?;
        canvas.text(
            "downloads/week",
            (RIGHT, 325.0),
            HPos::Right,
            Typeface::Inter,
            52.0,
            secondary_text_color,
        )
    })?;
    println!("  • social-card.png");
    Ok(())
}

/// Generate a downloads badge SVG showing total downloads across all sources.
fn generate_downloads_badge(data: &DownloadData, output_path: &Utf8Path) -> Result<()> {
    let github_total = data
        .github
        .last()
        .map_or(0, GithubSnapshot::total_downloads);
    let crates_io_total = data
        .crates_io_cumulative()
        .last_key_value()
        .map_or(0, |(_, downloads)| *downloads);
    let total_str = format_number(github_total + crates_io_total);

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

    std::fs::write(output_path, svg)
        .with_context(|| format!("failed to write badge to {}", output_path))?;

    println!("  • downloads-badge.svg ({} total)", total_str);
    Ok(())
}

/// Returns the largest value in a series, or 0 if it's empty.
fn max_value(series: &[(NaiveDate, u64)]) -> u64 {
    series.iter().map(|(_, value)| *value).max().unwrap_or(0)
}

fn weekly_subtitle(downloads: u64, week_start: NaiveDate) -> String {
    format!(
        "{} downloads in the week of {}",
        format_compact(downloads),
        week_start.format("%B %-d, %Y")
    )
}

fn cumulative_subtitle(downloads: u64, date: NaiveDate) -> String {
    format!(
        "{} downloads as of {}",
        format_compact(downloads),
        date.format("%B %-d, %Y")
    )
}

/// Returns a round number that divides the range from 0 to `max` into at most five parts.
fn tick_step(max: u64) -> u64 {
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

#[cfg(test)]
mod tests {
    use super::*;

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
