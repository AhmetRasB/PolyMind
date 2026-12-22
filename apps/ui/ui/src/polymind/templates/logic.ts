// POLYMIND: pure helpers of the Templates page.
export type Template = {
  id: string;
  name: string;
  description: string;
  prompt: string;
  model: string;
  mode: "act" | "plan";
  projectId: string | null;
  projectName?: string | null;
  projectMissing?: boolean;
  createdAt: number;
  updatedAt: number;
  lastUsedAt?: number;
  useCount?: number;
};

export type TemplateDraft = Pick<Template, "name" | "description" | "prompt" | "model" | "mode"> & { projectId: string };

/**
 * A prompt that ends with a colon ("Summarize the text I paste below:") waits for the user's own text: the chat
 * opens with it in the message box instead of sending it at once.
 */
export function expectsInput(prompt: string): boolean {
  return /[:：]$/.test(prompt.trim());
}

/** Parameters of `sessions.create` that start a chat from a template (plan mode = the read-only permission mode). */
export function startParams(t: Pick<Template, "name" | "prompt" | "model" | "mode" | "projectId" | "projectMissing">): Record<string, unknown> {
  return {
    label: t.name,
    ...(expectsInput(t.prompt) ? {} : { message: t.prompt }),
    ...(t.model && t.model !== "auto" ? { model: t.model } : {}),
    ...(t.mode === "plan" ? { permissionMode: "read-only" } : {}),
    ...(t.projectId && !t.projectMissing ? { projectId: t.projectId } : {}),
  };
}

export function emptyDraft(): TemplateDraft {
  return { name: "", description: "", prompt: "", model: "", mode: "act", projectId: "" };
}

export function draftOf(t: Template): TemplateDraft {
  return { name: t.name, description: t.description, prompt: t.prompt, model: t.model, mode: t.mode, projectId: t.projectMissing ? "" : (t.projectId ?? "") };
}

/** First problem with a draft (a key of the strings table), or null when it can be saved. */
export function draftProblem(d: TemplateDraft): "needName" | "needPrompt" | null {
  if (!d.name.trim()) {
    return "needName";
  }
  return d.prompt.trim() ? null : "needPrompt";
}

/** One problem of `polymind.templates.import`, as a code and the 1-based position in the file. */
export type ImportProblem = { index: number; code: string; limit?: number };

type ProblemKey = "probLimit" | "probName" | "probPrompt" | "probModel" | "probInvalid";

/** The strings-table key that words an import problem code (unknown codes read as "not a valid template"). */
export function problemKey(code: string): ProblemKey {
  switch (code) {
    case "limit":
      return "probLimit";
    case "name_required":
      return "probName";
    case "prompt_required":
      return "probPrompt";
    case "bad_model":
      return "probModel";
    default:
      return "probInvalid";
  }
}

/** The gateway's detail code of a failed call (`error.details.code`), when there is one. */
export function errorCode(e: unknown): string | null {
  const code = (e as { details?: { code?: unknown } } | null)?.details?.code;
  return typeof code === "string" ? code : null;
}

type ErrorKey = "errNotJson" | "errNotExport" | "errNoTemplates" | "needName" | "needPrompt" | "errBadModel" | "errNotFound";

/** The strings-table key for a gateway error code of the templates methods, or null to show the gateway's text. */
export function errorKey(code: string | null): ErrorKey | null {
  switch (code) {
    case "not_json":
      return "errNotJson";
    case "not_export":
      return "errNotExport";
    case "no_templates":
      return "errNoTemplates";
    case "name_required":
      return "needName";
    case "prompt_required":
      return "needPrompt";
    case "bad_model":
      return "errBadModel";
    case "not_found":
      return "errNotFound";
    default:
      return null;
  }
}

/** Local file download of some JSON text. */
export function downloadJson(fileName: string, value: unknown): void {
  const blob = new Blob([JSON.stringify(value, null, 2)], { type: "application/json" });
  const url = URL.createObjectURL(blob);
  const a = document.createElement("a");
  a.href = url;
  a.download = fileName;
  document.body.appendChild(a);
  a.click();
  a.remove();
  setTimeout(() => URL.revokeObjectURL(url), 2000);
}
