// Copyright (c) The nextest Contributors
// SPDX-License-Identifier: MIT OR Apache-2.0

//! Command implementations.

use crate::{
    config, crates_io,
    data::{
        CrateDownloads, CrateTotals, CratesIoData, GithubSnapshot, RELEASE_TAG_PREFIX,
        ReleaseDownloads,
    },
    format::format_number,
    github,
};
use anyhow::{Context, Result};
use camino::Utf8Path;
use chrono::{NaiveDate, SubsecRound, Utc};
use iddqd::IdOrdMap;
use reqwest::Client;
use std::collections::BTreeMap;

/// Run the collect command.
pub async fn run_collect(
    data_dir: &Utf8Path,
    config: &config::Config,
    skip_github: bool,
    skip_crates: bool,
) -> Result<()> {
    println!("Collecting statistics into {}", data_dir);
    let now = Utc::now().trunc_subsecs(0);
    let client = Client::new();

    if !skip_github {
        println!("\nCollecting GitHub release statistics...");
        let mut snapshot = GithubSnapshot {
            collected_at: now,
            releases: IdOrdMap::new(),
        };
        for (owner, repo) in config.github_sources() {
            println!("  {}/{}", owner, repo);
            collect_github_stats(&client, &mut snapshot, owner, repo).await?;
        }
        snapshot.save(data_dir)?;
    }

    if !skip_crates {
        println!("\nCollecting crates.io statistics...");
        let mut crates_io = CratesIoData::load(data_dir)?;
        for crate_name in config.crates_sources() {
            println!("  {}", crate_name);
            collect_crates_stats(&client, &mut crates_io, now.date_naive(), crate_name).await?;
        }
        crates_io.save(data_dir)?;
    }

    println!("\nCollection complete.");
    Ok(())
}

async fn collect_github_stats(
    client: &Client,
    snapshot: &mut GithubSnapshot,
    owner: &str,
    repo: &str,
) -> Result<()> {
    let releases = github::fetch_releases(client, owner, repo).await?;

    println!("  Found {} releases", releases.len());

    let mut total_assets = 0;
    let mut total_downloads = 0;

    for release in releases {
        // Skip non-cargo-nextest releases.
        if !release.tag_name.starts_with(RELEASE_TAG_PREFIX) {
            continue;
        }

        let assets: BTreeMap<String, u64> = release
            .assets
            .into_iter()
            .map(|asset| (asset.name, asset.download_count))
            .collect();
        let downloads = ReleaseDownloads {
            tag: release.tag_name,
            assets,
        };
        total_assets += downloads.assets.len();
        total_downloads += downloads.total();
        // If a release is published while we're fetching the list, an older one can move to the
        // next page and be listed twice. The later count is the more recent one.
        snapshot.releases.insert_overwrite(downloads);
    }

    println!(
        "  Recorded {} assets with {} total downloads",
        total_assets, total_downloads
    );
    Ok(())
}

async fn collect_crates_stats(
    client: &Client,
    crates_io: &mut CratesIoData,
    today: NaiveDate,
    crate_name: &str,
) -> Result<()> {
    let metadata = crates_io::fetch_crate_metadata(client, crate_name).await?;

    println!(
        "    Total: {} downloads ({} recent)",
        format_number(metadata.downloads),
        format_number(metadata.recent_downloads)
    );

    let daily = crates_io::fetch_downloads(client, crate_name)
        .await?
        .into_daily()
        .with_context(|| format!("crates.io returned invalid downloads for '{}'", crate_name))?;
    println!("    Fetched downloads for {} days", daily.len());

    let mut downloads = crates_io
        .crates
        .entry(crate_name)
        .or_insert_with(|| CrateDownloads {
            name: crate_name.to_string(),
            totals: IdOrdMap::new(),
            daily: IdOrdMap::new(),
        });
    downloads.totals.insert_overwrite(CrateTotals {
        date: today,
        all_time: metadata.downloads,
        recent: metadata.recent_downloads,
    });
    // This replaces the days that crates.io reported, and keeps the older ones that we have.
    downloads.daily.extend(daily);
    Ok(())
}
