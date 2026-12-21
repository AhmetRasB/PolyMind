// Run: cd apps/ui/ui && npx --yes vitest@latest run --config src/remote/vitest.config.mjs
export default {
  root: new URL("../../", import.meta.url).pathname,
  test: {
    include: ["src/remote/**/*.test.ts"],
    environment: "node",
    testTimeout: 20000,
  },
};
