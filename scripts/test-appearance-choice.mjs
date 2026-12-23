// node scripts/test-appearance-choice.mjs — what picking a theme card and the
// matching switch do (src/appearanceChoice.ts).
import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import ts from "typescript";
const source = await readFile(new URL("../src/appearanceChoice.ts", import.meta.url), "utf8");
const compiled = ts.transpileModule(source, { compilerOptions: { target: ts.ScriptTarget.ES2020, module: ts.ModuleKind.ES2020 } }).outputText;
const { matchComputer, modeOf, pickTheme } = await import(`data:text/javascript;base64,${Buffer.from(compiled).toString("base64")}`);

const matching = { appearance: "system", look: "painted" };
assert.equal(modeOf(matching, true), "dark");
assert.equal(modeOf({ appearance: "light", look: "plain" }, true), "light");

// A card of the mode that is showing changes only the look.
assert.deepEqual(pickTheme(matching, "plain", "dark", true), { appearance: "system", look: "plain" });
// A card of the other mode stops the matching, or it could not show.
assert.deepEqual(pickTheme(matching, "painted", "light", true), { appearance: "light", look: "painted" });
// A fixed mode stays fixed, even when the computer happens to agree.
assert.deepEqual(pickTheme({ appearance: "light", look: "painted" }, "plain", "dark", true), { appearance: "dark", look: "plain" });

// The switch keeps what is on the screen when it goes off.
assert.deepEqual(matchComputer(matching, false, true), { appearance: "dark", look: "painted" });
assert.deepEqual(matchComputer({ appearance: "dark", look: "plain" }, true, false), { appearance: "system", look: "plain" });
console.log("appearance choice: ok");
