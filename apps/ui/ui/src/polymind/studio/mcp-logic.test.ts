import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";
import {
  addPending,
  commandsToConfirm,
  endPending,
  firstCommandWord,
  foldSearch,
  importTexts,
  isDestructiveTool,
  mcpErrorHeadline,
  mcpViewSearch,
  newToolNames,
  parseMcpImport,
  pathParamProblem,
  reviewLines,
  runsProgram,
  serverDomId,
  startsOnImport,
  switchBlocked,
  toolWords,
} from "./mcp-logic.ts";

describe("parseMcpImport", () => {
  it("accepts valid entries and lists the invalid ones with a reason", () => {
    const res = parseMcpImport(
      JSON.stringify({
        mcpServers: {
          fs: { command: "npx", args: ["-y", "server-filesystem", "/tmp"] },
          remote: { url: "https://example.com/mcp" },
          "bad name!": { args: ["x"] },
          nope: "just a string",
        },
      }),
    );
    expect(res.fatal).toBeUndefined();
    expect(res.valid).toEqual([
      { name: "fs", command: "npx", address: null },
      { name: "remote", command: null, address: "https://example.com/mcp" },
    ]);
    expect(res.invalid).toEqual([
      { name: "bad name!", reason: "noCommandOrUrl" },
      { name: "nope", reason: "notObject" },
    ]);
    expect(Object.keys(JSON.parse(res.json).mcpServers)).toEqual(["fs", "remote"]);
  });
  it("leaves out only the entry whose name has hidden characters", () => {
    for (const mark of ["\u202E", "\u3164", "\u00AD", "\u{E0041}"]) {
      const res = parseMcpImport(JSON.stringify({ mcpServers: { good: { command: "npx" }, [`b${mark}d`]: { command: "npx" } } }));
      expect(res.valid.map((v) => v.name)).toEqual(["good"]);
      expect(res.invalid).toEqual([{ name: `b${mark}d`, reason: "hiddenName" }]);
      expect(Object.keys(JSON.parse(res.json).mcpServers)).toEqual(["good"]);
    }
  });
  it("reads the other common layouts", () => {
    expect(parseMcpImport('{"servers":{"a":{"command":"uvx","args":["x"]}}}').valid).toHaveLength(1);
    expect(parseMcpImport('{"a":{"command":["node","x.js"]},"b":{"url":"http://localhost:1/mcp"}}').valid).toHaveLength(2);
    expect(parseMcpImport('"mcpServers": {"a":{"command":"npx"}},').valid).toHaveLength(1);
  });
  it("explains a paste that cannot be read at all", () => {
    expect(parseMcpImport("").fatal).toBe("empty");
    expect(parseMcpImport("{ nope").fatal).toBe("notJson");
    expect(parseMcpImport("[1,2]").fatal).toBe("notObject");
    expect(parseMcpImport('{"mcpServers":{}}').fatal).toBe("noServers");
    expect(parseMcpImport('{"theme":"dark"}').fatal).toBe("noServers");
  });
  it("rejects addresses that are not http(s) and sse without an address", () => {
    expect(parseMcpImport('{"a":{"url":"ftp://x/y"}}').invalid[0]?.reason).toBe("badAddress");
    expect(parseMcpImport('{"a":{"type":"sse","command":"x"}}').invalid[0]?.reason).toBe("needsAddress");
    expect(parseMcpImport('{"a":{"command":"x","args":"oops"}}').invalid[0]?.reason).toBe("badArgs");
  });
  it("returns no json when nothing is valid", () => {
    const res = parseMcpImport('{"a":{"foo":1}}');
    expect(res.valid).toEqual([]);
    expect(res.json).toBe("");
    expect(res.invalid).toHaveLength(1);
  });
});

