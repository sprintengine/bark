import { emit, listen } from "@tauri-apps/api/event";
import { isAppearance, isLook, matchComputer, modeOf, pickTheme, type Mode, type Theme } from "./appearanceChoice";

// Puts the chosen theme on every window (crystalTokens.css reads the two
// attributes) and drives the theme cards in Settings.
const modeKey = "fairspoken.appearance";
// Read once when the new key is unset; earlier builds used the former name.
const legacyModeKey = "multivoice.appearance";
const lookKey = "fairspoken.look";
const system = window.matchMedia("(prefers-color-scheme: dark)");
const cards = document.querySelectorAll<HTMLButtonElement>("button[data-theme-look]");
const matchSwitch = document.getElementById("appearanceMatch") as HTMLInputElement | null;
const status = document.getElementById("appearanceStatus");
let theme: Theme = { appearance: "system", look: "painted" };

function read(): Theme {
  const mode = localStorage.getItem(modeKey) ?? localStorage.getItem(legacyModeKey);
  const look = localStorage.getItem(lookKey);
  return { appearance: isAppearance(mode) ? mode : "system", look: isLook(look) ? look : "painted" };
}
function apply(): void {
  const mode = modeOf(theme, system.matches);
  document.documentElement.dataset.mode = mode;
  document.documentElement.dataset.look = theme.look;
  for (const card of cards) {
    card.setAttribute("aria-pressed", String(card.dataset.themeLook === theme.look && card.dataset.themeMode === mode));
  }
  if (matchSwitch) matchSwitch.checked = theme.appearance === "system";
}
function choose(next: Theme): void {
  theme = next;
  apply();
  if (status) status.textContent = "";
  try {
    localStorage.setItem(modeKey, theme.appearance);
    localStorage.setItem(lookKey, theme.look);
  } catch {
    if (status) status.textContent = "Appearance changed for this session; this window could not save the preference.";
  }
  if ("__TAURI_INTERNALS__" in window) void emit("appearance-changed", theme).catch(() => {});
}

try { theme = read(); } catch { /* The current window remains usable without local storage. */ }
apply();
system.addEventListener("change", apply);
for (const card of cards) {
  card.addEventListener("click", () => {
    const { themeLook: look, themeMode: mode } = card.dataset;
    if (isLook(look)) choose(pickTheme(theme, look, mode as Mode, system.matches));
  });
}
matchSwitch?.addEventListener("change", () => {
  choose(matchComputer(theme, matchSwitch.checked, system.matches));
});
window.addEventListener("storage", (event) => {
  if (event.key === modeKey || event.key === lookKey) { theme = read(); apply(); }
});
if ("__TAURI_INTERNALS__" in window) {
  void listen<Theme>("appearance-changed", ({ payload }) => {
    if (isAppearance(payload?.appearance) && isLook(payload.look)) { theme = payload; apply(); }
  }).catch(() => {});
}
