// Copyright (c) The nextest Contributors
// SPDX-License-Identifier: MIT OR Apache-2.0

//! GitHub API client for fetching release download statistics.

use crate::http::fetch_json;
use anyhow::Result;
use reqwest::{
    Client,
    header::{ACCEPT, USER_AGENT},
};
use serde::Deserialize;

const GITHUB_API_BASE: &str = "https://api.github.com";

#[derive(Debug, Deserialize)]
pub struct Release {
    pub tag_name: String,
    pub assets: Vec<Asset>,
}

#[derive(Debug, Deserialize)]
pub struct Asset {
    pub name: String,
    pub download_count: u64,
}

/// Fetch ALL releases from GitHub for a given repository using pagination.
///
/// This ensures we capture download stats for all releases, not just recent ones.
/// Old releases can continue getting downloads and we need to track that.
pub async fn fetch_releases(client: &Client, owner: &str, repo: &str) -> Result<Vec<Release>> {
    let mut all_releases = Vec::new();
    let mut page = 1;
    let per_page = 100;

    let token = std::env::var("GITHUB_TOKEN").ok();

    loop {
        let url = format!(
            "{}/repos/{}/{}/releases?per_page={}&page={}",
            GITHUB_API_BASE, owner, repo, per_page, page
        );

        let mut request = client
            .get(&url)
            .header(USER_AGENT, "nextest-download-stats-collector")
            .header(ACCEPT, "application/vnd.github.v3+json");
        if let Some(token) = &token {
            request = request.bearer_auth(token);
        }
        let releases: Vec<Release> =
            fetch_json(request, &format!("GitHub releases page {page}")).await?;

        let is_last_page = releases.len() < per_page;
        all_releases.extend(releases);

        if is_last_page {
            break;
        }

        page += 1;
    }

    Ok(all_releases)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn test_fetch_releases() {
        let releases = fetch_releases(&Client::new(), "nextest-rs", "nextest")
            .await
            .unwrap();
        assert!(!releases.is_empty(), "should have at least one release");

        let has_assets = releases.iter().any(|r| !r.assets.is_empty());
        assert!(has_assets, "at least one release should have assets");
    }
}