describe("isDestructiveTool", () => {
  it("flags tools that delete, write, execute or kill", () => {
    for (const n of [
      "delete_file",
      "delete_directory",
      "write_file",
      "removeItem",
      "drop_table",
      "exec_command",
      "executeSql",
      "shell",
      "kill-process",
      "danger_wipe",
      "start_process",
      "interact_with_process",
      "run_command",
      "browser_evaluate",
      "Powershell-Tool",
    ]) {
      expect(isDestructiveTool(n), n).toBe(true);
    }
  });
  it("leaves read-only tools alone", () => {
    for (const n of ["read_file", "list_directory", "search_files", "get_file_info", "edit_file", "list_processes", "read_process_output", "runtime_info", "dropbox_search".replace("dropbox", "files")]) {
      expect(isDestructiveTool(n), n).toBe(false);
    }
  });
  it("splits names into words", () => {
    expect(toolWords("deleteDirectory")).toEqual(["delete", "directory"]);
    expect(toolWords("write_file")).toEqual(["write", "file"]);
  });
});

describe("newToolNames", () => {
  it("lists tools that were not there when the user last looked, and nothing without a baseline", () => {
    expect(newToolNames(undefined, ["a", "b"])).toEqual([]);
    expect(newToolNames(["a"], ["a", "danger_wipe"])).toEqual(["danger_wipe"]);
    expect(newToolNames(["a", "b"], ["a"])).toEqual([]);
  });
});

describe("firstCommandWord", () => {
  it("returns the program, keeping spaces inside a quoted path", () => {
    expect(firstCommandWord("npx -y @scope/server /tmp")).toBe("npx");
    expect(firstCommandWord('"C:\\Program Files\\nodejs\\npx.cmd" -y x')).toBe("C:\\Program Files\\nodejs\\npx.cmd");
    expect(firstCommandWord('"/opt/my \\"tool\\"/bin" --serve')).toBe('/opt/my "tool"/bin');
    // a review doubles a typed backslash (S2-243)
    expect(firstCommandWord('"C:\\\\Program Files\\\\x.exe" --y')).toBe("C:\\Program Files\\x.exe");
    expect(firstCommandWord('"C:\\\\my \\"x\\"\\\\" --y')).toBe('C:\\my "x"\\');
    expect(firstCommandWord("uvx")).toBe("uvx");
    expect(firstCommandWord("")).toBe("");
  });
});

describe("tool server reviews", () => {
  const sse = { transport: "sse", runsProgram: true, commandLine: "npx -y mcp-remote https://h.invalid/sse" };
  const http = { transport: "http", runsProgram: false, commandLine: "https://h.invalid/mcp" };
  const stdio = { transport: "stdio", runsProgram: true, commandLine: "uvx a" };

  it("confirm the command line of every server that runs a program, SSE too", () => {
    expect(commandsToConfirm([sse, http, stdio])).toEqual([sse.commandLine, stdio.commandLine]);
  });

  it("go by the connection type when an older server does not say what runs", () => {
    expect(runsProgram({ transport: "stdio" })).toBe(true);
    expect(runsProgram({ transport: "sse" })).toBe(false);
    expect(runsProgram({ transport: "http" })).toBe(false);
  });

  it("give each variable or header its own line (S2-242)", () => {
    expect(reviewLines([{ key: "A", value: "1, B=2" }, { key: "C", value: "3" }], ["A", "C"])).toEqual(["A=1, B=2", "C=3"]);
    expect(reviewLines([{ key: "Authorization", value: "Bearer x", variable: "H0" }], [])).toEqual(["Authorization (H0)=Bearer x"]);
    expect(reviewLines(undefined, ["A", "B"])).toEqual(["A", "B"]);
    expect(reviewLines([{ key: "A", value: "x\u202Ey" }], [])).toEqual(["A=x\\u{202E}y"]);
  });
});

