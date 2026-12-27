import React from "react";
import ReactDOM from "react-dom/client";
import "./styles.css";
import { applyTheme } from "./lib/theme";
import { App } from "./App";
import { SERVICE } from "./lib/ipc";
import { Service } from "./pages/Service";

applyTheme();

ReactDOM.createRoot(document.getElementById("root")!).render(
  <React.StrictMode>
    {SERVICE ? <Service /> : <App />}
  </React.StrictMode>,
);
