/** True on Apple platforms where the primary modifier is Command. */
export const isMac = () =>
  typeof navigator !== "undefined" && /Mac|iPhone|iPad/.test(navigator.platform);

/** Platform-appropriate copy shortcut label. */
export const copyShortcut = () => (isMac() ? "Command+C" : "Ctrl+C");
