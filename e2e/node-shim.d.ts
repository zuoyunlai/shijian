// Minimal ambient declarations for the Node APIs the Playwright spec/config
// uses. The project intentionally ships without @types/node (the app code runs
// in the browser); these two declarations are all the config needs.
declare module "node:fs" {
  export function readFileSync(path: string | URL, encoding: string): string;
}

declare const process: {
  env: Record<string, string | undefined>;
  platform: string;
};
