// Copyright (c) The nextest Contributors
// SPDX-License-Identifier: MIT OR Apache-2.0

//! CLI argument parsing and command dispatch.

use crate::{
    aggregate::WeeklyStats,
    charts, commands, config,
    data::DownloadData,
    query::{self, Source, Table},
};
use anyhow::{Context, Result};
use camino::Utf8PathBuf;
use clap::{Args, Parser};

#[derive(Parser, Debug)]
#[command(author, version, about, long_about = None)]
pub struct App {
    /// Path to the directory that statistics are stored in
    #[arg(short, long, default_value = "data", global = true)]
    data_dir: Utf8PathBuf,

    /// Path to the configuration file
    #[arg(short, long, default_value = "config.toml", global = true)]
    config: Utf8PathBuf,

    #[command(subcommand)]
    command: Command,
}

#[derive(Parser, Debug)]
enum Command {
    /// Collect download statistics from GitHub and crates.io
    Collect {
        /// Skip GitHub release statistics collection
        #[arg(long)]
        skip_github: bool,

        /// Skip crates.io statistics collection
        #[arg(long)]
        skip_crates: bool,
    },

    /// Generate charts from collected statistics
    Charts {
        /// Output directory for charts
        #[arg(short, long, default_value = "charts")]
        output: Utf8PathBuf,
    },

    /// Query download statistics
    Query {
        #[command(subcommand)]
        query_type: QueryType,
    },

    /// Export statistics to various formats
    Export {
        #[command(subcommand)]
        export_type: ExportType,
    },
}

#[derive(Parser, Debug)]
enum QueryType {
    /// Show weekly download statistics
    Weekly {
        /// Number of weeks to show (default: 12)
        #[arg(short = 'n', long, default_value = "12")]
        limit: usize,

        /// Source to query
        #[arg(short, long, value_enum, default_value_t = Source::All)]
        source: Source,
    },

    /// Show total downloads
    Total {
        /// Source to query
        #[arg(short, long, value_enum, default_value_t = Source::All)]
        source: Source,
    },

    /// Show latest statistics
    Latest,
}

#[derive(Parser, Debug)]
enum ExportType {
    /// Export to CSV format
    Csv(ExportArgs),

    /// Export to JSON format
    Json(ExportArgs),
}

#[derive(Args, Debug)]
struct ExportArgs {
    /// Output file path
    #[arg(short, long)]
    output: Utf8PathBuf,

    /// What to export
    #[arg(short = 't', long, value_enum, default_value_t = Table::Weekly)]
    table: Table,
}

/// Parse arguments and dispatch to the appropriate command.
pub async fn dispatch() -> Result<()> {
    let args = App::parse();

    match args.command {
        Command::Collect {
            skip_github,
            skip_crates,
        } => {
            let config =
                config::Config::load(&args.config).context("failed to load configuration")?;
            commands::run_collect(&args.data_dir, &config, skip_github, skip_crates).await?;
        }
        Command::Charts { output } => {
            let data = DownloadData::load(&args.data_dir)?;
            charts::generate_all_charts(&data, &output)?;
        }
        Command::Query { query_type } => {
            let data = DownloadData::load(&args.data_dir)?;
            let weekly = WeeklyStats::new(&data);
            match query_type {
                QueryType::Weekly { limit, source } => query::query_weekly(&weekly, limit, source),
                QueryType::Total { source } => query::query_total(&weekly, source),
                QueryType::Latest => query::query_latest(&data, &weekly)?,
            }
        }
        Command::Export { export_type } => {
            let data = DownloadData::load(&args.data_dir)?;
            match export_type {
                ExportType::Csv(ExportArgs { output, table }) => {
                    query::export_csv(&data, &output, table)?
                }
                ExportType::Json(ExportArgs { output, table }) => {
                    query::export_json(&data, &output, table)?
                }
            }
        }
    }

    Ok(())
}
