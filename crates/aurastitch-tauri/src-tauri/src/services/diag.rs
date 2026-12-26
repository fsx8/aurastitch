//! Diagnostic error formatting shared by all command modules.

use aurastitch_diagnostics as diag;

pub(crate) fn diag_string(stage: &'static str, e: anyhow::Error) -> String {
    let info = diag::diagnose_anyhow(&e, Some(stage));
    tracing::error!(
        error_code = %info.code,
        stage = %info.stage.clone().unwrap_or_else(|| stage.to_string()),
        identifiers = ?info.identifiers,
        message = %info.message,
        "operation failed"
    );
    info.format_user_message()
}
