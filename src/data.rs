// Copyright (c) The nextest Contributors
// SPDX-License-Identifier: MIT OR Apache-2.0

//! Storage for download statistics.
//!
//! Statistics are stored as JSON files that are committed to the repository:
//!
//! - `github/<date>.json` has the cumulative downloads of each release asset on that date.
//! - `crates-io.json` has the daily and total downloads of each crate.

use anyhow::{Context, Result, bail};
use atomicwrites::{AtomicFile, OverwriteBehavior};
use camino::Utf8Path;
use chrono::{DateTime, NaiveDate, Utc};
use iddqd::{IdOrdItem, IdOrdMap, id_upcast};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::{collections::BTreeMap, fs, io, io::Write};

const GITHUB_DIR: &str = "github";
const CRATES_IO_FILE: &str = "crates-io.json";

/// The start of every cargo-nextest release tag. The rest of the tag is the version.
pub const RELEASE_TAG_PREFIX: &str = "cargo-nextest-";

/// All the statistics that have been collected.
#[derive(Debug, Default)]
pub struct DownloadData {
    pub github: IdOrdMap<GithubSnapshot>,
    pub crates_io: CratesIoData,
}

impl DownloadData {
    /// Loads all statistics from `data_dir`.
    ///
    /// Returns an error if there aren't any, since that most likely means that the path is wrong.
    pub fn load(data_dir: &Utf8Path) -> Result<Self> {
        let data = Self {
            github: load_github(&data_dir.join(GITHUB_DIR))?,
            crates_io: CratesIoData::load(data_dir)?,
        };
        if data.github.is_empty() && data.crates_io.crates.is_empty() {
            bail!(
                "no statistics found in `{data_dir}` \
                 (use --data-dir to select another directory, or run `collect` first)"
            );
        }
        Ok(data)
    }

    /// Returns the all-time GitHub downloads on each date that they were collected.
    pub fn github_cumulative(&self) -> BTreeMap<NaiveDate, u64> {
        self.github
            .iter()
            .map(|snapshot| (snapshot.date(), snapshot.total_downloads()))
            .collect()
    }

    /// Returns the all-time crates.io downloads on each date that they were collected.
    pub fn crates_io_cumulative(&self) -> BTreeMap<NaiveDate, u64> {
        let mut cumulative = BTreeMap::new();
        for downloads in &self.crates_io.crates {
            for totals in &downloads.totals {
                *cumulative.entry(totals.date).or_insert(0) += totals.all_time;
            }
        }
        cumulative
    }

    /// Returns the all-time downloads from both sources on each date that they were collected.
    pub fn combined_cumulative(&self) -> BTreeMap<NaiveDate, u64> {
        let mut cumulative = self.github_cumulative();
        for (date, downloads) in self.crates_io_cumulative() {
            *cumulative.entry(date).or_insert(0) += downloads;
        }
        cumulative
    }
}

/// The cumulative downloads of every release at some point in time.
#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GithubSnapshot {
    pub collected_at: DateTime<Utc>,
    pub releases: IdOrdMap<ReleaseDownloads>,
}

impl GithubSnapshot {
    /// Returns the UTC date that this snapshot was collected on.
    pub fn date(&self) -> NaiveDate {
        self.collected_at.date_naive()
    }

    /// Saves this snapshot, replacing any earlier one from the same date.
    pub fn save(&self, data_dir: &Utf8Path) -> Result<()> {
        save_json(&data_dir.join(GITHUB_DIR).join(self.file_name()), self)
    }

    fn file_name(&self) -> String {
        format!("{}.json", self.date())
    }

    /// Returns the total downloads across all releases.
    pub fn total_downloads(&self) -> u64 {
        self.releases.iter().map(ReleaseDownloads::total).sum()
    }
}

impl IdOrdItem for GithubSnapshot {
    type Key<'a> = NaiveDate;

    fn key(&self) -> Self::Key<'_> {
        self.date()
    }

    id_upcast!();
}

