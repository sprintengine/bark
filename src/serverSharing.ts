import { invoke } from "@tauri-apps/api/core";
import { required } from "./dom";
import { errorMessage } from "./errors";
import { addEvent } from "./events";
import type { ServerStatus, SettingsFormHost } from "./settingsSchema";

// Settings → Bark Server → This computer: the server that the app runs inside
// itself, and whether other apps on this computer may use it. The sharing
// switch is a setting (shareServer), which settings.ts saves; this module
// shows the server's address and token, and sets or clears its pairing
// password.

const shareServer = required<HTMLInputElement>("shareServer");
const details = required<HTMLElement>("localServerDetails");
const urlText = required<HTMLElement>("localServerUrl");
const tokenField = required<HTMLInputElement>("localServerToken");
const tokenCopy = required<HTMLButtonElement>("localServerTokenCopy");
const passwordField = required<HTMLInputElement>("localServerPassword");
const pairingStatus = required<HTMLElement>("localServerPairingStatus");
const pairingSet = required<HTMLButtonElement>("localServerPairingSet");
const pairingOff = required<HTMLButtonElement>("localServerPairingOff");

let form: SettingsFormHost;
let status: ServerStatus | null = null;
let busy = false;

function pairingText(enabled: boolean): string {
  return enabled
    ? "Other apps can pair with this computer by its password."
    : "Set one so that other apps can pair without the token.";
}

function render(): void {
  const sharing = form.current().shareServer;
  details.hidden = !sharing || status === null;
  if (!status) return;
  urlText.textContent = status.url;
  tokenField.value = status.token;
  pairingStatus.textContent = pairingText(status.pairingEnabled);
  pairingOff.hidden = !status.pairingEnabled;
  pairingSet.textContent = status.pairingEnabled ? "Change" : "Set";
}

function setBusy(next: boolean): void {
  busy = next;
  pairingSet.disabled = pairingOff.disabled = next;
}

// The address and the token change when sharing does, so this runs again
// after every save that changed shareServer.
export async function refreshServerStatus(): Promise<void> {
  try {
    status = await invoke<ServerStatus>("get_server_status");
  } catch (error) {
    status = null;
    addEvent("error", errorMessage(error));
  }
  render();
}

// The URL of this computer's server, or null before it is known. Discovery
// finds this server too, and the tailnet list leaves it out.
export function localServerUrl(): string | null {
  return status?.url ?? null;
}

async function setPairingPassword(password: string | null): Promise<void> {
  if (busy) return;
  if (password !== null && !password) { passwordField.focus(); return; }
  setBusy(true);
  try {
    status = await invoke<ServerStatus>("set_server_pairing_password", { password });
    passwordField.value = "";
    render();
    addEvent("info", password === null ? "Pairing with this computer turned off" : "Pairing password for this computer set");
  } catch (error) {
    pairingStatus.textContent = errorMessage(error);
  } finally {
    setBusy(false);
  }
}

async function copyToken(): Promise<void> {
  if (!status) return;
  try {
    await navigator.clipboard.writeText(status.token);
    tokenCopy.textContent = "Copied";
    setTimeout(() => { tokenCopy.textContent = "Copy"; }, 1400);
  } catch (error) {
    addEvent("error", `Could not copy the token: ${errorMessage(error)}`);
  }
}

// Settings were applied to the form, perhaps from another window's save.
export function applyServerSharing(): void {
  shareServer.checked = form.current().shareServer;
  if (status && status.sharing !== form.current().shareServer) void refreshServerStatus();
  else render();
}

export function initServerSharing(formHost: SettingsFormHost): void {
  form = formHost;
  tokenCopy.addEventListener("click", () => void copyToken());
  pairingSet.addEventListener("click", () => void setPairingPassword(passwordField.value));
  pairingOff.addEventListener("click", () => void setPairingPassword(null));
  passwordField.addEventListener("keydown", (event) => {
    if (event.key === "Enter") { event.preventDefault(); void setPairingPassword(passwordField.value); }
  });
  void refreshServerStatus();
}
