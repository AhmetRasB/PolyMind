// POLYMIND: the Secrets route lists the API keys in the keychain by name and status.
import { defineSolidPage } from "../../app-route-types.tsx";

export const page = defineSolidPage("secrets", () =>
  import("../../polymind/secrets/secrets-page.tsx").then((module) => module.SecretsPage),
);
