// POLYMIND: routes of Memory, Search and Import memory (lazy pages).
import { defineSolidPage } from "../../app-route-types.tsx";

export const memoryPage = defineSolidPage("memory", () => import("./memory-page.tsx").then((module) => module.MemoryPage));
export const searchPage = defineSolidPage("search", () => import("./search-page.tsx").then((module) => module.SearchPage));
export const memoryImportPage = defineSolidPage("memory-import", () => import("./import-page.tsx").then((module) => module.MemoryImportPage));
