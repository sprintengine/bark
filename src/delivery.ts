// Where the backend put a finished dictation (DictationDelivery in lib.rs).
export type DictationDelivery = "inserted" | "copied" | "insertFailed" | "notCopied";

export interface DictationOutcome {
  transcript: string;
  delivery: DictationDelivery;
  // The chosen tailnet host did not answer, or failed, so this computer's
  // server transcribed the recording instead.
  fellBack: boolean;
}

// What the pill says when a dictation did not reach the cursor, or when this
// computer transcribed it because the chosen server did not; null when the
// plain Pasted or Copied flash is right. Where the text is matters more than
// where it was transcribed, so a failed insertion is the notice even when the
// dictation fell back too. The text is never lost: it is on the clipboard,
// or (when the clipboard failed) in History and Notes.
export function deliveryNotice(
  delivery: DictationDelivery | null | undefined,
  pasteKeys: string,
  fellBack = false,
): string | null {
  if (delivery === "insertFailed") return `Copied — press ${pasteKeys} to paste`;
  if (delivery === "notCopied") return "Not copied — saved in History";
  if (fellBack && (delivery === "inserted" || delivery === "copied")) return "Transcribed on this computer";
  return null;
}
