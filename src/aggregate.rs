// Copyright (c) The nextest Contributors
// SPDX-License-Identifier: MIT OR Apache-2.0

//! Weekly aggregation of download statistics.
//!
//! Weeks run from Monday to Sunday. We only store weeks that we have complete data for,
//! because a partial week looks like a sudden drop in downloads.

use crate::db;
use anyhow::{Context, Result};
use chrono::{Datelike, Days, NaiveDate};
use rusqlite::Connection;
use std::collections::{BTreeMap, HashMap};

/// Compute all weekly aggregates, replacing the existing ones.
pub fn compute_all_weekly(conn: &Connection) -> Result<()> {
    let tx = conn
        .unchecked_transaction()
        .context("failed to start transaction")?;
    compute_crates_weekly(&tx).context("failed to compute crates.io weekly aggregates")?;
    compute_github_weekly(&tx).context("failed to compute GitHub weekly aggregates")?;
    tx.commit().context("failed to commit weekly aggregates")?;
    Ok(())
}

/// Compute weekly aggregates for crates.io downloads.
///
/// This sums up daily downloads into weekly buckets.
fn compute_crates_weekly(conn: &Connection) -> Result<()> {
    db::delete_weekly_stats(conn, "crates")?;

    // The day of the most recent collection wasn't over when we collected, so our data for a
    // crate covers the days up to that one, but not the day itself.
    let mut coverage_stmt = conn.prepare(
        "SELECT crate_name, MIN(d.date), (
             SELECT MAX(m.date) FROM crates_metadata m WHERE m.crate_name = d.crate_name
         )
         FROM crates_downloads d
         GROUP BY crate_name",
    )?;
    let coverages = coverage_stmt
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
            ))
        })?
        .collect::<Result<Vec<_>, _>>()
        .context("failed to read the dates covered by crates.io data")?;

    let mut downloads_stmt = conn.prepare(
        "SELECT date, SUM(downloads)
         FROM crates_downloads
         WHERE crate_name = ?1
         GROUP BY date",
    )?;

    for (crate_name, start, end) in coverages {
        let coverage = Coverage {
            start: parse_date(&start)?,
            end: parse_date(&end)?,
        };

        let mut weekly_downloads: BTreeMap<NaiveDate, u64> = BTreeMap::new();
        let rows = downloads_stmt.query_map([&crate_name], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
        })?;
        for row in rows {
            let (date, downloads) = row?;
            let week_start = get_week_start(parse_date(&date)?);
            *weekly_downloads.entry(week_start).or_insert(0) += downloads as u64;
        }

        for (week_start, downloads) in weekly_downloads {
            if coverage.contains_week(week_start) {
                db::insert_weekly_stat(conn, week_start, "crates", &crate_name, downloads)?;
            }
        }
    }

    Ok(())
}

/// Compute weekly aggregates for GitHub release downloads, separately for each release.
///
/// GitHub only provides cumulative counts, so we compute the increase between snapshots and
/// spread it evenly over the days between them. For example, the increase between snapshots
/// on two consecutive Mondays belongs entirely to the week that starts on the first Monday.
/// If no snapshots were taken for several weeks, each of those weeks gets the average.
fn compute_github_weekly(conn: &Connection) -> Result<()> {
    db::delete_weekly_stats(conn, "github")?;

    let mut dates_stmt =
        conn.prepare("SELECT DISTINCT date FROM github_snapshots ORDER BY date")?;
    let mut snapshot_dates = Vec::new();
    for date in dates_stmt.query_map([], |row| row.get::<_, String>(0))? {
        snapshot_dates.push(parse_date(&date?)?);
    }

    let (Some(&first_date), Some(&last_date)) = (snapshot_dates.first(), snapshot_dates.last())
    else {
        return Ok(());
    };
    let coverage = Coverage {
        start: first_date,
        end: last_date,
    };
    let previous_dates: HashMap<NaiveDate, NaiveDate> = snapshot_dates
        .windows(2)
        .map(|pair| (pair[1], pair[0]))
        .collect();

    let mut stmt = conn.prepare(
        "SELECT date, release_tag, asset_name, download_count
         FROM github_snapshots
         ORDER BY release_tag, asset_name, date",
    )?;
    let rows = stmt.query_map([], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
            row.get::<_, i64>(3)?,
        ))
    })?;

    let mut last_seen: HashMap<(String, String), (NaiveDate, i64)> = HashMap::new();
    // The keys are the release tag, and the dates of the earlier and later snapshots.
    let mut increases: BTreeMap<(String, NaiveDate, NaiveDate), u64> = BTreeMap::new();

    for row in rows {
        let (date, release_tag, asset_name, download_count) = row?;
        let date = parse_date(&date)?;

        let previous = last_seen.insert((release_tag.clone(), asset_name), (date, download_count));

        // An asset that we haven't seen before was published after the previous snapshot, so
        // all of its downloads happened since then. The exception is the very first snapshot,
        // where we can't tell when the downloads happened.
        let previous = previous.or_else(|| previous_dates.get(&date).map(|&date| (date, 0)));

        if let Some((previous_date, previous_count)) = previous {
            let increase = (download_count - previous_count).max(0) as u64;
            *increases
                .entry((release_tag, previous_date, date))
                .or_insert(0) += increase;
        }
    }

    let mut weekly_downloads: BTreeMap<(NaiveDate, String), u64> = BTreeMap::new();
    for ((release_tag, start, end), increase) in increases {
        let total_days = (end - start).num_days() as u64;
        let mut assigned = 0;
        for (day, date) in (1..=total_days).zip(start.iter_days()) {
            // Dividing the running total, rather than each day's share, means that no
            // downloads are lost to rounding.
            let assigned_through_day = increase * day / total_days;
            *weekly_downloads
                .entry((get_week_start(date), release_tag.clone()))
                .or_insert(0) += assigned_through_day - assigned;
            assigned = assigned_through_day;
        }
    }

    for ((week_start, release_tag), downloads) in weekly_downloads {
        if coverage.contains_week(week_start) {
            db::insert_weekly_stat(conn, week_start, "github", &release_tag, downloads)?;
        }
    }

    Ok(())
}

