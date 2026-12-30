// Copyright (c) The nextest Contributors
// SPDX-License-Identifier: MIT OR Apache-2.0

//! crates.io API client for fetching download statistics.

use crate::{data::DailyDownloads, http::fetch_json};
use anyhow::{Result, bail};
use chrono::NaiveDate;
use iddqd::IdOrdMap;
use reqwest::{Client, header::USER_AGENT};
use serde::Deserialize;
use std::collections::BTreeMap;

const CRATES_IO_API_BASE: &str = "https://crates.io/api/v1";
const CRATES_IO_USER_AGENT: &str =
    "nextest-download-stats-collector (contact: opensource@nexte.st)";

#[derive(Debug, Deserialize)]
pub struct CrateResponse {
    #[serde(rename = "crate")]
    pub crate_info: CrateInfo,
}

#[derive(Debug, Deserialize)]
pub struct CrateInfo {
    pub downloads: u64,
    pub recent_downloads: u64,
}

#[derive(Debug, Deserialize)]
pub struct DownloadsResponse {
    pub version_downloads: Vec<VersionDownload>,
    pub meta: DownloadsMeta,
}

impl DownloadsResponse {
    /// Converts this response to the downloads on each day.
    pub fn into_daily(self) -> Result<IdOrdMap<DailyDownloads>> {
        let mut daily = IdOrdMap::new();
        for extra in self.meta.extra_downloads {
            let downloads = DailyDownloads {
                date: extra.date,
                other: extra.downloads,
                versions: BTreeMap::new(),
            };
            if daily.insert_unique(downloads).is_err() {
                bail!("extra downloads for {} are listed twice", extra.date);
            }
        }
        for VersionDownload {
            version,
            downloads,
            date,
        } in self.version_downloads
        {
            let mut day = daily.entry(date).or_insert_with(|| DailyDownloads {
                date,
                other: 0,
                versions: BTreeMap::new(),
            });
            if day.versions.insert(version, downloads).is_some() {
                bail!("downloads of version {version} on {date} are listed twice");
            }
        }
        Ok(daily)
    }
}

#[derive(Debug, Deserialize)]
pub struct VersionDownload {
    /// Numeric version ID from crates.io.
    pub version: u64,
    pub downloads: u64,
    pub date: NaiveDate,
}

#[derive(Debug, Deserialize)]
pub struct DownloadsMeta {
    pub extra_downloads: Vec<ExtraDownload>,
}

#[derive(Debug, Deserialize)]
pub struct ExtraDownload {
    pub date: NaiveDate,
    pub downloads: u64,
}

/// Fetch crate metadata including cumulative download totals.
pub async fn fetch_crate_metadata(client: &Client, crate_name: &str) -> Result<CrateInfo> {
    let request = client
        .get(format!("{CRATES_IO_API_BASE}/crates/{crate_name}"))
        .header(USER_AGENT, CRATES_IO_USER_AGENT);
    let response: CrateResponse =
        fetch_json(request, &format!("metadata for crate '{crate_name}'")).await?;
    Ok(response.crate_info)
}

/// Fetch download statistics for a crate from crates.io.
///
/// Note: The crates.io API only provides the last 90 days of data.
pub async fn fetch_downloads(client: &Client, crate_name: &str) -> Result<DownloadsResponse> {
    let request = client
        .get(format!(
            "{CRATES_IO_API_BASE}/crates/{crate_name}/downloads"
        ))
        .header(USER_AGENT, CRATES_IO_USER_AGENT);
    fetch_json(request, &format!("downloads for crate '{crate_name}'")).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use iddqd::id_ord_map;

    #[tokio::test]
    async fn test_fetch_downloads() {
        let downloads = fetch_downloads(&Client::new(), "cargo-nextest")
            .await
            .unwrap();
        assert!(
            !downloads.version_downloads.is_empty(),
            "should have version downloads"
        );
        assert!(
            !downloads.meta.extra_downloads.is_empty(),
            "should have extra downloads"
        );
    }

    fn date(s: &str) -> NaiveDate {
        s.parse().expect("test date is valid")
    }

    fn response(extra: &[(&str, u64)], versions: &[(&str, u64, u64)]) -> DownloadsResponse {
        DownloadsResponse {
            version_downloads: versions
                .iter()
                .map(|(day, version, downloads)| VersionDownload {
                    version: *version,
                    downloads: *downloads,
                    date: date(day),
                })
                .collect(),
            meta: DownloadsMeta {
                extra_downloads: extra
                    .iter()
                    .map(|(day, downloads)| ExtraDownload {
                        date: date(day),
                        downloads: *downloads,
                    })
                    .collect(),
            },
        }
    }

    #[test]
    fn test_version_moving_into_extra_downloads_is_not_counted_twice() {
        let mut daily = response(
            &[("2026-09-01", 100), ("2026-09-08", 100)],
            &[
                ("2026-09-01", 1, 5),
                ("2026-09-08", 1, 10),
                ("2026-09-08", 2, 20),
            ],
        )
        .into_daily()
        .expect("first response is valid");

        // Version 1 is no longer listed, so its 10 downloads are now in the extra downloads. The
        // second response also doesn't go back as far as September 1.
        daily.extend(
            response(&[("2026-09-08", 110)], &[("2026-09-08", 2, 20)])
                .into_daily()
                .expect("second response is valid"),
        );

        let expected = id_ord_map! {
            DailyDownloads {
                date: date("2026-09-01"),
                other: 100,
                versions: BTreeMap::from([(1, 5)]),
            },
            DailyDownloads {
                date: date("2026-09-08"),
                other: 110,
                versions: BTreeMap::from([(2, 20)]),
            },
        };
        assert_eq!(daily, expected);
    }

    #[test]
    fn test_duplicate_downloads_are_rejected() {
        let error = response(&[], &[("2026-09-08", 1, 10), ("2026-09-08", 1, 10)])
            .into_daily()
            .expect_err("version 1 is listed twice");
        assert_eq!(
            error.to_string(),
            "downloads of version 1 on 2026-09-08 are listed twice"
        );
    }
}
