import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import "./index.css";
import { App } from "./App";
import { ShellErrorBoundary } from "./ShellErrorBoundary";

createRoot(document.getElementById("root")!).render(
  <StrictMode>
    <ShellErrorBoundary>
      <App />
    </ShellErrorBoundary>
  </StrictMode>,
);
