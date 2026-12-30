// Copyright (c) The nextest Contributors
// SPDX-License-Identifier: MIT OR Apache-2.0

//! Shared code for API clients.

use anyhow::{Context, Result, bail};
use reqwest::RequestBuilder;
use serde::de::DeserializeOwned;

/// Sends a request and parses the JSON response.
///
/// `description` says what is being fetched, for error messages.
pub async fn fetch_json<T: DeserializeOwned>(
    request: RequestBuilder,
    description: &str,
) -> Result<T> {
    let response = request
        .send()
        .await
        .with_context(|| format!("failed to fetch {description}"))?;

    let status = response.status();
    if !status.is_success() {
        let body = response.text().await.unwrap_or_default();
        bail!("request for {description} failed with status {status}: {body}");
    }

    response
        .json()
        .await
        .with_context(|| format!("failed to parse {description}"))
}
