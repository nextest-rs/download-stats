// Copyright (c) The nextest Contributors
// SPDX-License-Identifier: MIT OR Apache-2.0

//! Weekly aggregation of download statistics.
//!
//! Weeks run from Monday to Sunday. We only include weeks that we have complete data for,
//! because a partial week looks like a sudden drop in downloads.

use crate::data::{CrateDownloads, DownloadData, GithubSnapshot};
use chrono::{DateTime, Days, NaiveDate, NaiveTime, Utc, Weekday};
use iddqd::IdOrdMap;
use std::collections::{BTreeMap, HashMap};

/// Weekly downloads, by the Monday that each week starts on.
#[derive(Debug)]
pub struct WeeklyStats {
    /// Downloads by crate name.
    pub crates_io: BTreeMap<NaiveDate, BTreeMap<String, u64>>,
    /// Downloads by release tag.
    pub github: BTreeMap<NaiveDate, BTreeMap<String, u64>>,
}

impl WeeklyStats {
    /// Computes weekly downloads from the collected data.
    pub fn new(data: &DownloadData) -> Self {
        let mut crates_io: BTreeMap<NaiveDate, BTreeMap<String, u64>> = BTreeMap::new();
        for crate_downloads in &data.crates_io.crates {
            for (week_start, downloads) in crate_weekly(crate_downloads) {
                crates_io
                    .entry(week_start)
                    .or_default()
                    .insert(crate_downloads.name.clone(), downloads);
            }
        }

        Self {
            crates_io,
            github: github_weekly(&data.github),
        }
    }

    /// Returns the weekly downloads of all crates combined.
    pub fn crates_io_totals(&self) -> BTreeMap<NaiveDate, u64> {
        weekly_totals(&self.crates_io)
    }

    /// Returns the weekly downloads of all GitHub releases combined.
    pub fn github_totals(&self) -> BTreeMap<NaiveDate, u64> {
        weekly_totals(&self.github)
    }

    /// Returns the weekly downloads of all crates and GitHub releases combined.
    pub fn combined_totals(&self) -> BTreeMap<NaiveDate, u64> {
        let mut totals = self.github_totals();
        for (week_start, downloads) in self.crates_io_totals() {
            *totals.entry(week_start).or_insert(0) += downloads;
        }
        totals
    }
}

fn weekly_totals(
    downloads: &BTreeMap<NaiveDate, BTreeMap<String, u64>>,
) -> BTreeMap<NaiveDate, u64> {
    downloads
        .iter()
        .map(|(week_start, downloads)| (*week_start, downloads.values().sum()))
        .collect()
}

/// Sums up a crate's daily downloads into weeks.
fn crate_weekly(downloads: &CrateDownloads) -> BTreeMap<NaiveDate, u64> {
    let (Some(first_day), Some(last_totals)) = (downloads.daily.first(), downloads.totals.last())
    else {
        return BTreeMap::new();
    };
    // The day of the most recent collection wasn't over when we collected, so our data covers
    // the days up to that one, but not the day itself.
    let coverage = Coverage {
        start: midnight(first_day.date),
        end: midnight(last_totals.date),
    };

    let mut weekly = BTreeMap::new();
    for day in &downloads.daily {
        *weekly
            .entry(day.date.week(Weekday::Mon).first_day())
            .or_insert(0) += day.total();
    }
    weekly.retain(|week_start, _| coverage.contains_week(*week_start));
    weekly
}

