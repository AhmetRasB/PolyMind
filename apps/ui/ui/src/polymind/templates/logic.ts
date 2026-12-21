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

/** Parameters of `sessions.create` that start a chat from a template (plan mode = the read-only permission mode). */
export function startParams(t: Pick<Template, "name" | "prompt" | "model" | "mode" | "projectId" | "projectMissing">): Record<string, unknown> {
  return {
    label: t.name,
    message: t.prompt,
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