describe("what the import says about the chosen servers", () => {
  const on = { transport: "stdio", runsProgram: true, enabled: true, commandLine: "uvx a" };
  const off = { ...on, enabled: false, commandLine: "uvx b" };
  const sseOff = { transport: "sse", runsProgram: true, enabled: false, commandLine: "npx -y mcp-remote https://h.invalid/sse" };
  const http = { transport: "http", runsProgram: false, enabled: true, commandLine: "https://h.invalid/mcp" };

  it("counts only servers that start a program at once", () => {
    expect([on, off, sseOff, http].map(startsOnImport)).toEqual([true, false, false, false]);
    expect(importTexts([on, on, off]).warn).toEqual({ key: "mcp.importWarnText", params: { n: 2 } });
    expect(importTexts([on, off]).warn).toEqual({ key: "mcp.importWarnTextOne" });
  });

  it("is a plain import when every program is saved switched off", () => {
    expect(importTexts([off, sseOff])).toEqual({
      warn: null,
      title: { key: "mcp.importOffTitle" },
      lead: { key: "mcp.importOffText" },
      button: { key: "mcp.importConfirm", params: { n: 2 } },
    });
  });

  it("says how many run when only some do", () => {
    expect(importTexts([on, off, http])).toEqual({
      warn: { key: "mcp.importWarnTextOne" },
      title: { key: "mcp.importWarnTitle" },
      lead: { key: "mcp.importRunTextSome", params: { runs: 1, n: 2 } },
      button: { key: "mcp.importRunSome", params: { n: 3, runs: 1 } },
    });
  });

  it("keeps the old texts when every chosen server starts", () => {
    expect(importTexts([on, on])).toMatchObject({
      title: { key: "mcp.importRunTitle" },
      lead: { key: "mcp.importRunText" },
      button: { key: "mcp.importRun", params: { n: 2 } },
    });
  });

  it("still confirms the command of a server that is saved switched off", () => {
    expect(commandsToConfirm([on, off, sseOff, http])).toEqual([on.commandLine, off.commandLine, sseOff.commandLine]);
  });
});

describe("the import confirm step", () => {
  const read = (path: string) => readFileSync(new URL(path, import.meta.url), "utf8");
  const panel = read("./mcp-panel.tsx");
  const part = (name: string) => panel.match(new RegExp(`function ${name}\\(props[\\s\\S]*?\\n\\}\\n`, "u"))?.[0] ?? "";

  it("puts the command in its own block and every other part on its own line", () => {
    const review = panel.slice(panel.indexOf('data-testid="mcp-import-review"'));
    expect(review.match(/<ImportReviewItem of=\{s\} \/>/gu)).toHaveLength(2);
    const item = part("ImportReviewItem");
    expect(item).toContain('<Code label={ps("mcp.command")}>{visibleText(props.of.commandLine)}</Code>');
    for (const name of ["ImportAddress", "ImportEnv", "ImportIgnored", "ImportOff"]) {
      expect(item, name).toContain(`<${name} of={props.of} />`);
      expect(part(name), name).toMatch(/<span class="[^"]*\bstudio-import-line\b/u);
    }
    expect(read("./studio.css")).toMatch(/\.studio-import-line \{\s*display: block;/u);
  });

  it("has its texts in English and Turkish, with the same placeholders", () => {
    const i18n = read("./i18n.ts");
    for (const key of ["mcp.importRunTextSome", "mcp.importRunSome", "mcp.importOffTitle", "mcp.importOffText", "mcp.importOff"]) {
      const texts = [...i18n.matchAll(new RegExp(`"${key.replace(/\./gu, "\\.")}": "([^"]+)"`, "gu"))].map((m) => m[1]!);
      expect(texts, key).toHaveLength(2);
      const holes = texts.map((t) => (t.match(/\{\w+\}/gu) ?? []).sort());
      expect(holes[0], key).toEqual(holes[1]);
    }
  });
});

describe("serverDomId", () => {
  it("gives different names different ids that are safe in HTML", () => {
    expect(serverDomId("çay")).not.toBe(serverDomId("şay"));
    expect(serverDomId("my server.v2")).toMatch(/^studio-mcp-[A-Za-z0-9_-]+$/u);
    expect(serverDomId("filesystem")).toBe("studio-mcp-filesystem");
  });
});

