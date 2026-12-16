// Where the backend put a finished dictation (DictationDelivery in lib.rs).
export type DictationDelivery = "inserted" | "copied" | "insertFailed" | "notCopied";

export interface DictationOutcome {
  transcript: string;
  delivery: DictationDelivery;
  // The polish pass failed or timed out, so the text went in unpolished.
  polishFailed?: boolean;
}

// What the pill says when a dictation did not reach the cursor, or reached it
// without the polish that the user expected; null when the plain Pasted or
// Copied flash is right. Where the text is matters more than the polish, so a
// failed insertion is the notice even when the polish failed too. The text is
// never lost: it is on the clipboard, or (when the clipboard failed) in
// History and Notes.
export function deliveryNotice(
  delivery: DictationDelivery | null | undefined,
  pasteKeys: string,
  polishFailed = false,
): string | null {
  if (delivery === "insertFailed") return `Copied — press ${pasteKeys} to paste`;
  if (delivery === "notCopied") return "Not copied — saved in History";
  if (polishFailed && delivery === "inserted") return "Pasted — polish failed";
  if (polishFailed && delivery === "copied") return "Copied — polish failed";
  return null;
}
