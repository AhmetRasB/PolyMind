import type * as T from "@/lib/types";

const stdio = (command: string, args: string[], env: Record<string, string> = {}): T.McpTransport => ({ type: "stdio", command, args, env });
function ce(id: string, name: string, description: string, category: string, o: Partial<T.McpCatalogEntry> & { transport: T.McpTransport }): T.McpCatalogEntry {
  return { id, name, description, category, free: true, params: {}, requires: ["node"], tags: [], license: "MIT", homepage: null, replaces: null, requiresKey: null, ...o };
}
export const MCP_CATALOG: T.McpCatalogEntry[] = [
  ce("freefall-computer-use", "Freefall Computer Use", "Ekranı görüp fare/klavye ile bilgisayarı kullanan ücretsiz ajan (masaüstü + tarayıcı).", "Automation", { replaces: "OpenAI Skydive", homepage: "https://github.com/walidboulanouar/freefall", transport: stdio("npx", ["-y", "freefall-mcp"]), tags: ["computer-use", "desktop"] }),
  ce("playwright", "Playwright", "Tarayıcıyı otomatikleştir: gezinme, tıklama, ekran görüntüsü, test.", "Browser", { replaces: "Browserbase", homepage: "https://github.com/microsoft/playwright-mcp", license: "Apache-2.0", transport: stdio("npx", ["@playwright/mcp@latest"]), tags: ["browser"] }),
  ce("filesystem", "Filesystem", "Seçili klasörlerde güvenli dosya okuma/yazma.", "Development", { homepage: "https://github.com/modelcontextprotocol/servers", params: { allowedDir: "Erişime açılacak klasör" }, transport: stdio("npx", ["-y", "@modelcontextprotocol/server-filesystem", "{allowedDir}"]) }),
  ce("git", "Git", "Depo durumu, diff, commit geçmişi ve dal işlemleri.", "Development", { homepage: "https://github.com/modelcontextprotocol/servers", requires: ["uv"], params: { repository: "Git deposu yolu" }, transport: stdio("uvx", ["mcp-server-git", "--repository", "{repository}"]) }),
  ce("github", "GitHub", "Issue, PR, kod arama ve depo yönetimi.", "Development", { homepage: "https://github.com/github/github-mcp-server", requiresKey: "GITHUB_PERSONAL_ACCESS_TOKEN", requires: ["docker"], params: { GITHUB_PERSONAL_ACCESS_TOKEN: "GitHub kişisel erişim jetonu" }, transport: stdio("docker", ["run", "-i", "--rm", "-e", "GITHUB_PERSONAL_ACCESS_TOKEN", "ghcr.io/github/github-mcp-server"]) }),
  ce("context7", "Context7", "Güncel kütüphane dokümantasyonunu bağlama enjekte eder.", "Knowledge", { replaces: "Paid doc-search tools", homepage: "https://github.com/upstash/context7", transport: stdio("npx", ["-y", "@upstash/context7-mcp"]) }),
  ce("duckduckgo", "DuckDuckGo Search", "Anahtarsız web araması ve sayfa çekme.", "Search", { replaces: "Brave / Tavily Search", homepage: "https://github.com/nickclyde/duckduckgo-mcp-server", requires: ["uv"], transport: stdio("uvx", ["duckduckgo-mcp-server"]) }),
  ce("sequential-thinking", "Sequential Thinking", "Adım adım düşünme ve problem çözme yapısı.", "Reasoning", { homepage: "https://github.com/modelcontextprotocol/servers", transport: stdio("npx", ["-y", "@modelcontextprotocol/server-sequential-thinking"]) }),
  ce("memory", "Memory", "Bilgi grafiği tabanlı kalıcı hafıza.", "Knowledge", { replaces: "Mem0 (paid tier)", homepage: "https://github.com/modelcontextprotocol/servers", transport: stdio("npx", ["-y", "@modelcontextprotocol/server-memory"]) }),
  ce("sqlite", "SQLite", "SQLite veritabanlarını sorgula ve incele.", "Data", { homepage: "https://github.com/modelcontextprotocol/servers", requires: ["uv"], params: { dbPath: "Veritabanı dosyası" }, transport: stdio("uvx", ["mcp-server-sqlite", "--db-path", "{dbPath}"]) }),
  ce("markitdown", "MarkItDown", "PDF, Office, görsel ve ses dosyalarını Markdown'a çevirir.", "Documents", { replaces: "Paid document parsers", homepage: "https://github.com/microsoft/markitdown", requires: ["uv"], transport: stdio("uvx", ["markitdown-mcp"]) }),
  ce("fetch", "Fetch", "Web sayfalarını çekip Markdown olarak döndürür.", "Search", { homepage: "https://github.com/modelcontextprotocol/servers", requires: ["uv"], transport: stdio("uvx", ["mcp-server-fetch"]) }),
  ce("puppeteer", "Puppeteer", "Chromium ile sayfa gezinme ve ekran görüntüsü.", "Browser", { homepage: "https://github.com/modelcontextprotocol/servers", transport: stdio("npx", ["-y", "@modelcontextprotocol/server-puppeteer"]) }),
  ce("postgres", "PostgreSQL", "Salt okunur Postgres sorguları ve şema inceleme.", "Data", { homepage: "https://github.com/modelcontextprotocol/servers", params: { connectionString: "postgresql://…" }, transport: stdio("npx", ["-y", "@modelcontextprotocol/server-postgres", "{connectionString}"]) }),
  ce("docker", "Docker", "Konteyner ve imaj yönetimi.", "Development", { homepage: "https://github.com/QuantGeekDev/docker-mcp", requires: ["uv", "docker"], transport: stdio("uvx", ["docker-mcp"]) }),
  ce("time", "Time", "Saat dilimi dönüşümleri ve geçerli zaman.", "Utility", { homepage: "https://github.com/modelcontextprotocol/servers", requires: ["uv"], transport: stdio("uvx", ["mcp-server-time"]) }),
  ce("excalidraw", "Excalidraw", "Diyagram ve beyaz tahta çizimi üret.", "Design", { replaces: "Miro AI", homepage: "https://github.com/excalidraw/excalidraw-mcp", transport: stdio("npx", ["-y", "excalidraw-mcp"]) }),
  ce("notion", "Notion", "Sayfa ve veritabanlarını okuyup yaz.", "Productivity", { requiresKey: "NOTION_TOKEN", homepage: "https://github.com/makenotion/notion-mcp-server", params: { NOTION_TOKEN: "Notion entegrasyon jetonu" }, transport: stdio("npx", ["-y", "@notionhq/notion-mcp-server"]) }),
  ce("sentry", "Sentry", "Hata ve performans verilerini sorgula.", "Development", { homepage: "https://mcp.sentry.dev", transport: { type: "streamable_http", url: "https://mcp.sentry.dev/mcp", headers: {} }, requires: [] }),
  ce("whisper-local", "Whisper Local", "Yerel whisper.cpp ile ses transkripsiyonu.", "Media", { replaces: "Paid transcription APIs", homepage: "https://github.com/ggml-org/whisper.cpp", requires: ["uv"], transport: stdio("uvx", ["whisper-mcp"]) }),
];

