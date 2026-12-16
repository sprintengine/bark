#!/usr/bin/env node
// Checks the cleanup conformance corpus: every case file against case-file.schema.json, the
// rules that a schema cannot express (unique ids, the stage that each file may use, the share
// of cases that must stay unchanged), and the word lists in lexicon.json.
//
// Usage: node shared/cleanup-conformance/validate.mjs
// Needs Node 18 or newer and no packages. Exits with 1 when anything is wrong.

import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const here = path.dirname(fileURLToPath(import.meta.url));
const errors = [];
const fail = (where, message) => errors.push(`${where}: ${message}`);

function readJson(file) {
  try {
    return JSON.parse(fs.readFileSync(file, 'utf8'));
  } catch (error) {
    fail(path.relative(here, file), `cannot be read as JSON (${error.message})`);
    return undefined;
  }
}

// A small JSON Schema validator. It implements only the keywords below, and it reports any
// other keyword in the schema, so the schema cannot quietly rely on something unchecked.
const ANNOTATIONS = new Set(['$schema', '$id', 'title', 'description', '$defs']);
const KEYWORDS = new Set([
  'type', 'properties', 'required', 'additionalProperties', 'items', 'minItems', 'uniqueItems',
  'enum', 'const', 'pattern', 'minLength', '$ref',
]);

function typeOf(value) {
  if (value === null) return 'null';
  if (Array.isArray(value)) return 'array';
  if (Number.isInteger(value)) return 'integer';
  return typeof value;
}

function resolve(root, ref) {
  if (!ref.startsWith('#/')) throw new Error(`only local references are supported, not ${ref}`);
  return ref.slice(2).split('/').reduce((node, key) => node?.[key], root);
}

function validate(value, schema, root, where, report) {
  for (const key of Object.keys(schema)) {
    if (!KEYWORDS.has(key) && !ANNOTATIONS.has(key)) report(where, `the schema uses "${key}", which this validator does not implement`);
  }
  if (schema.$ref) {
    const target = resolve(root, schema.$ref);
    if (!target) return report(where, `the schema reference ${schema.$ref} does not resolve`);
    validate(value, target, root, where, report);
  }
  if (schema.type) {
    const actual = typeOf(value);
    const allowed = Array.isArray(schema.type) ? schema.type : [schema.type];
    const ok = allowed.some((t) => t === actual || (t === 'number' && actual === 'integer'));
    if (!ok) return report(where, `should be ${allowed.join(' or ')}, but is ${actual}`);
  }
  if ('const' in schema && JSON.stringify(value) !== JSON.stringify(schema.const)) {
    report(where, `should be ${JSON.stringify(schema.const)}`);
  }
  if (schema.enum && !schema.enum.some((option) => JSON.stringify(option) === JSON.stringify(value))) {
    report(where, `should be one of ${schema.enum.map((option) => JSON.stringify(option)).join(', ')}, but is ${JSON.stringify(value)}`);
  }
  if (typeof value === 'string') {
    if (schema.minLength !== undefined && [...value].length < schema.minLength) report(where, `should have at least ${schema.minLength} characters`);
    if (schema.pattern && !new RegExp(schema.pattern, 'u').test(value)) report(where, `${JSON.stringify(value)} does not match ${schema.pattern}`);
  }
  if (Array.isArray(value)) {
    if (schema.minItems !== undefined && value.length < schema.minItems) report(where, `should have at least ${schema.minItems} items`);
    if (schema.uniqueItems) {
      const seen = new Set();
      value.forEach((item, i) => {
        const key = JSON.stringify(item);
        if (seen.has(key)) report(`${where}[${i}]`, 'repeats an earlier item');
        seen.add(key);
      });
    }
    if (schema.items) value.forEach((item, i) => validate(item, schema.items, root, `${where}[${i}]`, report));
  }
  if (typeOf(value) === 'object') {
    for (const key of schema.required ?? []) {
      if (!(key in value)) report(where, `is missing "${key}"`);
    }
    for (const [key, item] of Object.entries(value)) {
      if (schema.properties && key in schema.properties) {
        validate(item, schema.properties[key], root, `${where}.${key}`, report);
      } else if (schema.additionalProperties === false) {
        report(where, `has "${key}", which the schema does not allow`);
      } else if (typeof schema.additionalProperties === 'object') {
        validate(item, schema.additionalProperties, root, `${where}.${key}`, report);
      }
    }
  }
}

// What each file may contain, beyond the schema.
const FILES = {
  'spoken-forms': { prefix: 'spoken', stages: ['spoken_forms'] },
  'deletion-safety': { prefix: 'deletion', stages: ['deletions'] },
  dictionary: { prefix: 'dictionary', stages: ['dictionary', 'phonetic_key'] },
};
const MIN_UNCHANGED_SHARE = 1 / 3;

