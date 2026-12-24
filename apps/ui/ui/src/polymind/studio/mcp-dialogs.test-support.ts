// POLYMIND: the real Tools panel of Studio and the real plugin page, mounted for a test (loaded through
// pages/chat/browser-modules.test-support.ts). The server is a table of answers: nothing is sent or started.
import { createComponent, flush } from "solid-js";
import { i18n } from "../../i18n/index.ts";
import { ApplicationProvider } from "../../lib/reactive/context.ts";
import { mountSolid } from "../../test-helpers/mount-solid.ts";
import { SkillPacksPage } from "../skills/packs-page.tsx";
import { METHOD } from "../skills/store.ts";
import { McpPanel } from "./mcp-panel.tsx";

export type Answers = Record<string, unknown>;
export type Sent = { method: string; params: Record<string, unknown> };

export async function settle() {
  for (let i = 0; i < 3; i++) {
    flush();
    await new Promise((resolve) => setTimeout(resolve, 0));
  }
  flush();
}

/** What is on the page: also the dialogs, which are mounted outside the panel. */
function controls(unmount: () => void, sent: Sent[]) {
  const all = <T extends HTMLElement>(selector: string) => [...document.body.querySelectorAll<T>(selector)];
  return {
    sent,
    unmount,
    all,
    text: () => document.body.textContent ?? "",
    button: (name: string) => all<HTMLButtonElement>("button").find((b) => b.textContent?.trim() === name),
    async click(name: string) {
      const button = all<HTMLButtonElement>("button").findLast((b) => b.textContent?.trim() === name);
      if (!button) {
        throw new Error(`no button "${name}" in: ${document.body.textContent}`);
      }
      button.click();
      await settle();
    },
    async type(selector: string, value: string) {
      const field = all<HTMLInputElement>(selector).at(-1)!;
      field.value = value;
      field.dispatchEvent(new Event("input", { bubbles: true }));
      await settle();
    },
    async tick(index: number, checked: boolean) {
      const box = all<HTMLInputElement>('input[type="checkbox"]')[index]!;
      box.checked = checked;
      box.dispatchEvent(new Event("change", { bubbles: true }));
      await settle();
    },
  };
}

function answering(answers: Answers) {
  const sent: Sent[] = [];
  const call = async (method: string, params: Record<string, unknown> = {}) => {
    sent.push({ method, params });
    if (!(method in answers)) {
      throw new Error(`unexpected call: ${method}`);
    }
    return answers[method];
  };
  return { sent, call };
}

export async function openToolsPanel(locale: string, answers: Answers) {
  await i18n.setLocale(locale as never);
  const { sent, call } = answering({
    "polymind.mcp.list": { servers: [] },
    "polymind.mcp.catalog": { entries: [], categories: [] },
    ...answers,
  });
  const gateway = { call, onEvent: () => undefined, connected: () => true, revision: () => 0 };
  const view = mountSolid(() => createComponent(McpPanel, { gateway: gateway as never }));
  await settle();
  return controls(view.unmount, sent);
}

export async function openPluginPage(locale: string, answers: Answers) {
  await i18n.setLocale(locale as never);
  const { sent, call } = answering({
    [METHOD.catalog]: { collections: [] },
    ...answers,
  });
  const app = {
    gateway: {
      snapshot: {
        phase: "connected",
        client: { request: call },
        hello: { features: { methods: Object.values(METHOD) } },
      },
      subscribe: () => () => undefined,
      subscribeEvents: () => () => undefined,
    },
  };
  const view = mountSolid(() =>
    createComponent(ApplicationProvider, {
      value: app as never,
      get children() {
        return createComponent(SkillPacksPage, {});
      },
    }),
  );
  await settle();
  return controls(view.unmount, sent);
}
