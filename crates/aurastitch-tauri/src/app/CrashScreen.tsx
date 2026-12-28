import React from "react";
import { useTr } from "../i18n";

function Message(props: { error: string }) {
  const tr = useTr();
  return (
    <div role="alert" className="pt-crash">
      <h1>{tr("Something went wrong in this window")}</h1>
      <p>{tr("Your project is kept. Reload the window to go on.")}</p>
      <pre>{props.error}</pre>
      <button type="button" className="pt-btn" onClick={() => window.location.reload()}>
        {tr("Reload")}
      </button>
    </div>
  );
}

/** Without this a fault while drawing leaves the window blank. */
export class CrashScreen extends React.Component<
  { children: React.ReactNode },
  { error: string | null }
> {
  state: { error: string | null } = { error: null };

  static getDerivedStateFromError(error: unknown) {
    const stack = error instanceof Error ? (error.stack ?? "") : "";
    return { error: `${String(error)}\n${stack}` };
  }

  render() {
    return this.state.error === null ? this.props.children : <Message error={this.state.error} />;
  }
}
