import { Component, type ErrorInfo, type ReactNode } from "react";

type Props = { children: ReactNode };

type State = { err: Error | null };

/** Catches React render errors so users see text instead of a blank document. */
export class ShellErrorBoundary extends Component<Props, State> {
  state: State = { err: null };

  static getDerivedStateFromError(err: Error): State {
    return { err };
  }

  componentDidCatch(err: Error, info: ErrorInfo): void {
    console.error("[ui]", err, info.componentStack);
  }

  render(): ReactNode {
    if (this.state.err) {
      return (
        <div className="shell err-shell">
          <h1 className="err-shell-title mono uppercase">Dashboard crashed</h1>
          <p className="err-shell-msg mono">{this.state.err.message}</p>
          <p className="muted err-shell-hint mono">
            Open devtools Console for stack. Reload after restarting the Rust
            API if you upgraded the frontend only.
          </p>
          <button
            type="button"
            className="market-chip mono"
            onClick={() => globalThis.location.reload()}
          >
            reload
          </button>
        </div>
      );
    }
    return this.props.children;
  }
}