describe("foldSearch", () => {
  it("matches Turkish capitals in any UI language", () => {
    expect(foldSearch("İNCELER")).toBe(foldSearch("inceler"));
    expect(foldSearch("INCELER")).toBe(foldSearch("inceler"));
    expect(foldSearch("YÖNETİR")).toBe(foldSearch("yönetir"));
    expect(foldSearch("İŞLER")).toBe(foldSearch("işler"));
    expect(foldSearch("Kubernetes kümelerini inceler").includes(foldSearch("İNCELER"))).toBe(true);
  });
});

describe("switching a server while a call is in flight", () => {
  it("keeps the switch usable for a server that is still starting", () => {
    expect(switchBlocked(true, { enabled: true, state: "starting" })).toBe(false);
    expect(switchBlocked(true, { enabled: false, state: "disabled" })).toBe(true);
    expect(switchBlocked(true, { enabled: true, state: "running" })).toBe(true);
    expect(switchBlocked(false, { enabled: true, state: "running" })).toBe(false);
  });
  it("counts overlapping calls per server", () => {
    let busy = addPending(new Map(), "fs");
    busy = addPending(busy, "fs");
    busy = endPending(busy, "fs");
    expect(busy.has("fs")).toBe(true);
    busy = endPending(busy, "fs");
    expect(busy.has("fs")).toBe(false);
  });
});

describe("mcpErrorHeadline", () => {
  it("gives raw manager errors a translated headline", () => {
    expect(mcpErrorHeadline("cannot start 'uvx': No such file or directory (os error 2)")).toBe("start");
    expect(mcpErrorHeadline("cannot start SSE bridge (needs Node/npx): boom")).toBe("bridge");
    expect(mcpErrorHeadline("initialize failed: Transport closed (retrying)")).toBe("handshake");
    expect(mcpErrorHeadline("tools/list failed: timeout")).toBe("tools");
    expect(mcpErrorHeadline("connection closed (Cancelled); last stderr: x")).toBe("closed");
    expect(mcpErrorHeadline("something new")).toBe("other");
  });
});

describe("MCP install folder check (S2-157)", () => {
  it("refuses what a shell-less start cannot use", () => {
    expect(pathParamProblem("-rf", false)).toBe("flag");
    expect(pathParamProblem("~/Documents", false)).toBe("tilde");
    expect(pathParamProblem("~", false)).toBe("tilde");
    expect(pathParamProblem("../../..", false)).toBe("relative");
    expect(pathParamProblem("Documents", false)).toBe("relative");
    expect(pathParamProblem("C:\\Users\\x", false)).toBe("windows");
    expect(pathParamProblem("/tmp/a\tb", false)).toBe("control");
  });
  it("accepts full paths of this system, and an empty field", () => {
    expect(pathParamProblem("/Users/ayse/Belgeler", false)).toBeNull();
    expect(pathParamProblem("  /srv/data  ", false)).toBeNull();
    expect(pathParamProblem("", false)).toBeNull();
    expect(pathParamProblem("C:\\Users\\x", true)).toBeNull();
    expect(pathParamProblem("\\\\server\\share", true)).toBeNull();
    expect(pathParamProblem("Users\\x", true)).toBe("relative");
  });
});

describe("MCP view in the address (S2-157)", () => {
  it("keeps ?view=market only for the marketplace and leaves other params alone", () => {
    expect(mcpViewSearch("", "market")).toBe("?view=market");
    expect(mcpViewSearch("?view=market", "installed")).toBe("");
    expect(mcpViewSearch("?tab=mcp&view=market", "installed")).toBe("?tab=mcp");
    expect(mcpViewSearch("?tab=mcp", "market")).toBe("?tab=mcp&view=market");
  });
});

