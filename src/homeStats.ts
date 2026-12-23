import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import * as history from "./historyStore";

// Home's week in three numbers, as on the Mac: words this week, time saved
// (which opens the speed test) and average pace. Before the first dictation, the setup card takes their
// place.

interface UsageStatsSummary {
  hasData: boolean;
  totalWords: number;
  totalDictations: number;
  totalRecordingSeconds: number;
  timeSavedSeconds: number;
  typingWpm: number;
  speakingWpm: number;
  thisWeekWords: number;
}

const TYPING_WPM = 40;
const byId = (id: string) => document.getElementById(id)!;

/** "3h 32m", "14m". */
export function hoursMinutes(seconds: number): string {
  const minutes = Math.floor(Math.max(0, seconds) / 60);
  return minutes >= 60 ? `${Math.floor(minutes / 60)}h ${minutes % 60}m` : `${minutes}m`;
}

function render(summary: UsageStatsSummary | null): void {
  const has = Boolean(summary?.hasData && summary.totalDictations > 0);
  byId("homeEmpty").hidden = has;
  byId("homeStats").hidden = !has;
  if (!summary || !has) return;

  const words = summary.thisWeekWords;
  byId("statThisWeek").textContent = words.toLocaleString();

  const typing = summary.typingWpm > 0 ? summary.typingWpm : TYPING_WPM;
  const speaking = summary.speakingWpm;
  const saved = speaking > 0 ? (words / typing - words / speaking) * 60 : 0;
  byId("statTimeSaved").textContent = hoursMinutes(saved);
  byId("timeSaved").title = typing === TYPING_WPM
    ? "Compared with a typical typing pace of 40 words a minute. Take the speed test to use your own."
    : `Compared with your typing speed of ${Math.round(typing)} words a minute. Take the speed test again.`;

  byId("statWpm").textContent = speaking > 0 ? String(Math.round(speaking)) : "–";
}

async function refresh(): Promise<void> {
  try {
    render(await invoke<UsageStatsSummary>("get_usage_stats"));
  } catch {
    render(null);
  }
}

void listen("transcript-history-updated", () => void refresh()).catch(() => {});
void listen("usage-stats-updated", () => void refresh()).catch(() => {});
history.subscribe(() => void refresh());
document.addEventListener("home-screen-changed", (event) => {
  if ((event as CustomEvent<{ screen: string }>).detail?.screen === "home") void refresh();
});
void refresh();
