import { describe, expect, it } from "vitest";
import {
  addPending,
  endPending,
  firstCommandWord,
  foldSearch,
  isDestructiveTool,
  mcpErrorHeadline,
  newToolNames,
  parseMcpImport,
  serverDomId,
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
    expect(firstCommandWord("uvx")).toBe("uvx");
    expect(firstCommandWord("")).toBe("");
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
