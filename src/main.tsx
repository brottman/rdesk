import ReactDOM from "react-dom/client";
import App from "./App";
import { UpdatePrompt } from "./components/UpdatePrompt";
import "./styles.css";

ReactDOM.createRoot(document.getElementById("root") as HTMLElement).render(
  <>
    <App />
    <UpdatePrompt />
  </>,
);