/// The cumulative downloads of a single release.
#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReleaseDownloads {
    pub tag: String,
    /// Download counts by asset name.
    pub assets: BTreeMap<String, u64>,
}

impl ReleaseDownloads {
    /// Returns the total downloads across all assets.
    pub fn total(&self) -> u64 {
        self.assets.values().sum()
    }

    /// Returns the version in the release tag, or `None` if it isn't a valid version.
    pub fn version(&self) -> Option<semver::Version> {
        self.tag.strip_prefix(RELEASE_TAG_PREFIX)?.parse().ok()
    }
}

impl IdOrdItem for ReleaseDownloads {
    type Key<'a> = &'a str;

    fn key(&self) -> Self::Key<'_> {
        &self.tag
    }

    id_upcast!();
}

/// Statistics from crates.io.
#[derive(Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct CratesIoData {
    pub crates: IdOrdMap<CrateDownloads>,
}

impl CratesIoData {
    /// Loads statistics from `data_dir`, or returns empty statistics if there aren't any yet.
    pub fn load(data_dir: &Utf8Path) -> Result<Self> {
        let path = data_dir.join(CRATES_IO_FILE);
        match fs::exists(&path).with_context(|| format!("failed to look for `{path}`"))? {
            true => load_json(&path),
            false => Ok(Self::default()),
        }
    }

    /// Saves these statistics, replacing the existing ones.
    pub fn save(&self, data_dir: &Utf8Path) -> Result<()> {
        save_json(&data_dir.join(CRATES_IO_FILE), self)
    }
}

/// Downloads of a single crate.
#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CrateDownloads {
    pub name: String,
    /// Total downloads on each date that they were collected.
    pub totals: IdOrdMap<CrateTotals>,
    /// Downloads on each day.
    pub daily: IdOrdMap<DailyDownloads>,
}

impl IdOrdItem for CrateDownloads {
    type Key<'a> = &'a str;

    fn key(&self) -> Self::Key<'_> {
        &self.name
    }

    id_upcast!();
}

/// The total downloads of a crate, as reported by crates.io on some date.
#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CrateTotals {
    pub date: NaiveDate,
    pub all_time: u64,
    /// Downloads in the last 90 days.
    pub recent: u64,
}

impl IdOrdItem for CrateTotals {
    type Key<'a> = NaiveDate;

    fn key(&self) -> Self::Key<'_> {
        self.date
    }

    id_upcast!();
}

/// Downloads of a crate on a single day.
///
/// crates.io lists only the most recent versions individually, and combines the rest. When a
/// version stops being listed, its past downloads move into the combined count. This means that
/// a day must always be replaced as a whole. If an old version's count were kept, its downloads
/// would be counted twice.
#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DailyDownloads {
    pub date: NaiveDate,
    /// The combined downloads of all versions that aren't in `versions`.
    pub other: u64,
    /// Downloads by the numeric version ID from crates.io.
    pub versions: BTreeMap<u64, u64>,
}

impl DailyDownloads {
    /// Returns the total downloads across all versions.
    pub fn total(&self) -> u64 {
        self.other + self.versions.values().sum::<u64>()
    }
}

impl IdOrdItem for DailyDownloads {
    type Key<'a> = NaiveDate;

    fn key(&self) -> Self::Key<'_> {
        self.date
    }

    id_upcast!();
}

fn load_github(dir: &Utf8Path) -> Result<IdOrdMap<GithubSnapshot>> {
    let entries = match dir.read_dir_utf8() {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(IdOrdMap::new()),
        Err(error) => return Err(error).with_context(|| format!("failed to read `{dir}`")),
    };

    let mut snapshots = IdOrdMap::new();
    for entry in entries {
        let entry = entry.with_context(|| format!("failed to read `{dir}`"))?;
        // An interrupted write can leave a hidden temporary directory behind.
        if entry.file_name().starts_with('.') {
            continue;
        }

        let path = entry.path();
        let snapshot: GithubSnapshot = load_json(path)?;
        let expected_name = snapshot.file_name();
        if entry.file_name() != expected_name {
            bail!("expected `{path}` to be named `{expected_name}`, to match the date inside it");
        }
        snapshots
            .insert_unique(snapshot)
            .expect("each date has only one file name");
    }
    Ok(snapshots)
}

