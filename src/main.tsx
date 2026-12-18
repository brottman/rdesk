import ReactDOM from "react-dom/client";
import App from "./App";
import { ConnectionIndicator } from "./components/ConnectionIndicator";
import { ErrorBoundary } from "./components/ErrorBoundary";
import { UpdatePrompt } from "./components/UpdatePrompt";
import "./styles.css";

const indicatorWindow = Boolean(
  (window as unknown as { __RDESK_CONNECTION_INDICATOR__?: boolean })
    .__RDESK_CONNECTION_INDICATOR__,
);

// Apply the saved theme before the first paint (light is the default).
const storedTheme = window.localStorage.getItem("rdesk-theme");
document.documentElement.dataset.theme = storedTheme === "dark" ? "dark" : "light";
if (indicatorWindow) {
  document.documentElement.dataset.indicator = "true";
}

const root = ReactDOM.createRoot(document.getElementById("root") as HTMLElement);
if (indicatorWindow) {
  root.render(<ConnectionIndicator />);
} else {
  root.render(
    <ErrorBoundary>
      <App />
      <UpdatePrompt />
    </ErrorBoundary>,
  );
}
