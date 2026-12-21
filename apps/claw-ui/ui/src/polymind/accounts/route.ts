// POLYMIND: Accounts & models settings page.
import { defineSolidPage } from "../../app-route-types.tsx";

export const page = defineSolidPage("accounts", () => import("./accounts-page.tsx").then((module) => module.AccountsPage));
