use axum::{
    extract::{Path, State},
    http::HeaderMap,
    response::IntoResponse,
};
use bytes::Bytes;
use hmac::{Hmac, Mac};
use serde_json::Value;
use sha2::Sha256;
use std::process::Stdio;
use std::time::Duration;
use tokio::io::AsyncWriteExt;
use tokio::process::Command;

use crate::{config::HookConfig, error::AppError, AppState};

pub async fn handle_webhook(
    State(state): State<AppState>,
    Path(hook_id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<impl IntoResponse, AppError> {
    let hook = state
        .hooks
        .get(&hook_id)
        .ok_or(AppError::NotFound)
        .inspect_err(|_| tracing::warn!(hook_id, "hook not found"))?;

    let sig_header = headers
        .get("x-hub-signature-256")
        .and_then(|v| v.to_str().ok())
        .ok_or(AppError::MissingSignature)
        .inspect_err(|_| tracing::warn!(hook_id, "missing signature header"))?;

    verify_signature(&hook.secret, &body, sig_header)
        .inspect_err(|_| tracing::warn!(hook_id, "signature verification failed"))?;

    validate_headers(hook, &headers)
        .inspect_err(|e| tracing::warn!(hook_id, error = %e, "header validation failed"))?;

    let payload: Value = serde_json::from_slice(&body)
        .map_err(|_| AppError::InvalidJson)
        .inspect_err(|_| tracing::warn!(hook_id, "invalid JSON body"))?;

    validate_payload(hook, &payload)
        .inspect_err(|e| tracing::warn!(hook_id, error = %e, "payload validation failed"))?;

    let body_str = std::str::from_utf8(&body).unwrap_or("");
    let event = headers
        .get("x-github-event")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    let delivery = headers
        .get("x-github-delivery")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");

    tracing::debug!(hook_id, event, delivery, "dispatching script");

    let env = ScriptEnv {
        hook_id: &hook_id,
        event,
        delivery,
        payload: body_str,
    };

    run_script(&hook.command, &env, state.script_timeout)
        .await
        .inspect_err(|e| tracing::error!(hook_id, event, error = %e, "script failed"))?;

    tracing::info!(hook_id, event, delivery, "webhook dispatched");
    Ok("ok")
}

fn verify_signature(secret: &str, body: &[u8], header: &str) -> Result<(), AppError> {
    let expected_hex = header
        .strip_prefix("sha256=")
        .ok_or(AppError::InvalidSignature)?;

    let mut mac = Hmac::<Sha256>::new_from_slice(secret.as_bytes()).expect("HMAC accepts any key");
    mac.update(body);
    let computed = hex::encode(mac.finalize().into_bytes());

    // constant-time compare to prevent timing attacks
    let mismatch = computed.len() != expected_hex.len()
        || computed
            .bytes()
            .zip(expected_hex.bytes())
            .fold(0u8, |acc, (a, b)| acc | (a ^ b))
            != 0;

    if mismatch {
        return Err(AppError::InvalidSignature);
    }
    Ok(())
}

fn validate_headers(hook: &HookConfig, headers: &HeaderMap) -> Result<(), AppError> {
    for (name, expected) in &hook.validate.headers {
        let actual = headers
            .get(name.as_str().to_lowercase())
            .and_then(|v| v.to_str().ok())
            .ok_or_else(|| AppError::HeaderMismatch(name.clone()))?;

        if actual != expected {
            return Err(AppError::HeaderMismatch(name.clone()));
        }
    }
    Ok(())
}

fn validate_payload(hook: &HookConfig, payload: &Value) -> Result<(), AppError> {
    for (path, expected) in &hook.validate.payload {
        let actual = json_path(payload, path)
            .and_then(|v| v.as_str())
            .ok_or_else(|| AppError::PayloadMismatch(path.clone()))?;

        if actual != expected {
            return Err(AppError::PayloadMismatch(path.clone()));
        }
    }
    Ok(())
}

fn json_path<'a>(value: &'a Value, path: &str) -> Option<&'a Value> {
    path.split('.').try_fold(value, |cur, key| cur.get(key))
}

struct ScriptEnv<'a> {
    hook_id: &'a str,
    event: &'a str,
    delivery: &'a str,
    payload: &'a str,
}

async fn run_script(script: &str, env: &ScriptEnv<'_>, timeout_secs: u64) -> Result<(), AppError> {
    let fut = execute_script(script, env);
    tokio::time::timeout(Duration::from_secs(timeout_secs), fut)
        .await
        .map_err(|_| AppError::ScriptError(format!("script timed out after {}s", timeout_secs)))?
}

async fn execute_script(script: &str, env: &ScriptEnv<'_>) -> Result<(), AppError> {
    tracing::debug!(hook_id = env.hook_id, script, "spawning script");

    let mut child = Command::new("sh")
        .arg("-c")
        .arg(script)
        .env("WEBHOOK_HOOK_ID", env.hook_id)
        .env("WEBHOOK_EVENT", env.event)
        .env("WEBHOOK_DELIVERY", env.delivery)
        .env("WEBHOOK_PAYLOAD", env.payload)
        .stdin(Stdio::piped())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| AppError::ScriptError(e.to_string()))?;

    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(env.payload.as_bytes())
            .await
            .map_err(|e| AppError::ScriptError(e.to_string()))?;
    }

    let status = child
        .wait()
        .await
        .map_err(|e| AppError::ScriptError(e.to_string()))?;

    tracing::debug!(hook_id = env.hook_id, code = %status, "script exited");

    if !status.success() {
        return Err(AppError::ScriptError(format!(
            "script exited with {}",
            status
        )));
    }
    Ok(())
}
