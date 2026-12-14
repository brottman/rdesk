import ReactDOM from "react-dom/client";
import App from "./App";
import { ErrorBoundary } from "./components/ErrorBoundary";
import { UpdatePrompt } from "./components/UpdatePrompt";
import "./styles.css";

// Apply the saved theme before the first paint (light is the default).
const storedTheme = window.localStorage.getItem("rdesk-theme");
document.documentElement.dataset.theme = storedTheme === "dark" ? "dark" : "light";

ReactDOM.createRoot(document.getElementById("root") as HTMLElement).render(
  <ErrorBoundary>
    <App />
    <UpdatePrompt />
  </ErrorBoundary>,
);
