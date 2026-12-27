import React from "react";
import ReactDOM from "react-dom/client";
import App from "./App";
import { installKeyboardGuards } from "./lib/keyboard";
import { installPointerFocus } from "./lib/pointer";
import "./styles.css";

installKeyboardGuards();
installPointerFocus();

ReactDOM.createRoot(document.getElementById("root") as HTMLElement).render(
  <React.StrictMode>
    <App />
  </React.StrictMode>,
);
