# nextest download statistics collector

Automated collection of download statistics for nextest across multiple sources.

## Overview

This tool collects and aggregates download statistics from:

- **GitHub Releases**: Binary download counts for cargo-nextest releases
- **crates.io**: Daily download counts for `cargo-nextest`

Data is stored as JSON files in this repository. Weekly statistics and charts are computed from it.

## Architecture

### Data sources

#### GitHub releases API
- Provides **cumulative** download counts per release asset
- Sampled daily to compute download deltas over time

#### crates.io API
- Provides **daily** download counts (native time-series)
- Returns the last 90 days of historical data
- Lists the most recent versions individually, and combines the downloads of all other versions. When a version stops being listed, its past downloads move into the combined count, so each collection replaces all the data for the days it covers.
- The tracked crates are listed in `config.toml`. Currently, this is only `cargo-nextest`.

### Weekly aggregates

Weekly downloads are computed whenever they're needed, and aren't stored. Weeks run from Monday to Sunday. Only weeks with complete data are included, so the current week isn't included until it's over.

GitHub's counts are cumulative, so the increase between two snapshots is spread evenly over the time between them. For example, no snapshots were taken between 2025-11-20 and 2026-01-24, so the weekly numbers for that period are averages.

### Data files

`data/github/<date>.json` has the cumulative download count of each release asset on that date (in UTC):

```json
{
  "collected_at": "2026-12-28T09:26:08Z",
  "releases": [
    {
      "tag": "cargo-nextest-0.9.154",
      "assets": {
        "cargo-nextest-0.9.154-x86_64-unknown-linux-gnu.tar.gz": 12345
      }
    }
  ]
}
```

`data/crates-io.json` has the downloads of each crate:

```json
[
  {
    "name": "cargo-nextest",
    "totals": [
      {
        "date": "2026-12-28",
        "all_time": 14961877,
        "recent": 1969526
      }
    ],
    "daily": [
      {
        "date": "2026-12-27",
        "other": 3806,
        "versions": {
          "4206695": 7294
        }
      }
    ]
  }
]
```

- `totals` has the numbers that crates.io reported on each collection date. `recent` is the downloads in the last 90 days.
- `daily` has the downloads on each day. `versions` has the versions that crates.io lists individually, by numeric ID, and `other` has all the other versions combined.

## Usage

### Running locally

```bash
# Collect all statistics into the data directory
cargo run --release -- collect

# Skip specific sources
cargo run --release -- collect --skip-github
cargo run --release -- collect --skip-crates

# Generate charts
cargo run --release -- charts

# Use another data directory
cargo run --release -- --data-dir /path/to/data collect
```

### Querying the data

```bash
# Weekly downloads from both sources, or from only one of them
cargo run --release -- query weekly
cargo run --release -- query weekly --source github --limit 10

# Total downloads over all complete weeks
cargo run --release -- query total

# Export to CSV or JSON for use in other tools
cargo run --release -- export csv --table weekly --output weekly.csv
cargo run --release -- export json --table daily --output daily.json
```

## Automated collection

A GitHub Actions workflow runs every day at 02:17 UTC to:

1. Fetch latest statistics from both sources
2. Update the files in `data/`
3. Generate the charts (only on Mondays, and when started manually)
4. Commit the updated files to the repository

The workflow can also be triggered manually via the Actions tab.

## Limitations

### GitHub releases
- API only provides cumulative counts (not time-series)
- Historical trends only available from when collection started

### crates.io
- Only provides the last 90 days of data
- Version field is a numeric ID, not semantic version
- Rate limit: 1 request per second

## Development

### Project structure

```
src/
├── main.rs        # Entry point
├── dispatch.rs    # CLI argument parsing
├── config.rs      # Configuration file
├── commands.rs    # Collecting statistics
├── github.rs      # GitHub API client
├── crates_io.rs   # crates.io API client
├── http.rs        # Shared code for API clients
├── data.rs        # Data files
├── aggregate.rs   # Weekly aggregation logic
├── query.rs       # Queries and exports
├── charts.rs      # Charts
├── canvas.rs      # Drawing and text for charts
└── format.rs      # Number formatting
```

### Testing

```bash
# Run all tests
cargo test

# Check compilation
cargo check

# Collect into a test directory
cargo run -- --data-dir test-data collect
```

## Future enhancements

Potential additions:

- **Additional sources**:
  - Homebrew install counts
  - Docker Hub pulls
  - Package manager statistics (winget, etc.)
- **Incremental updates**: Only fetch new data since last run
- **Geographic distribution**: If APIs provide location data

## License

Licensed under either of:

- MIT License ([LICENSE-MIT](LICENSE-MIT))
- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE))

at your option.
