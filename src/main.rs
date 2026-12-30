// Copyright (c) The nextest Contributors
// SPDX-License-Identifier: MIT OR Apache-2.0

//! Download statistics collector for nextest releases and crates.

mod aggregate;
mod canvas;
mod charts;
mod commands;
mod config;
mod crates_io;
mod data;
mod dispatch;
mod format;
mod github;
mod http;
mod query;

use anyhow::Result;

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<()> {
    dispatch::dispatch().await
}