/// The days that we have complete data for.
struct Coverage {
    /// The first day covered.
    start: NaiveDate,
    /// The day after the last day covered.
    end: NaiveDate,
}

impl Coverage {
    /// Returns true if the entire week starting on `week_start` is covered.
    fn contains_week(&self, week_start: NaiveDate) -> bool {
        self.start <= week_start && week_start + Days::new(7) <= self.end
    }
}

/// Get the Monday of the week containing the given date.
fn get_week_start(date: NaiveDate) -> NaiveDate {
    date - Days::new(date.weekday().num_days_from_monday().into())
}

/// Parse a date stored in the database.
fn parse_date(date: &str) -> Result<NaiveDate> {
    NaiveDate::parse_from_str(date, "%Y-%m-%d")
        .with_context(|| format!("failed to parse date '{date}'"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Weekday;

    fn date(s: &str) -> NaiveDate {
        parse_date(s).expect("test date is valid")
    }

    fn weekly_stats(conn: &Connection, source: &str) -> Vec<(String, u64)> {
        conn.prepare(
            "SELECT week_start, SUM(downloads) FROM weekly_stats
             WHERE source = ?1
             GROUP BY week_start
             ORDER BY week_start",
        )
        .expect("query is valid")
        .query_map([source], |row| Ok((row.get(0)?, row.get(1)?)))
        .expect("query succeeded")
        .collect::<Result<_, _>>()
        .expect("rows are valid")
    }

    fn expected_stats<const N: usize>(stats: [(&str, u64); N]) -> Vec<(String, u64)> {
        stats
            .map(|(week_start, downloads)| (week_start.to_string(), downloads))
            .to_vec()
    }

    // --- Weeks ---

    #[test]
    fn test_get_week_start() {
        // 2025-11-19 is a Wednesday
        let date = NaiveDate::from_ymd_opt(2025, 11, 19).unwrap();
        let week_start = get_week_start(date);

        // Should return Monday of that week (2025-11-17)
        assert_eq!(week_start, NaiveDate::from_ymd_opt(2025, 11, 17).unwrap());
        assert_eq!(week_start.weekday(), Weekday::Mon);
    }

    #[test]
    fn test_get_week_start_already_monday() {
        // 2025-11-17 is a Monday
        let date = NaiveDate::from_ymd_opt(2025, 11, 17).unwrap();
        let week_start = get_week_start(date);

        // Should return itself
        assert_eq!(week_start, date);
    }

    // --- GitHub ---

    /// Computes GitHub weekly stats from `(date, asset name, cumulative count)` snapshots.
    fn github_weekly(snapshots: &[(&str, &str, u64)]) -> Vec<(String, u64)> {
        let conn = db::init_db(":memory:".into()).expect("created database");
        for (day, asset, count) in snapshots {
            db::insert_github_snapshot(&conn, date(day), "cargo-nextest-0.9.1", asset, *count)
                .expect("inserted snapshot");
        }
        compute_all_weekly(&conn).expect("computed weekly stats");
        weekly_stats(&conn, "github")
    }

    #[test]
    fn test_github_no_snapshots() {
        assert_eq!(github_weekly(&[]), expected_stats([]));
    }

    #[test]
    fn test_github_single_snapshot() {
        assert_eq!(
            github_weekly(&[("2026-12-07", "a", 100)]),
            expected_stats([])
        );
    }

    #[test]
    fn test_github_monday_snapshots_count_towards_previous_week() {
        assert_eq!(
            github_weekly(&[
                ("2026-12-07", "a", 100),
                ("2026-12-14", "a", 150),
                ("2026-12-21", "a", 220),
            ]),
            expected_stats([("2026-12-07", 50), ("2026-12-14", 70)]),
        );
    }

    #[test]
    fn test_github_new_asset_counts_from_zero() {
        assert_eq!(
            github_weekly(&[
                ("2026-12-07", "a", 100),
                ("2026-12-14", "a", 150),
                ("2026-12-14", "b", 30),
            ]),
            expected_stats([("2026-12-07", 80)]),
        );
    }

    #[test]
    fn test_github_gap_is_averaged_without_losing_downloads() {
        // 100 doesn't divide evenly into three weeks.
        assert_eq!(
            github_weekly(&[("2026-12-07", "a", 0), ("2026-12-28", "a", 100)]),
            expected_stats([("2026-12-07", 33), ("2026-12-14", 33), ("2026-12-21", 34),]),
        );
    }

    #[test]
    fn test_github_partial_weeks_are_omitted() {
        // The snapshots run from a Wednesday to a Wednesday two weeks later, so only the
        // week in the middle is complete.
        assert_eq!(
            github_weekly(&[("2026-12-02", "a", 0), ("2026-12-16", "a", 140)]),
            expected_stats([("2026-12-07", 70)]),
        );
    }

    #[test]
    fn test_github_decreasing_count_is_ignored() {
        assert_eq!(
            github_weekly(&[
                ("2026-12-07", "a", 100),
                ("2026-12-07", "b", 100),
                ("2026-12-14", "a", 40),
                ("2026-12-14", "b", 110),
            ]),
            expected_stats([("2026-12-07", 10)]),
        );
    }

    #[test]
    fn test_github_releases_are_stored_separately() {
        let conn = db::init_db(":memory:".into()).expect("created database");
        for (day, release_tag, count) in [
            ("2026-12-07", "cargo-nextest-0.9.1", 100),
            ("2026-12-14", "cargo-nextest-0.9.1", 150),
            ("2026-12-14", "cargo-nextest-0.9.2", 30),
        ] {
            db::insert_github_snapshot(&conn, date(day), release_tag, "a", count)
                .expect("inserted snapshot");
        }
        compute_all_weekly(&conn).expect("computed weekly stats");

        let stats: Vec<(String, String, u64)> = conn
            .prepare(
                "SELECT week_start, identifier, downloads FROM weekly_stats
                 WHERE source = 'github'
                 ORDER BY week_start, identifier",
            )
            .expect("query is valid")
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
            .expect("query succeeded")
            .collect::<Result<_, _>>()
            .expect("rows are valid");
        let expected = [("cargo-nextest-0.9.1", 50), ("cargo-nextest-0.9.2", 30)]
            .map(|(tag, downloads)| ("2026-12-07".to_string(), tag.to_string(), downloads));
        assert_eq!(stats, expected);
    }

    // --- crates.io ---

    #[test]
    fn test_crates_partial_weeks_are_omitted_and_removed() {
        let conn = db::init_db(":memory:".into()).expect("created database");

        // The data starts on a Saturday, and was collected on the Monday 16 days later.
        let records: Vec<_> = date("2026-12-05")
            .iter_days()
            .take(17)
            .map(|date| db::CratesDownload {
                date,
                version: None,
                downloads: 10,
            })
            .collect();
        db::replace_crates_downloads(&conn, "cargo-nextest", &records).expect("inserted downloads");
        db::insert_crates_metadata(&conn, date("2026-12-21"), "cargo-nextest", 1000, 170)
            .expect("inserted metadata");

        // Earlier versions of this tool stored partial weeks, so they must be removed.
        db::insert_weekly_stat(&conn, date("2026-12-21"), "crates", "cargo-nextest", 10)
            .expect("inserted partial week");

        compute_all_weekly(&conn).expect("computed weekly stats");
        assert_eq!(
            weekly_stats(&conn, "crates"),
            expected_stats([("2026-12-07", 70), ("2026-12-14", 70)]),
        );
    }
}