const TOOLSETS: Record<string, [string, string][]> = {
  filesystem: [["read_file", "Read file contents"], ["write_file", "Write a file"], ["list_directory", "List a directory"], ["search_files", "Search files"], ["move_file", "Move a file"]],
  playwright: [["browser_navigate", "Navigate to URL"], ["browser_click", "Click an element"], ["browser_snapshot", "Accessibility snapshot"], ["browser_type", "Type text"], ["browser_take_screenshot", "Take screenshot"]],
  context7: [["resolve-library-id", "Resolve a library id"], ["get-library-docs", "Fetch library docs"]],
  memory: [["create_entities", "Create entities"], ["search_nodes", "Search nodes"], ["read_graph", "Read graph"]],
};

export function mkMcpStatus(cfg: T.McpServerConfig, state: T.McpServerState = "running"): T.McpServerStatus {
  const key = cfg.catalogId ?? cfg.name;
  const ts = (TOOLSETS[key] ?? [["run", "Main tool"], ["status", "Status information"]]).map(([name, description]) => ({ name, description, inputSchema: { type: "object", properties: {} } }));
  return {
    config: cfg, state, tools: state === "running" ? ts : [], resources: state === "running" && key === "filesystem" ? 3 : 0, prompts: state === "running" && key === "context7" ? 2 : 0,
    error: state === "error" ? "connect ECONNREFUSED 127.0.0.1:4000" : null,
    stderrTail: state === "error" ? ["fetch failed: ECONNREFUSED", "retrying in 5s…"] : state === "running" ? ["server ready"] : [],
  };
}