fn load_json<T: DeserializeOwned>(path: &Utf8Path) -> Result<T> {
    let json = fs::read_to_string(path).with_context(|| format!("failed to read `{path}`"))?;
    serde_json::from_str(&json).with_context(|| format!("failed to parse `{path}`"))
}

/// Writes a value as JSON, so that `path` never has a partly written file.
fn save_json<T: Serialize>(path: &Utf8Path, value: &T) -> Result<()> {
    let mut json = serde_json::to_string_pretty(value)
        .with_context(|| format!("failed to serialize `{path}`"))?;
    json.push('\n');

    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).with_context(|| format!("failed to create `{parent}`"))?;
    }
    AtomicFile::new(path, OverwriteBehavior::AllowOverwrite)
        .write(|file| file.write_all(json.as_bytes()))
        .map_err(io::Error::from)
        .with_context(|| format!("failed to write `{path}`"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use camino_tempfile::tempdir;
    use iddqd::id_ord_map;

    fn date(s: &str) -> NaiveDate {
        s.parse().expect("test date is valid")
    }

    #[test]
    fn test_save_and_load() {
        let dir = tempdir().expect("created temporary directory");
        let snapshot = GithubSnapshot {
            collected_at: "2026-12-28T09:26:08Z".parse().expect("test time is valid"),
            releases: id_ord_map! {
                ReleaseDownloads {
                    tag: "cargo-nextest-0.9.1".to_string(),
                    assets: BTreeMap::from([
                        ("a.tar.gz".to_string(), 10),
                        ("b.tar.gz".to_string(), 5),
                    ]),
                },
            },
        };
        let crates_io = CratesIoData {
            crates: id_ord_map! {
                CrateDownloads {
                    name: "cargo-nextest".to_string(),
                    totals: id_ord_map! {
                        CrateTotals {
                            date: date("2026-12-28"),
                            all_time: 1000,
                            recent: 100,
                        },
                    },
                    daily: id_ord_map! {
                        DailyDownloads {
                            date: date("2026-12-27"),
                            other: 20,
                            versions: BTreeMap::from([(4206695, 7)]),
                        },
                    },
                },
            },
        };

        // Saving twice shows that existing files are replaced.
        for _ in 0..2 {
            snapshot.save(dir.path()).expect("saved snapshot");
            crates_io.save(dir.path()).expect("saved crates.io data");
        }

        let data = DownloadData::load(dir.path()).expect("loaded data");
        assert_eq!(data.github, id_ord_map! { snapshot });
        assert_eq!(data.crates_io, crates_io);
    }

    #[test]
    fn test_load_without_data() {
        let dir = tempdir().expect("created temporary directory");
        let error = DownloadData::load(dir.path()).expect_err("an empty directory has no data");
        assert_eq!(
            error.to_string(),
            format!(
                "no statistics found in `{}` \
                 (use --data-dir to select another directory, or run `collect` first)",
                dir.path()
            )
        );
    }

    #[test]
    fn test_load_mismatched_file_name() {
        let dir = tempdir().expect("created temporary directory");
        let path = dir.path().join("github/2026-12-21.json");
        fs::create_dir(dir.path().join("github")).expect("created directory");
        fs::write(
            &path,
            r#"{ "collected_at": "2026-12-28T09:26:08Z", "releases": [] }"#,
        )
        .expect("wrote file");

        let error = DownloadData::load(dir.path()).expect_err("the name doesn't match the date");
        assert_eq!(
            error.to_string(),
            format!("expected `{path}` to be named `2026-12-28.json`, to match the date inside it")
        );
    }
}
