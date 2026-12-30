// Copyright (c) The nextest Contributors
// SPDX-License-Identifier: MIT OR Apache-2.0

//! Database operations for download statistics.

use anyhow::{Context, Result};
use camino::Utf8Path;
use chrono::NaiveDate;
use rusqlite::{Connection, params};
use std::collections::BTreeSet;

/// Initialize the database schema.
pub fn init_db(path: &Utf8Path) -> Result<Connection> {
    let conn = Connection::open(path.as_std_path())
        .with_context(|| format!("failed to open database at {}", path))?;

    // Configure SQLite for concurrent access and performance.
    // Persistent pragmas (journal_mode, synchronous) are stored in the database.
    // Per-connection pragmas must be set each time.
    conn.execute_batch(
        r#"
        PRAGMA journal_mode = WAL;
        PRAGMA synchronous = NORMAL;
        PRAGMA foreign_keys = ON;
        PRAGMA cache_size = -64000;
        PRAGMA mmap_size = 134217728;
        PRAGMA automatic_index = ON;
        PRAGMA temp_store = MEMORY;
        "#,
    )
    .context("failed to set database pragmas")?;

    conn.execute_batch(
        r#"
        -- GitHub release asset downloads (snapshot-based)
        CREATE TABLE IF NOT EXISTS github_snapshots (
            date TEXT NOT NULL,              -- ISO8601 date (YYYY-MM-DD)
            release_tag TEXT NOT NULL,
            asset_name TEXT NOT NULL,
            download_count INTEGER NOT NULL,
            PRIMARY KEY (date, release_tag, asset_name)
        ) WITHOUT ROWID;  -- Optimization for tables with composite primary keys

        -- crates.io daily downloads (native time-series)
        CREATE TABLE IF NOT EXISTS crates_downloads (
            date TEXT NOT NULL,              -- ISO8601 date (YYYY-MM-DD)
            crate_name TEXT NOT NULL,
            version TEXT NOT NULL DEFAULT '', -- Empty string for aggregate stats
            downloads INTEGER NOT NULL,
            PRIMARY KEY (date, crate_name, version)
        ) WITHOUT ROWID;

        -- crates.io cumulative metadata snapshots
        CREATE TABLE IF NOT EXISTS crates_metadata (
            date TEXT NOT NULL,              -- ISO8601 date (YYYY-MM-DD)
            crate_name TEXT NOT NULL,
            total_downloads INTEGER NOT NULL,
            recent_downloads INTEGER NOT NULL,
            PRIMARY KEY (date, crate_name)
        ) WITHOUT ROWID;

        -- Computed weekly aggregates for graphing
        CREATE TABLE IF NOT EXISTS weekly_stats (
            week_start TEXT NOT NULL,        -- Monday of week (YYYY-MM-DD)
            source TEXT NOT NULL,            -- 'github' or 'crates'
            identifier TEXT NOT NULL,        -- crate name or release tag
            downloads INTEGER NOT NULL,
            PRIMARY KEY (week_start, source, identifier)
        ) WITHOUT ROWID;

        -- Indexes for efficient queries
        -- Note: PRIMARY KEY (date, ...) already provides an index on date, so no need for separate index
        CREATE INDEX IF NOT EXISTS idx_crates_crate ON crates_downloads(crate_name, date);
        CREATE INDEX IF NOT EXISTS idx_weekly_source ON weekly_stats(source, week_start);
        "#,
    )
    .context("failed to initialize database schema")?;

    Ok(conn)
}

/// Insert a GitHub release asset snapshot.
pub fn insert_github_snapshot(
    conn: &Connection,
    date: NaiveDate,
    release_tag: &str,
    asset_name: &str,
    download_count: u64,
) -> Result<()> {
    conn.execute(
        "INSERT OR REPLACE INTO github_snapshots (date, release_tag, asset_name, download_count)
         VALUES (?1, ?2, ?3, ?4)",
        params![
            date.to_string(),
            release_tag,
            asset_name,
            download_count as i64
        ],
    )
    .context("failed to insert GitHub snapshot")?;
    Ok(())
}

/// Downloads of a crate on a single day.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CratesDownload {
    pub date: NaiveDate,
    /// The numeric version ID from crates.io, or `None` for the combined downloads of
    /// all versions that crates.io doesn't list individually.
    pub version: Option<u64>,
    pub downloads: u64,
}

/// Replace a crate's download records for every date in `records`.
///
/// `records` must hold everything that crates.io reported for each of its dates. Dates that
/// aren't in `records` are left alone, because crates.io only reports the last 90 days and
/// we keep older data.
///
/// Call this inside a transaction, so that a failure can't leave a date without its records.
pub fn replace_crates_downloads(
    conn: &Connection,
    crate_name: &str,
    records: &[CratesDownload],
) -> Result<()> {
    // crates.io lists only the most recent versions individually, and combines the rest. When
    // a version stops being listed, its past downloads move into the combined count. The old
    // records for that version must be deleted, or its downloads would be counted twice.
    let dates: BTreeSet<NaiveDate> = records.iter().map(|record| record.date).collect();
    for date in dates {
        conn.execute(
            "DELETE FROM crates_downloads WHERE crate_name = ?1 AND date = ?2",
            params![crate_name, date.to_string()],
        )
        .with_context(|| format!("failed to delete old downloads of '{crate_name}' on {date}"))?;
    }

    for record in records {
        let version = record
            .version
            .map(|version| version.to_string())
            .unwrap_or_default();
        conn.execute(
            "INSERT INTO crates_downloads (date, crate_name, version, downloads)
             VALUES (?1, ?2, ?3, ?4)",
            params![
                record.date.to_string(),
                crate_name,
                version,
                record.downloads as i64
            ],
        )
        .with_context(|| {
            format!(
                "failed to insert downloads of '{crate_name}' on {}",
                record.date
            )
        })?;
    }
    Ok(())
}

