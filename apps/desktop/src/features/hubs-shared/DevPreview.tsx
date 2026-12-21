// Dev-only: renders one hub page standalone. Open /dev-preview.html?page=models|settings|mcp|media|analytics|automations[&tab=...]
import ReactDOM from "react-dom/client";
import "../../styles/index.css";
import ModelsPage from "../models";
import McpPage from "../mcp";
import MediaPage from "../media";
import AnalyticsPage from "../analytics";
import AutomationsPage from "../automations";
import SettingsPage from "../settings";

const q = new URLSearchParams(location.search);
const page = q.get("page") ?? "models";
const Page = { models: ModelsPage, mcp: McpPage, media: MediaPage, analytics: AnalyticsPage, automations: AutomationsPage, settings: () => <SettingsPage initialTab={q.get("tab") ?? undefined} /> }[page] ?? ModelsPage;
ReactDOM.createRoot(document.getElementById("root")!).render(<div className="h-full"><Page /></div>);
