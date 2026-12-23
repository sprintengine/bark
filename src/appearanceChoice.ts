// What the Appearance settings do, kept apart from the page so that it can be
// tested. The theme is two choices: the painted or the plain look, and light,
// dark or whichever of the two the computer is using.
export type Mode = "light" | "dark";
export type Appearance = "system" | Mode;
export type Look = "painted" | "plain";
export interface Theme { appearance: Appearance; look: Look }

export const isAppearance = (value: unknown): value is Appearance => value === "system" || value === "light" || value === "dark";
export const isLook = (value: unknown): value is Look => value === "painted" || value === "plain";
export const modeOf = (theme: Theme, systemDark: boolean): Mode =>
  theme.appearance === "system" ? (systemDark ? "dark" : "light") : theme.appearance;

/** Picking a card. A theme of the mode that the computer isn't in can only show if matching stops. */
export function pickTheme(now: Theme, look: Look, mode: Mode, systemDark: boolean): Theme {
  const matches = now.appearance === "system" && modeOf(now, systemDark) === mode;
  return { look, appearance: matches ? "system" : mode };
}

/** The matching switch. Turning it off keeps what is on the screen. */
export function matchComputer(now: Theme, on: boolean, systemDark: boolean): Theme {
  return { ...now, appearance: on ? "system" : modeOf(now, systemDark) };
}
