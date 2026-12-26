/**
 * Once-per-webview-session gate for the untitled-autosave recovery prompt:
 * the prompt may raise at most once per webview session,
 * on the boot marker.
 *
 * Module scope on purpose — the previous `useRef` gate reset on any AppShell
 * remount, so a webview reload mid-session (observed under full-CPU debug
 * renders) re-armed the boot effect while the stale `unsaved.autosave.json`
 * still made `untitled_autosave_available` true, and the dialog re-raised
 * over whatever the user was doing. Only a real page load starts a new
 * session and may prompt again.
 */
let raised = false;

export function recoveryPromptAlreadyRaised(): boolean {
  return raised;
}

export function markRecoveryPromptRaised(): void {
  raised = true;
}

/** Vitest workers share module state across tests in one file. */
export function resetRecoveryPromptGateForTests(): void {
  raised = false;
}
