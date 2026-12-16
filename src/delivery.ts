// Where the backend put a finished dictation (DictationDelivery in lib.rs).
export type DictationDelivery = "inserted" | "copied" | "insertFailed" | "notCopied";

export interface DictationOutcome {
  transcript: string;
  delivery: DictationDelivery;
  // The chosen tailnet host did not answer, or failed, so this computer's
  // server transcribed the recording instead.
  fellBack: boolean;
  // Polish was asked for, and the polish model failed or ran out of time, so
  // the text went in without it.
  polishFailed: boolean;
}

// What the pill says when a dictation did not reach the cursor, when it
// reached it without the polish that the person asked for, or when this
// computer transcribed it because the chosen server did not; null when the
// plain Pasted or Copied flash is right. Where the text is matters most, so a
// failed insertion is the notice whatever else happened. A failed polish
// comes next, because it explains the text that the person is looking at,
// while where it was transcribed does not change it. The text is never lost:
// it is on the clipboard, or (when the clipboard failed) in History and Notes.
export function deliveryNotice(
  delivery: DictationDelivery | null | undefined,
  pasteKeys: string,
  fellBack = false,
  polishFailed = false,
): string | null {
  if (delivery === "insertFailed") return `Copied — press ${pasteKeys} to paste`;
  if (delivery === "notCopied") return "Not copied — saved in History";
  if (polishFailed && delivery === "inserted") return "Pasted — polish failed";
  if (polishFailed && delivery === "copied") return "Copied — polish failed";
  if (fellBack && (delivery === "inserted" || delivery === "copied")) return "Transcribed on this computer";
  return null;
}