/// Computes the weekly downloads of each GitHub release.
///
/// GitHub only provides cumulative counts, so we compute the increase between snapshots and
/// spread it evenly over the time between them. For example, if snapshots are taken at noon on
/// two consecutive Mondays, the last 12 hours belong to the second week, so it gets 1/14 of the
/// increase. If no snapshots were taken for several weeks, each of those weeks gets the average.
fn github_weekly(
    snapshots: &IdOrdMap<GithubSnapshot>,
) -> BTreeMap<NaiveDate, BTreeMap<String, u64>> {
    let (Some(first), Some(last)) = (snapshots.first(), snapshots.last()) else {
        return BTreeMap::new();
    };
    let coverage = Coverage {
        start: first.collected_at,
        end: last.collected_at,
    };

    let mut last_seen: HashMap<(&str, &str), (DateTime<Utc>, u64)> = HashMap::new();
    // The keys are the release tag, and the times of the earlier and later snapshots.
    let mut increases: BTreeMap<(&str, DateTime<Utc>, DateTime<Utc>), u64> = BTreeMap::new();
    let mut previous_time = None;

    for snapshot in snapshots {
        let time = snapshot.collected_at;
        for release in &snapshot.releases {
            for (asset_name, &download_count) in &release.assets {
                let previous = last_seen.insert((&release.tag, asset_name), (time, download_count));

                // An asset that we haven't seen before was published after the previous
                // snapshot, so all of its downloads happened since then. The exception is the
                // very first snapshot, where we can't tell when the downloads happened.
                let previous = previous.or_else(|| previous_time.map(|time| (time, 0)));

                if let Some((previous_time, previous_count)) = previous {
                    *increases
                        .entry((&release.tag, previous_time, time))
                        .or_insert(0) += download_count.saturating_sub(previous_count);
                }
            }
        }
        previous_time = Some(time);
    }

    let mut weekly: BTreeMap<NaiveDate, BTreeMap<String, u64>> = BTreeMap::new();
    for ((release_tag, start, end), increase) in increases {
        let total_seconds = (end - start).num_seconds() as u64;
        let weeks = start
            .date_naive()
            .week(Weekday::Mon)
            .first_day()
            .iter_weeks()
            .take_while(|week_start| midnight(*week_start) < end);

        let mut assigned = 0;
        for week_start in weeks {
            let week_end = midnight(week_start + Days::new(7)).min(end);
            let elapsed_seconds = (week_end - start).num_seconds() as u64;
            // Dividing the running total, rather than each week's share, means that no
            // downloads are lost to rounding.
            let assigned_through_week = increase * elapsed_seconds / total_seconds;
            *weekly
                .entry(week_start)
                .or_default()
                .entry(release_tag.to_string())
                .or_insert(0) += assigned_through_week - assigned;
            assigned = assigned_through_week;
        }
    }
    weekly.retain(|week_start, _| coverage.contains_week(*week_start));
    weekly
}

/// The period that we have complete data for.
struct Coverage {
    start: DateTime<Utc>,
    end: DateTime<Utc>,
}

impl Coverage {
    /// Returns true if the entire week starting on `week_start` is covered.
    fn contains_week(&self, week_start: NaiveDate) -> bool {
        self.start <= midnight(week_start) && midnight(week_start + Days::new(7)) <= self.end
    }
}