/// Insert a crates.io metadata snapshot.
pub fn insert_crates_metadata(
    conn: &Connection,
    date: NaiveDate,
    crate_name: &str,
    total_downloads: u64,
    recent_downloads: u64,
) -> Result<()> {
    conn.execute(
        "INSERT OR REPLACE INTO crates_metadata (date, crate_name, total_downloads, recent_downloads)
         VALUES (?1, ?2, ?3, ?4)",
        params![
            date.to_string(),
            crate_name,
            total_downloads as i64,
            recent_downloads as i64
        ],
    )
    .context("failed to insert crates.io metadata")?;
    Ok(())
}

/// Delete all weekly aggregates for a source.
pub fn delete_weekly_stats(conn: &Connection, source: &str) -> Result<()> {
    conn.execute("DELETE FROM weekly_stats WHERE source = ?1", [source])
        .with_context(|| format!("failed to delete weekly stats for '{source}'"))?;
    Ok(())
}

/// Insert a weekly aggregate statistic.
pub fn insert_weekly_stat(
    conn: &Connection,
    week_start: NaiveDate,
    source: &str,
    identifier: &str,
    downloads: u64,
) -> Result<()> {
    conn.execute(
        "INSERT OR REPLACE INTO weekly_stats (week_start, source, identifier, downloads)
         VALUES (?1, ?2, ?3, ?4)",
        params![week_start.to_string(), source, identifier, downloads as i64],
    )
    .context("failed to insert weekly stat")?;
    Ok(())
}

/// Get the latest date for which we have GitHub snapshots.
#[allow(dead_code)]
pub fn get_latest_github_snapshot_date(conn: &Connection) -> Result<Option<NaiveDate>> {
    let mut stmt = conn.prepare("SELECT MAX(date) FROM github_snapshots")?;
    let result: Option<String> = stmt.query_row([], |row| row.get(0))?;

    match result {
        Some(date_str) => {
            let date = NaiveDate::parse_from_str(&date_str, "%Y-%m-%d")
                .context("failed to parse date from database")?;
            Ok(Some(date))
        }
        None => Ok(None),
    }
}

/// Get the latest date for which we have crates.io downloads.
#[allow(dead_code)]
pub fn get_latest_crates_download_date(
    conn: &Connection,
    crate_name: &str,
) -> Result<Option<NaiveDate>> {
    let mut stmt = conn.prepare("SELECT MAX(date) FROM crates_downloads WHERE crate_name = ?1")?;
    let result: Option<String> = stmt.query_row([crate_name], |row| row.get(0))?;

    match result {
        Some(date_str) => {
            let date = NaiveDate::parse_from_str(&date_str, "%Y-%m-%d")
                .context("failed to parse date from database")?;
            Ok(Some(date))
        }
        None => Ok(None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn date(s: &str) -> NaiveDate {
        s.parse().expect("test date is valid")
    }

    fn record(day: &str, version: Option<u64>, downloads: u64) -> CratesDownload {
        CratesDownload {
            date: date(day),
            version,
            downloads,
        }
    }

    fn stored_downloads(conn: &Connection) -> Vec<(String, String, i64)> {
        conn.prepare("SELECT date, version, downloads FROM crates_downloads ORDER BY date, version")
            .expect("query is valid")
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
            .expect("query succeeded")
            .collect::<Result<_, _>>()
            .expect("rows are valid")
    }

    #[test]
    fn test_version_moving_into_combined_count_is_not_counted_twice() {
        let conn = init_db(":memory:".into()).expect("created database");

        replace_crates_downloads(
            &conn,
            "cargo-nextest",
            &[
                record("2026-09-01", Some(1), 5),
                record("2026-09-01", None, 100),
                record("2026-09-08", Some(1), 10),
                record("2026-09-08", Some(2), 20),
                record("2026-09-08", None, 100),
            ],
        )
        .expect("stored first response");

        // Version 1 is no longer listed, so its 10 downloads are now in the combined count.
        // The second response also doesn't go back as far as September 1.
        replace_crates_downloads(
            &conn,
            "cargo-nextest",
            &[
                record("2026-09-08", Some(2), 20),
                record("2026-09-08", None, 110),
            ],
        )
        .expect("stored second response");

        let expected = [
            ("2026-09-01", "", 100),
            ("2026-09-01", "1", 5),
            ("2026-09-08", "", 110),
            ("2026-09-08", "2", 20),
        ]
        .map(|(date, version, downloads)| (date.to_string(), version.to_string(), downloads));
        assert_eq!(stored_downloads(&conn), expected);
    }
}
