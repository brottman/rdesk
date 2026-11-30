import { Component, type ErrorInfo, type ReactNode } from "react";
import { AlertTriangle, RefreshCw } from "lucide-react";

/**
 * Catches a render error anywhere below and shows it instead of a blank screen.
 *
 * Without this, one thrown error in any page unmounts the whole tree and leaves
 * an empty dark window: the phone looks crashed, and there is nothing to report.
 * The message is shown so it can be read off the device.
 */
export class ErrorBoundary extends Component<
  { children: ReactNode },
  { error: Error | null }
> {
  state: { error: Error | null } = { error: null };

  static getDerivedStateFromError(error: Error) {
    return { error };
  }

  componentDidCatch(error: Error, info: ErrorInfo) {
    console.error("rDesk render error", error, info.componentStack);
  }

  render() {
    const { error } = this.state;
    if (!error) return this.props.children;

    return (
      <div className="boot-screen">
        <div className="boot-card">
          <div className="boot-icon error">
            <AlertTriangle size={26} />
          </div>
          <h1>Something went wrong</h1>
          <p>{error.message || String(error)}</p>
          <button
            className="button primary"
            onClick={() => {
              this.setState({ error: null });
              window.location.reload();
            }}
          >
            <RefreshCw size={16} /> Restart rDesk
          </button>
        </div>
      </div>
    );
  }
}
