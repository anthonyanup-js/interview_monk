import React from "react";
import ReactDOM from "react-dom/client";
import App from "./App";
import { installKeyboardGuards } from "./lib/keyboard";
import "./styles.css";

installKeyboardGuards();

ReactDOM.createRoot(document.getElementById("root") as HTMLElement).render(
  <React.StrictMode>
    <App />
  </React.StrictMode>,
);