/// Returns the time that a day starts at, in UTC.
fn midnight(date: NaiveDate) -> DateTime<Utc> {
    date.and_time(NaiveTime::MIN).and_utc()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::{CrateTotals, CratesIoData, DailyDownloads, ReleaseDownloads};
    use iddqd::id_ord_map;

    fn date(s: &str) -> NaiveDate {
        s.parse().expect("test date is valid")
    }

    fn expected_totals<const N: usize>(totals: [(&str, u64); N]) -> BTreeMap<NaiveDate, u64> {
        totals
            .map(|(week_start, downloads)| (date(week_start), downloads))
            .into()
    }

    // --- GitHub ---

    /// Computes weekly stats from `(time, release tag, asset name, cumulative count)` snapshots.
    fn github_stats(snapshots: &[(&str, &str, &str, u64)]) -> WeeklyStats {
        let mut data = DownloadData::default();
        for (time, release_tag, asset, count) in snapshots {
            let collected_at: DateTime<Utc> = time.parse().expect("test time is valid");
            data.github
                .entry(collected_at.date_naive())
                .or_insert_with(|| GithubSnapshot {
                    collected_at,
                    releases: IdOrdMap::new(),
                })
                .releases
                .entry(release_tag)
                .or_insert_with(|| ReleaseDownloads {
                    tag: release_tag.to_string(),
                    assets: BTreeMap::new(),
                })
                .assets
                .insert(asset.to_string(), *count);
        }
        WeeklyStats::new(&data)
    }

    /// Computes weekly totals from `(time, asset name, cumulative count)` snapshots of a release.
    fn github_weekly_totals(snapshots: &[(&str, &str, u64)]) -> BTreeMap<NaiveDate, u64> {
        let snapshots: Vec<_> = snapshots
            .iter()
            .map(|(time, asset, count)| (*time, "cargo-nextest-0.9.1", *asset, *count))
            .collect();
        github_stats(&snapshots).github_totals()
    }

    #[test]
    fn test_github_no_snapshots() {
        assert_eq!(github_weekly_totals(&[]), expected_totals([]));
    }

    #[test]
    fn test_github_single_snapshot() {
        assert_eq!(
            github_weekly_totals(&[("2026-12-07T00:00:00Z", "a", 100)]),
            expected_totals([])
        );
    }

    #[test]
    fn test_github_monday_snapshots_count_towards_previous_week() {
        assert_eq!(
            github_weekly_totals(&[
                ("2026-12-07T00:00:00Z", "a", 100),
                ("2026-12-14T00:00:00Z", "a", 150),
                ("2026-12-21T00:00:00Z", "a", 220),
            ]),
            expected_totals([("2026-12-07", 50), ("2026-12-14", 70)]),
        );
    }

    #[test]
    fn test_github_downloads_are_split_at_midnight() {
        // The downloads happen at a steady rate of one per hour. The snapshot in the middle was
        // taken at noon on Monday, so the last 12 of its 180 downloads are in the second week.
        assert_eq!(
            github_weekly_totals(&[
                ("2026-12-07T00:00:00Z", "a", 0),
                ("2026-12-14T12:00:00Z", "a", 180),
                ("2026-12-21T00:00:00Z", "a", 336),
            ]),
            expected_totals([("2026-12-07", 168), ("2026-12-14", 168)]),
        );
    }

    #[test]
    fn test_github_new_asset_counts_from_zero() {
        assert_eq!(
            github_weekly_totals(&[
                ("2026-12-07T00:00:00Z", "a", 100),
                ("2026-12-14T00:00:00Z", "a", 150),
                ("2026-12-14T00:00:00Z", "b", 30),
            ]),
            expected_totals([("2026-12-07", 80)]),
        );
    }

    #[test]
    fn test_github_gap_is_averaged_without_losing_downloads() {
        // 100 doesn't divide evenly into three weeks.
        assert_eq!(
            github_weekly_totals(&[
                ("2026-12-07T00:00:00Z", "a", 0),
                ("2026-12-28T00:00:00Z", "a", 100)
            ]),
            expected_totals([("2026-12-07", 33), ("2026-12-14", 33), ("2026-12-21", 34),]),
        );
    }

    #[test]
    fn test_github_partial_weeks_are_omitted() {
        // The snapshots run from a Wednesday to a Wednesday two weeks later, so only the
        // week in the middle is complete.
        assert_eq!(
            github_weekly_totals(&[
                ("2026-12-02T00:00:00Z", "a", 0),
                ("2026-12-16T00:00:00Z", "a", 140)
            ]),
            expected_totals([("2026-12-07", 70)]),
        );
    }

    #[test]
    fn test_github_decreasing_count_is_ignored() {
        assert_eq!(
            github_weekly_totals(&[
                ("2026-12-07T00:00:00Z", "a", 100),
                ("2026-12-07T00:00:00Z", "b", 100),
                ("2026-12-14T00:00:00Z", "a", 40),
                ("2026-12-14T00:00:00Z", "b", 110),
            ]),
            expected_totals([("2026-12-07", 10)]),
        );
    }

    #[test]
    fn test_github_releases_are_counted_separately() {
        let stats = github_stats(&[
            ("2026-12-07T00:00:00Z", "cargo-nextest-0.9.1", "a", 100),
            ("2026-12-14T00:00:00Z", "cargo-nextest-0.9.1", "a", 150),
            ("2026-12-14T00:00:00Z", "cargo-nextest-0.9.2", "a", 30),
        ]);
        let expected = BTreeMap::from([(
            date("2026-12-07"),
            BTreeMap::from([
                ("cargo-nextest-0.9.1".to_string(), 50),
                ("cargo-nextest-0.9.2".to_string(), 30),
            ]),
        )]);
        assert_eq!(stats.github, expected);
    }

    // --- crates.io ---

    #[test]
    fn test_crates_partial_weeks_are_omitted() {
        // The data starts on a Saturday, and was collected on the Monday 16 days later.
        let downloads = CrateDownloads {
            name: "cargo-nextest".to_string(),
            totals: id_ord_map! {
                CrateTotals {
                    date: date("2026-12-21"),
                    all_time: 1000,
                    recent: 170,
                },
            },
            daily: date("2026-12-05")
                .iter_days()
                .take(17)
                .map(|date| DailyDownloads {
                    date,
                    other: 6,
                    versions: BTreeMap::from([(1, 4)]),
                })
                .collect(),
        };
        let data = DownloadData {
            crates_io: CratesIoData {
                crates: id_ord_map! { downloads },
            },
            ..DownloadData::default()
        };
        assert_eq!(
            WeeklyStats::new(&data).crates_io_totals(),
            expected_totals([("2026-12-07", 70), ("2026-12-14", 70)]),
        );
    }
}
