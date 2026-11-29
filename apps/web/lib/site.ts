export const SITE_URL = "https://failcraft.vercel.app";
export const REPO_URL = "https://github.com/failcraft/failcraft";
// P3 sets this to its workspace route (planned `/sim/flashsale/`); the route must accept `#preset=<id>&scenario=<id>`
export const WORKSPACE_PATH: string | null = null;

export const repoFileUrl = (path: string): string => `${REPO_URL}/blob/main/${path}`;

export const NAV_LINKS: { href: string; label: string; external?: boolean }[] = [
  { href: "/scenarios/", label: "Scenarios" },
  { href: "/docs/", label: "Docs" },
  { href: `${REPO_URL}/releases`, label: "Changelog", external: true },
  { href: REPO_URL, label: "GitHub", external: true },
];