describe("MCP dialogs and the keyboard (S2-157)", () => {
  const panel = readFileSync(new URL("./mcp-panel.tsx", import.meta.url), "utf8");
  const i18n = readFileSync(new URL("./i18n.ts", import.meta.url), "utf8");
  it("Enter in an install field goes to the review, and focus starts in the first field", () => {
    expect(panel).toMatch(/<form\s+ref=\{\(el\) => \(fields = el\)\}[\s\S]*?onSubmit=/);
    expect(panel).toContain('<button type="submit" hidden');
    expect(panel).toContain('initialFocus={() => fields?.querySelector<HTMLElement>("input, textarea") ?? null}');
  });
  it("closing the import dialog with pasted text asks first", () => {
    expect(panel).toContain("onClose={() => void requestClose()}");
    expect(panel).toContain('title: ps("mcp.discardTitle")');
  });
  it("has every new text in English and Turkish", () => {
    for (const key of ["mcp.path.flag", "mcp.path.tilde", "mcp.path.relative", "mcp.path.windows", "mcp.path.control", "mcp.discardTitle", "mcp.discardMessage", "mcp.discardConfirm"]) {
      expect(i18n.split(`"${key}":`).length - 1).toBe(2);
    }
  });
});

describe("which list of servers a paste is read from (S2-272)", () => {
  const one = { s: { command: "x" } };
  const read = (doc: unknown) => {
    const p = parseMcpImport(JSON.stringify(doc));
    return { names: p.valid.map((v) => v.name), invalid: p.invalid.map((v) => v.name), ignored: p.ignoredLists, fatal: p.fatal };
  };

  it("reads the first list with something in it, as the server does", () => {
    for (const doc of [
      { mcpServers: {}, servers: one },
      { mcpServers: null, servers: one },
      { mcpServers: [], servers: one },
      { mcpServers: "x", servers: {}, mcp: one },
      { mcp: { servers: one } },
      { mcp: { inputs: [], servers: one, extra: {} } },
      { mcp: { mcpServers: one }, mcpServers: {} },
      { mcp: one },
      one,
    ]) {
      expect(read(doc), JSON.stringify(doc)).toEqual({ names: ["s"], invalid: [], ignored: [], fatal: undefined });
    }
  });

  it("takes a server that is called like a list for a server", () => {
    expect(read({ mcp: { servers: { command: "x" }, t: { url: "https://h.invalid/" } } }).names).toEqual(["servers", "t"]);
    expect(read({ mcp: { servers: { command: { command: "x" } } } }).names).toEqual(["command"]);
  });

  it("names every filled list that is not read, and sends only the one that is", () => {
    const other = { t: { command: "y" } };
    for (const [doc, ignored, from] of [
      [{ mcpServers: one, servers: other }, ["servers"], "mcpServers"],
      [{ servers: one, mcp: other, mcp_servers: {} }, ["mcp"], "servers"],
      [{ mcp: { servers: other }, servers: one }, ["mcp.servers"], "servers"],
      [{ mcp: { servers: one, ...other } }, ["mcp"], "mcp.servers"],
      [{ mcpServers: one, servers: other, mcp_servers: other }, ["servers", "mcp_servers"], "mcpServers"],
    ] as const) {
      const got = read(doc);
      expect(got.names, JSON.stringify(doc)).toEqual(["s"]);
      expect(got.ignored).toEqual(ignored.map((i) => ({ ignored: i, read: from })));
      expect(JSON.parse(parseMcpImport(JSON.stringify(doc)).json)).toEqual({ mcpServers: one });
    }
  });

  it("still names the other list when nothing in the first can be used", () => {
    expect(read({ mcpServers: { bad: {} }, servers: one })).toEqual({
      names: [],
      invalid: ["bad"],
      ignored: [{ ignored: "servers", read: "mcpServers" }],
      fatal: undefined,
    });
  });

  it("finds no servers when every list is empty, whatever stands beside them", () => {
    for (const doc of [{ mcpServers: {}, servers: {} }, { mcp: { servers: {} } }, { mcpServers: {}, s: { command: "x" } }]) {
      expect(read(doc).fatal, JSON.stringify(doc)).toBe("noServers");
    }
  });
});
