import markSvg from "./assets/brand/bark-mark.svg?raw";

// Bark's dog, drawn inline wherever a page has an empty `.bark-mark`, so that
// each theme can colour it (crystalTokens.css) and the pill can move its chin.
export function drawBarkMarks(root: ParentNode = document): void {
  for (const el of root.querySelectorAll(".bark-mark")) el.innerHTML = markSvg;
}
