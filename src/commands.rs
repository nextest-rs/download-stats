// Copyright (c) The nextest Contributors
// SPDX-License-Identifier: MIT OR Apache-2.0

//! Command implementations.

use crate::{aggregate, charts, config, crates_io, db, github};
use anyhow::{Context, Result};
use camino::Utf8Path;
use chrono::Utc;

/// Run the collect command.
pub async fn run_collect(
    database: &Utf8Path,
    config: &config::Config,
    skip_github: bool,
    skip_crates: bool,
    skip_aggregation: bool,
) -> Result<()> {
    println!("Initializing database at {}", database);
    let conn = db::init_db(database).context("failed to initialize database")?;

    let today = Utc::now().date_naive();

    if !skip_github {
        println!("\nCollecting GitHub release statistics...");
        for (owner, repo) in config.github_sources() {
            println!("  {}/{}", owner, repo);
            collect_github_stats(&conn, today, owner, repo).await?;
        }
    }

    if !skip_crates {
        println!("\nCollecting crates.io statistics...");
        for crate_name in config.crates_sources() {
            println!("  {}", crate_name);
            collect_crates_stats(&conn, today, crate_name).await?;
        }
    }

    if !skip_aggregation {
        println!("\nComputing weekly aggregates...");
        aggregate::compute_all_weekly(&conn)?;
    }

    println!("\nCollection complete.");
    Ok(())
}

/// Run the charts command.
pub fn run_charts(database: &Utf8Path, output_dir: &Utf8Path) -> Result<()> {
    let conn = db::init_db(database).context("failed to open database")?;
    charts::generate_all_charts(&conn, output_dir)?;
    Ok(())
}

async fn collect_github_stats(
    conn: &rusqlite::Connection,
    today: chrono::NaiveDate,
    owner: &str,
    repo: &str,
) -> Result<()> {
    let releases = github::fetch_releases(owner, repo)
        .await
        .context("failed to fetch GitHub releases")?;

    println!("  Found {} releases", releases.len());

    // A partial snapshot would make the missing assets look new the next time we collect, so
    // store either the whole snapshot or none of it.
    let tx = conn
        .unchecked_transaction()
        .context("failed to start transaction")?;

    let mut total_assets = 0;
    let mut total_downloads = 0;

    for release in releases {
        // Skip non-cargo-nextest releases.
        if !release.tag_name.starts_with("cargo-nextest-") {
            continue;
        }

        for asset in release.assets {
            db::insert_github_snapshot(
                &tx,
                today,
                &release.tag_name,
                &asset.name,
                asset.download_count,
            )?;
            total_assets += 1;
            total_downloads += asset.download_count;
        }
    }

    tx.commit().context("failed to commit GitHub snapshot")?;

    println!(
        "  Recorded {} assets with {} total downloads",
        total_assets, total_downloads
    );
    Ok(())
}

async fn collect_crates_stats(
    conn: &rusqlite::Connection,
    today: chrono::NaiveDate,
    crate_name: &str,
) -> Result<()> {
    let metadata = crates_io::fetch_crate_metadata(crate_name)
        .await
        .with_context(|| format!("failed to fetch metadata for '{}'", crate_name))?;

    println!(
        "    Total: {} downloads ({} recent)",
        format_number(metadata.downloads),
        format_number(metadata.recent_downloads)
    );

    let downloads = crates_io::fetch_downloads(crate_name)
        .await
        .with_context(|| format!("failed to fetch downloads for '{}'", crate_name))?;

    let mut records = Vec::new();
    for vd in downloads.version_downloads {
        records.push(db::CratesDownload {
            date: crates_io::parse_date(&vd.date)?,
            version: Some(vd.version),
            downloads: vd.downloads,
        });
    }
    for ed in downloads.meta.extra_downloads {
        records.push(db::CratesDownload {
            date: crates_io::parse_date(&ed.date)?,
            version: None,
            downloads: ed.downloads,
        });
    }

    let tx = conn
        .unchecked_transaction()
        .context("failed to start transaction")?;
    db::insert_crates_metadata(
        &tx,
        today,
        crate_name,
        metadata.downloads,
        metadata.recent_downloads,
    )?;
    db::replace_crates_downloads(&tx, crate_name, &records)?;
    tx.commit()
        .context("failed to commit crates.io downloads")?;

    println!("    Inserted {} daily records", records.len());
    Ok(())
}

fn format_number(n: u64) -> String {
    let s = n.to_string();
    let mut result = String::new();
    for (i, c) in s.chars().rev().enumerate() {
        if i > 0 && i % 3 == 0 {
            result.push(',');
        }
        result.push(c);
    }
    result.chars().rev().collect()
}
