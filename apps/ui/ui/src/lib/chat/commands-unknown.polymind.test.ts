import { afterEach, describe, expect, it } from "vitest";
import {
  buildFallbackSlashCommands,
  buildSlashCommandsFromEntries,
  replaceSlashCommands,
  unknownSlashCommandName,
} from "./commands.ts";

const serverList = () =>
  buildSlashCommandsFromEntries([
    { name: "compact", textAliases: ["/compact"], description: "Compact", source: "native" },
  ] as unknown as Parameters<typeof buildSlashCommandsFromEntries>[0]);

describe("unknown slash commands (Polymind)", () => {
  afterEach(() => replaceSlashCommands(buildFallbackSlashCommands()));

  it("names an unknown /word once the server's list is loaded", () => {
    replaceSlashCommands(serverList());
    expect(unknownSlashCommandName("/foo")).toBe("foo");
    expect(unknownSlashCommandName("  /foo bar baz")).toBe("foo");
    expect(unknownSlashCommandName("/çalış")).toBe("çalış");
  });

  it("leaves known commands, paths and plain text alone", () => {
    replaceSlashCommands(serverList());
    expect(unknownSlashCommandName("/compact")).toBeNull();
    expect(unknownSlashCommandName("/help")).toBeNull();
    expect(unknownSlashCommandName("/Users/me/project is my folder")).toBeNull();
    expect(unknownSlashCommandName("/tmp/x")).toBeNull();
    expect(unknownSlashCommandName("hello /foo")).toBeNull();
    expect(unknownSlashCommandName("/")).toBeNull();
    expect(unknownSlashCommandName("/123")).toBeNull();
  });

  it("sends a message that starts with a folder, but still catches /foo (S2-154)", () => {
    replaceSlashCommands(serverList());
    expect(unknownSlashCommandName("/tmp is full")).toBeNull();
    expect(unknownSlashCommandName("/var has no space left")).toBeNull();
    expect(unknownSlashCommandName("/Users is where homes live")).toBeNull();
    expect(unknownSlashCommandName("/foo is full")).toBe("foo");
  });

  it("calls nothing unknown before the server's list is loaded", () => {
    replaceSlashCommands(buildFallbackSlashCommands());
    expect(unknownSlashCommandName("/foo")).toBeNull();
    expect(unknownSlashCommandName("/compact")).toBeNull();
  });
});