const schema = readJson(path.join(here, 'case-file.schema.json'));
const casesDir = path.join(here, 'cases');
const caseFiles = fs.readdirSync(casesDir).filter((name) => name.endsWith('.json')).sort();
const ids = new Map();
const summary = [];

for (const name of Object.keys(FILES)) {
  if (!caseFiles.includes(`${name}.json`)) fail(`cases/${name}.json`, 'is missing');
}

for (const name of caseFiles) {
  const where = `cases/${name}`;
  const file = readJson(path.join(casesDir, name));
  if (!file || !schema) continue;
  validate(file, schema, schema, where, fail);
  const feature = name.replace(/\.json$/, '');
  const rules = FILES[feature];
  if (!rules) {
    fail(where, `is not one of the feature files (${Object.keys(FILES).join(', ')})`);
    continue;
  }
  if (file.feature !== feature) fail(where, `says "feature": ${JSON.stringify(file.feature)}, but its name says ${JSON.stringify(feature)}`);
  const cases = Array.isArray(file.cases) ? file.cases : [];
  let unchanged = 0;
  cases.forEach((c, i) => {
    const at = `${where} case ${i} (${c?.id ?? 'no id'})`;
    if (typeof c !== 'object' || c === null) return;
    if (typeof c.id === 'string') {
      if (!c.id.startsWith(`${rules.prefix}.`)) fail(at, `the id should start with "${rules.prefix}."`);
      if (ids.has(c.id)) fail(at, `the id is also used in ${ids.get(c.id)}`);
      ids.set(c.id, where);
    }
    if (typeof c.stage === 'string' && !rules.stages.includes(c.stage)) fail(at, `stage "${c.stage}" does not belong in this file`);
    for (const field of ['input', 'expected']) {
      const text = c[field];
      if (typeof text !== 'string') continue;
      if (text !== text.normalize('NFC')) fail(at, `the ${field} is not in Unicode normal form C`);
      if (c.stage !== 'phonetic_key' && text !== text.trim()) fail(at, `the ${field} has leading or trailing white space`);
      if (/\r|\t/.test(text)) fail(at, `the ${field} has a carriage return or a tab`);
    }
    if (typeof c.why === 'string' && !/[.?!]$/.test(c.why)) fail(at, 'the why should be a sentence that ends with a full stop');
    if (c.input === c.expected) unchanged += 1;
    const terms = (c.options?.dictionary ?? []).map((entry) => entry.term);
    if (new Set(terms).size !== terms.length) fail(at, 'the dictionary lists a term twice');
  });
  const share = cases.length ? unchanged / cases.length : 0;
  if (share < MIN_UNCHANGED_SHARE) fail(where, `only ${unchanged} of ${cases.length} cases leave the input unchanged; at least a third must`);
  summary.push(`${name}: ${cases.length} cases, ${unchanged} unchanged (${Math.round(share * 100)}%)`);
}

// The word lists: lowercase, straight apostrophes, no repeats.
const lexicon = readJson(path.join(here, 'lexicon.json'));
const MAPS_WITH_CASED_VALUES = new Set(['abbreviated_units', 'currency_words', 'minor_currency_words', 'casing_cues', 'diacritic_folding']);
if (lexicon) {
  const lists = lexicon.lists ?? {};
  if (typeof lists !== 'object' || Array.isArray(lists)) fail('lexicon.json', '"lists" should be an object');
  for (const [name, list] of Object.entries(lists)) {
    const where = `lexicon.json ${name}`;
    const words = Array.isArray(list)
      ? list.map((item) => (Array.isArray(item) ? item.join(' ') : item))
      : typeof list === 'object' && list !== null
        ? Object.keys(list)
        : null;
    if (!words) {
      fail(where, 'should be a list or a map');
      continue;
    }
    const seen = new Set();
    for (const word of words) {
      if (typeof word !== 'string' || !word) fail(where, `has an empty or non-text entry`);
      else {
        if (word !== word.toLowerCase()) fail(where, `"${word}" should be lowercase`);
        if (/[’‘]/.test(word)) fail(where, `"${word}" should use a straight apostrophe`);
        if (seen.has(word)) fail(where, `"${word}" appears twice`);
        seen.add(word);
      }
    }
    if (!Array.isArray(list) && !MAPS_WITH_CASED_VALUES.has(name)) fail(where, 'is a map that validate.mjs does not know about');
  }
}

for (const line of summary) console.log(line);
if (errors.length) {
  console.error(`\n${errors.length} problem${errors.length === 1 ? '' : 's'}:`);
  for (const error of errors) console.error(`  ${error}`);
  process.exit(1);
}
console.log(`All ${ids.size} cases and the word lists are valid.`);
