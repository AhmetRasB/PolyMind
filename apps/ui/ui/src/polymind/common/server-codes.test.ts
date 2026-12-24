import { describe, expect, it, vi } from "vitest";

const locale = vi.hoisted(() => ({ value: "en" }));
vi.mock("../../lib/reactive/i18n.ts", () => ({ getLocale: () => locale.value }));

import { localizeErrorValue, serverCodeText, serverDetailCode } from "./server-errors.ts";

const coded = (code: string, message = "server text", extra: Record<string, unknown> = {}) =>
  Object.assign(new Error(message), { details: { code, ...extra } });

describe("shared server detail codes (S2-171, S2-172)", () => {
  const codes = [
    "key_exists",
    "provider_exists",
    "key_empty",
    "key_has_spaces",
    "key_too_long",
    "key_invisible_chars",
    "FILE_NOT_ALLOWED",
    "FILE_TYPE_NOT_OPENABLE",
    "private_network_url",
    "provider_id_reserved",
    "url_has_password",
    "name_hidden_chars",
    "url_hidden_chars",
    "url_invalid",
    "MCP_UNKNOWN_TOOL",
    "APPROVAL_DECISION_NOT_OFFERED",
    "unknown_model",
    "unknown_provider",
    "key_not_ascii",
    "key_not_used",
    "text_too_long",
    "too_many_models",
    "bad_model_name",
    "too_many_aliases",
    "bad_alias_tags",
    "name_required",
    "name_too_long",
    "name_invisible",
    "DEVICE_LABEL_INVALID",
    "project_not_found",
    "fork_needs_parent",
    "main_session_not_deletable",
    "unknown_command",
    "wrong_type",
    "bad_mode",
    "bad_allowlist",
    "locale_required",
    "collection_exists",
    "collection_name",
    "collection_indexing",
    "unknown_collection",
    "address_masked",
    "key_label_invalid",
    "MCP_VALUE_NEEDED",
    "MCP_REVIEW_STALE",
    "BAD_BRANCH",
    "BAD_PATH",
    "REMOTE_BAD_REQUEST",
    "MODEL_NAME_TAKEN",
    "NOT_AUDIO",
    "TRANSCRIPTION_CANCELLED",
    "installed_copy",
    "server_name_empty",
    "server_name_hidden",
    "server_name_duplicate",
    "server_name_too_long",
    "server_not_saved",
    "server_bad_address",
    "demo_no_start",
    "bad_number",
    "server_not_object",
    "server_no_command_or_url",
    "bad_fallback",
    "invalid_config",
    "YOLO_NOT_ACKNOWLEDGED",
    "folder_no_answer",
  ];

  it.each(codes)("%s has its own English and Turkish text, whatever the server wrote", (code: string) => {
    const en = serverCodeText(coded(code, "irrelevant server text"), "en");
    const tr = serverCodeText(coded(code, "irrelevant server text"), "tr");
    expect(en).toBeTruthy();
    expect(tr).toBeTruthy();
    expect(en).not.toBe(tr);
    expect(en).not.toContain("irrelevant");
    expect(tr).not.toContain("irrelevant");
  });

  it("names the providers the server did not know", () => {
    const e = coded("unknown_provider", "x", { providers: ["grok$&", "nope", 3] });
    expect(serverCodeText(e, "en")).toContain("grok$&, nope.");
    expect(serverCodeText(e, "tr")).toMatch(/tanımıyor: grok\$&, nope\./);
  });

  it("keeps a server text that names the field or limit, but only in the UI language", () => {
    const en = coded("text_too_long", "the preset name is too long (at most 80 characters)");
    expect(serverCodeText(en, "en")).toBe("the preset name is too long (at most 80 characters)");
    expect(serverCodeText(en, "tr")).toMatch(/^Bu metin çok uzun/);
    const tr = coded("bad_model_name", "'a/../b' bir model adı değil");
    expect(serverCodeText(tr, "tr")).toBe("'a/../b' bir model adı değil");
    expect(serverCodeText(tr, "en")).toMatch(/^One of the model names/);
  });

  it("says that a change was saved and its servers switched off, when the server says so", () => {
    const en = "The change was saved, but tool approvals given meanwhile could not be removed, so these servers were switched off: fs. Remove their approvals before you switch them on.";
    expect(serverCodeText(coded("approvals_not_removed", en), "en")).toBe(en);
    expect(serverCodeText(coded("approvals_not_removed", "The tool approvals of this server could not be removed, so it was not changed."), "en")).toContain("nothing was changed");
    const tr = "Değişiklik kaydedildi, ama x: fs.";
    expect(serverCodeText(coded("approvals_not_removed", tr), "tr")).toBe(tr);
  });

  it("names the setting a refused settings save is about", () => {
    const e = coded("invalid_config", "invalid config: ui.theme: unknown setting", { issues: [{ path: "ui.theme", message: "unknown setting" }] });
    expect(serverCodeText(e, "en")).toContain("ui.theme");
    expect(serverCodeText(e, "tr")).toMatch(/ui\.theme değeri geçerli değil/);
  });

  it("says which reason a code with several reasons has", () => {
    const branch = coded("BAD_BRANCH", "'a..b $&' is not a valid branch name. Use letters, digits, '-', '_', '.' and '/', without spaces.");
    expect(serverCodeText(branch, "en")).toBe(branch.message);
    expect(serverCodeText(branch, "tr")).toMatch(/^'a\.\.b \$&' geçerli bir dal adı değil\. Harf/);
    expect(serverCodeText(coded("BAD_BRANCH", "'-f' is not a valid branch name."), "tr")).toBe("'-f' geçerli bir dal adı değil.");
    expect((serverCodeText(coded("BAD_BRANCH", `'${"b".repeat(5000)}' is not a valid branch name.`), "tr") ?? "").length).toBeLessThan(200);
    expect(serverCodeText(coded("BAD_PATH", "The worktree folder must not contain '..'."), "tr")).toContain("'..' olamaz");
    expect(serverCodeText(coded("REMOTE_BAD_REQUEST", "the name must be 1 to 64 printable characters"), "tr")).toMatch(/^Ad 1-64/);
    expect(serverCodeText(coded("REMOTE_BAD_REQUEST", "CODE_INVALID: wrong code"), "en")).toBe("The code is not correct.");
  });

  it("words the key codes the add forms meet", () => {
    expect(serverCodeText(coded("key_exists"), "en")).toMatch(/already exists/);
    expect(serverCodeText(coded("key_exists"), "tr")).toMatch(/zaten var/);
    expect(serverCodeText(coded("provider_exists"), "tr")).toMatch(/sağlayıcı zaten var/);
    expect(serverCodeText(coded("key_too_long"), "en")).toContain("4096");
    expect(serverCodeText(coded("key_invisible_chars"), "tr")).toMatch(/görünmeyen/);
  });

  it("names the refs of unknown_model when the server lists them (settings saves)", () => {
    const e = coded("unknown_model", "model: unknown model a/x, b/y", { refs: ["a/x", "b/y"] });
    expect(serverCodeText(e, "en")).toBe("Polymind does not know these models: a/x, b/y. Pick models from the list.");
    expect(serverCodeText(e, "tr")).toBe("Polymind bu modelleri tanımıyor: a/x, b/y. Listeden model seçin.");
    // without refs (channels) a plain sentence
    expect(serverCodeText(coded("unknown_model"), "en")).toMatch(/^That model is not known/);
    // a huge echoed ref is clipped
    const long = serverCodeText(coded("unknown_model", "", { refs: ["m".repeat(5000)] }), "en") ?? "";
    expect(long.length).toBeLessThan(600);
  });

  it("leaves unknown codes and plain errors to the caller", () => {
    expect(serverCodeText(coded("something_else"), "en")).toBeNull();
    expect(serverCodeText(new Error("plain"), "en")).toBeNull();
    expect(serverCodeText(null, "en")).toBeNull();
    expect(serverDetailCode({ details: { code: 3 } })).toBeNull();
    expect(serverDetailCode(coded("x"))).toBe("x");
  });

  it("localizeErrorValue uses the code first, in the UI language", () => {
    locale.value = "tr";
    expect(localizeErrorValue(coded("FILE_NOT_ALLOWED", "this file cannot be used"))).toMatch(/^Bu dosya kullanılamaz/);
    locale.value = "en";
    expect(localizeErrorValue(coded("FILE_TYPE_NOT_OPENABLE", "Buradan yalnızca"))).toMatch(/^Only documents/);
  });
});
