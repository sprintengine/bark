# Cleanup conformance corpus

Bark's text cleanup lives once, in `crates/bark-core`. The desktop app and
the Rust transcription host call it directly, and the Mac apps call it through
`crates/bark-core-ffi`. This directory specifies three deterministic cleanup
features, and it holds the cases that the implementation must pass. The
specification does not depend on the language, so any other implementation
would have to pass the same cases, and the same dictation would come out the
same way from either one.

The pattern is the one that `training/polish/fixtures/contract.json` and
`shared/host-conformance` already use: one shared description of the
behaviour, and a test that runs it.

The three features are:

1. **Dictionary matching.** A word or a run of words that the user's
   dictionary says is a term is written as that term.
2. **Deletions with safety rules.** Fillers, stutters, repeats, restarts and
   spoken self-corrections are removed, but never at the cost of a negation, a
   number or a dictionary term that nothing replaces.
3. **Spoken forms.** Numbers, amounts, times, web addresses, email addresses
   and a few code forms are written the way they are read, without ever adding
   a word.

## What is in this directory

| File | What it holds |
| --- | --- |
| `README.md` | This specification. |
| `cases/dictionary.json` | Cases for the `dictionary` and `phonetic_key` stages. |
| `cases/deletion-safety.json` | Cases for the `deletions` stage. |
| `cases/spoken-forms.json` | Cases for the `spoken_forms` stage. |
| `lexicon.json` | Every word list that the rules use. An implementation must use exactly these lists. |
| `case-file.schema.json` | The JSON Schema of a case file. |
| `validate.mjs` | Checks the case files and the word lists. |

Run the checks with Node 18 or newer. The script needs no packages:

```sh
node shared/cleanup-conformance/validate.mjs
```

It checks every case file against the schema. It also checks the things that a
schema cannot say: that every id is unique, that each file uses only its own
stages, that at least a third of the cases in each file leave the input
unchanged, and that every word list is lowercase and has no repeats.

## A case

```json
{
  "id": "deletion.cue-number",
  "stage": "deletions",
  "input": "make it 42, sorry, 24",
  "options": {"language": "en", "format": "plain", "dictionary": []},
  "expected": "make it 24",
  "why": "A number replaced by a number after a cue."
}
```

- `id` is unique across all files. It starts with the file's prefix
  (`spoken.`, `deletion.` or `dictionary.`).
- `stage` names the function that the runner calls.
- `options` are the same for every stage: the dictation language, the format of
  the destination and the user's dictionary.
- `expected` is compared with the stage's output byte for byte.
- `why` says in one sentence which rule the case shows.

A case whose `expected` equals its `input` is a no-change case. Those cases
matter as much as the others, because a wrong change is worse than a missed
one.

## How an implementation runs the corpus

An implementation has one test that reads all three case files, calls the
stage function for each case with its `input` and `options`, and compares the
result with `expected`. A `phonetic_key` case passes only its `input` to the
key function and ignores the options. The test lists every failing case with
its id, input, expected and actual output, and then fails. A second test loads
`lexicon.json` and compares each list with the one compiled into the code.

In bark-core the first test is `crates/bark-core/tests/conformance.rs`, which
reads the case files with `include_str!` and deserializes them with
`serde_json`. The second is the test in `crates/bark-core/src/lexicon.rs`.
Run both with `cargo test -p bark-core`. The Mac apps call the same functions
through `bark-core-ffi`, so they need no runner of their own.

When an implementation does not pass a case yet, the case stays in the corpus
and the test fails. Do not add a way to skip cases: a failing case is the list
of work that is left.

## The stages and their contracts

The three stages run in this order on one dictation:

1. `dictionary`
2. `deletions`
3. `spoken_forms`

The dictionary runs first, so the deletion guard and the spoken-form grammar
see each term written as the user wants it. Deletions run before spoken forms,
so that the deletion rules read number words as they were spoken and the
grammar never formats a word that is about to be deleted.

Other cleanup steps stay where the pipeline has them. Spoken
punctuation commands ("comma", "new line") run before `deletions`, because the
deletion rules read the punctuation that they write. The punctuation tidy,
sentence case, the stray full stop and stray capital rules, the split
contraction ("I d like"), the polish model, the user's corrections and
snippets, and a style's layout are not part of these stages. They run before
or after them, as `pipeline::process` in bark-core orders them.

Every stage is a pure function from text and options to text. It reads no
settings, no clock and no files.

### Options

| Field | Type | Meaning |
| --- | --- | --- |
| `language` | string | The dictation language, such as `en`, `en-GB`, `de` or `auto`. The English rules run only when the value, trimmed and lowercased, starts with `en`. Any other value, including `auto` and an empty string, means not English. |
| `format` | `plain`, `chat`, `email`, `document`, `notes` or `code` | Where the text goes. These are the labels of `polish_input::Format` in bark-core. The dictation styles map onto them: clean is `plain`, casual is `chat`, and email, document, notes and code keep their names. Verbatim never calls the stages. Only `code` changes what the stages do. |
| `dictionary` | list of entries | The user's dictionary. An entry is a `term` and an optional list of `misspellings`. |

The pipeline builds the dictionary from the user's settings. Each vocabulary
term is an entry. Each enabled correction whose target is a term adds its
source as a misspelling of that term, so long as the correction applies to the
speech model that heard the dictation.

### Names in bark-core

| Stage | Function |
| --- | --- |
| options | `transcript_cleanup::StageOptions { language: String, format: polish_input::Format, dictionary: Vec<DictionaryEntry> }` |
| entry | `dictionary_match::DictionaryEntry { term: String, misspellings: Vec<String> }` |
| `dictionary` | `dictionary_match::apply_dictionary(text: &str, options: &StageOptions) -> String` |
| `phonetic_key` | `dictionary_match::phonetic_key(text: &str) -> String` |
| `deletions` | `transcript_cleanup::remove_disfluencies(text: &str, options: &StageOptions) -> String` |
| `spoken_forms` | `spoken_forms::write_spoken_forms(text: &str, options: &StageOptions) -> String` |

The pipeline runs the stages on tokens and records an edit for each change.
These string-in, string-out functions are the entry points that the corpus
test calls. `transcript_cleanup::tidy` keeps its stray full stop and stray
capital rules, and calls the same deletions.

## Words, lines and output

All three stages read text the same way.

- **Lines.** The text is split on `\n`. Each line is handled on its own, and no
  rule reaches across a line break. A line that a stage does not change is
  returned exactly as it was given. A line that it changes is rebuilt by
  joining its words with single spaces.
- **Words.** A line is split on white space. Each piece is a word made of
  leading punctuation, a core and trailing punctuation. Leading punctuation is
  any run of `"` `“` `‘` `(` `[` `{` `«` `'` at the start. Trailing punctuation
  is any run of `.` `,` `;` `:` `!` `?` `"` `”` `’` `)` `]` `}` `»` `…` `-` `—`
  `–` `'` at the end. A lone apostrophe that is the whole word is a core. A
  piece that is only punctuation joins the trailing punctuation of the word
  before it. The cases never contain such a piece.
- **Comparing words.** Words are compared by their core, lowercased, with a
  curly apostrophe read as a straight one.
- **Unicode.** Inputs are in normal form C. Implementations compare and count
  Unicode scalar values, not grapheme clusters, so Rust `char` and Swift
  `unicodeScalars` give the same answers.
- **Sentence end.** A word ends a sentence when the last character of its
  trailing punctuation, ignoring closing quotes and brackets, is `.`, `?`, `!`
  or `…`. A full stop after a word in `abbreviations` ("Dr.") does not end a
  sentence. Neither does a full stop after a word in `cannot_end_sentence`
  ("the."), because a sentence cannot end on such a word, so the recogniser
  only heard a pause.
- **Quotes.** Words inside double quotes are never changed by `deletions` or
  `spoken_forms`. Neither are the words between a spoken "quote" and a later
  "unquote" or "end quote", which the Swift tokenizer already marks. The
  dictionary does apply inside quotes, because a spelling does not change what
  was said.
- **Function words.** The function words are the union of `determiners`,
  `subject_pronouns`, `auxiliaries`, `prepositions`, `conjunctions` and
  `function_word_extras`.
- **Code-like words.** A core is code-like when it contains a digit; when it
  contains one of `. / \ _ @ # : = < > ~ $ % & * + | ^` `` ` `` `[ ] { }`
  after its first character; when a lowercase letter is directly followed by
  an uppercase letter (`fetchUser`, `myVar`, `RocketDeck`); or when it starts with
  `-` or `--` and a letter. All-caps words and words with an inner hyphen or
  apostrophe are not code-like. No stage changes the case of a code-like word
  or the characters inside it.
- **Numbers.** A number token is a cardinal, scale or ordinal word, a
  hyphenated word whose parts are all such words, or a word made of digits and
  inner `.` `,` `:` that may start with `£`, `€` or `$` and may end with one
  of `st` `nd` `rd` `th` `pm` `am` `k` `m` `p` `%` `mg` `ml` `kg` `g` `s`.

## Stage 1: dictionary

The dictionary stage writes a term the way the user spells it, when the words
heard are that term, a listed misspelling of it, or close to it in spelling or
sound. It never changes a word that is not replaced by a term.

### Normalising and comparing

- The **normal form** of a text is its lowercase form, with each letter in
  `diacritic_folding` replaced by its base letter, keeping only letters and
  digits. "Tide-well" and "tide well" both become `tidewell`, "Brindle.js"
  becomes `brindlejs` and "Siobhán" becomes `siobhan`.
- The **distance** between two normal forms is the Levenshtein edit distance
  over Unicode scalar values. The **ratio** is the distance divided by the
  length of the longer of the two. Compare ratios with integers, not floating
  point: "below 0.2" means `distance * 5 < longer`, and "at most 0.4" means
  `distance * 5 <= longer * 2`.
- The **phonetic key** is defined below, under "The phonetic key".

### Candidates

At each word of a line, the stage looks at runs of 1 to 4 words that start
there, or longer runs when an entry's term or a misspelling has more words.
Only the last word of a run may have trailing punctuation, and only the first
may have leading punctuation. A run never crosses a line break. When the last
word's core ends in `'s` or `’s`, that ending is set aside as a possessive and
is put back after the replacement exactly as it was written.

### Matching, in order of strength

1. **Exact.** The run's words, lowercased and joined with single spaces, equal
   a listed misspelling, lowercased. Misspellings are always replaced, whatever
   their length and whatever the language. The run also matches exactly when it
   equals the term itself, ignoring case, and the term's normal form has at
   least 4 characters. A term shorter than that ("AI", "Go", "IT", "brk",
   "C#") is matched only through its misspellings, or when it is already
   written exactly as the term, which changes nothing. "it" never becomes "IT".
2. **Joined.** The run's normal form equals the term's normal form, and that
   normal form has at least 4 characters. "tide well", "Tide-well", "TIDE
   WELL" and "siobhan" all reach "Tidewell" or "Siobhán" this way.
3. **Close.** The term's normal form has at least 4 characters, and:
   - for one word, the term's normal form has at least 8 characters, the ratio
     is below 0.2, and the two phonetic keys are equal;
   - for two to four words, the ratio is below 0.2, or the language is English,
     the phonetic keys are equal and the ratio is at most 0.4.

The joined and close matches have four more conditions. A run of two or more
words may not start or end with a function word, so "in sight" is not
"Insight" and "for sell" is not "Versell". No word of the run may be code-like.
The run may not be a plural of the term: when the term's normal form does not
end in `s`, a run whose normal form is the term's plus `s` or `es` does not
match. And sound alone never joins a single word to a term.

When several runs and terms match at one position, the stage takes the
strongest kind of match, then the lowest ratio, then the longest run, then the
entry that comes first in the dictionary. It writes the term with the first
word's leading punctuation, the possessive and the last word's trailing
punctuation, and carries on after the run. A run that is already written
exactly as a term is kept as it is, and the stage also carries on after it.

### Thresholds and why

- **Four characters** is where a term stops being an everyday word or an
  abbreviation. Shorter terms collide with ordinary words too often ("it" and
  "IT", "go" and "Go").
- **Eight letters for one word.** A single word that is not a term is almost
  always an ordinary word that the recogniser heard correctly. "motion" is one
  letter from a term such as "Mohtion" and has the same phonetic key, and so
  are "prism" and "mango" for "Prismo" and "Mangoh". Only long terms are far enough from every
  ordinary word to be matched to one word inexactly. The vocabulary pack index
  in `src-tauri/src/phonetic_index.rs` uses the same eight-letter limit for
  the same reason.
- **A ratio below 0.2** allows one edit in a word of six to ten letters and
  two in a longer one.
- **The sound path** helps split words that the recogniser spelt as it heard
  them ("quick base" for "Kwikbase", "cloud code" for "Klaud Kode"). Its 0.4
  ceiling keeps everyday phrases out: "open eye" sounds like "Opanai", but it
  is four edits from it in seven letters.
- **Sound is English only**, because the phonetic key encodes English
  spelling. Spelling distance and joins work in every language.

### The phonetic key

The key is a simplified Soundex that codes every letter, including the first,
and has no length limit. Both implementations must produce exactly the keys
that the `phonetic_key` cases list.

1. Lowercase the text, fold the letters in `diacritic_folding`, and keep only
   the letters `a` to `z`. If nothing is left, the key is empty.
2. If the text starts with `kn`, `gn`, `pn`, `wr` or `ps`, drop its first
   letter. Only the first of these rules that applies is used.
3. Remove every `gh` that does not start the text ("night" and "nite" match).
4. Code each letter: `b f p v` are 1, `c g j k q s x z` are 2, `d t` are 3,
   `l` is 4, `m n` are 5, `r` is 6, and the vowels `a e i o u y` are 0. The
   letters `h` and `w` are skipped and code nothing.
5. Collapse each run of equal codes into one code. Because a vowel codes 0, a
   vowel between two equal consonant codes keeps both.
6. If the first code is 0, keep that one 0. Remove every other 0.

"Quorvantis" is `261532`, "cloud" and "Klaud" are both `243`, "ullama" is
`045` and "llama" is `45`.

### Known limits

- A term that is also an everyday word, such as "Harbor" or "Beacon", is
  written with its capital wherever the word is heard, because an exact match
  ignores case for terms of four or more characters. This is what the Swift
  vocabulary casing does today. A user who does not want it can remove the
  term.
- Split words that make an everyday compound are joined: with "Doorbell" in the
  dictionary, "the door bell" becomes "the Doorbell".
- The dictionary runs before spoken forms, so "brindle dot js" is not matched
  to "Brindle.js". A misspelling entry covers it.

## Stage 2: deletions

The deletion stage removes what speech leaves in a transcript: fillers,
stutters, repeated phrases, restarts and spoken self-corrections. It never
adds a word, and it never rewrites a word. The only changes besides removing
words are the seam repairs below, the unit that a number correction carries
over, and a hyphenated stutter that becomes one word.

### Order

The rules run in this order, each over the whole text:

1. hard fillers;
2. stutters and repeated phrases;
3. cue corrections and clause takebacks;
4. partial restarts;
5. soft fillers.

Every deletion that a rule proposes is checked by the sentence rule and the
guard before it is applied, and later rules see the text that earlier rules
left. After all five rules, any line that would have no letter or digit left
is restored exactly as it was.

### Language

For English, all the rules below run. For any other language, only these run:
the fillers in `fillers_universal`, the backchannels, and exact repeats of three
or more words. Single-word stutters, two-word repeats, cues, restarts, soft
fillers and the comma rule all depend on English word lists. "um" is a word in
German and Portuguese, and "er" is a German pronoun.

### 1. Hard fillers

A word is a hard filler when its core, lowercased, is in `fillers_universal`,
or the language is English and it is in `fillers_english`. It is removed unless
it is quoted, has leading punctuation, or is written in capitals with at least
two letters, which makes it an acronym ("HMM").

A backchannel (`backchannels`, or one of `backchannel_pairs` as two words) is
removed only when it is a sentence of its own: the word before it ends a
sentence or there is no word before it on the line, and the backchannel itself
ends a sentence. A trailing "Mm-hmm." goes. "Uh-huh, that's right." stays,
because there it means yes.

### 2. Stutters and repeated phrases

These rules run for English only, except the repeat of three or more words.

- **Hyphenated stutter.** A core made of two or more equal parts joined by
  hyphens, where the part is in `stutter_words`, becomes the last part:
  "I-I-I" becomes "I". "bye-bye" is not a stutter.
- **Cut-off start.** A word of one to four letters with no leading punctuation
  and a trailing `-`, followed by a longer word that starts with the same
  letters, is removed: "th- the" becomes "the".
- **Word runs.** A run of the same word from `stutter_words` keeps only its
  last copy. Copies may be separated only by a comma. A run stops at a line
  break or a quoted word. When a comma separates two copies and the clause
  that ends at the first copy opens with a word in `subordinators`, the copies
  stay ("If you need it, it is in the drawer"). Negations and numbers are not
  in the list and are never stutters: "no, no, no", "not not", "five five five"
  and "42 42" stay.
- **Repeated phrases.** Two adjacent copies of the same 2 to 12 words lose the
  first copy. For other languages the phrase needs at least 3 words. The
  longest repeat is taken first, scanning from the start of the line. The
  phrase stays when any of these is true:
  - a word inside either copy, other than the last word of the first copy, has
    punctuation, or a copy spans a line break;
  - the last word of the first copy ends a sentence, or has `?` or `!`;
  - the last word of the second copy ends a sentence, or no word follows the
    second copy on its line;
  - the phrase is in `emphatic_phrases`;
  - every word of the second copy is capitalised, so it is a name ("New York,
    New York"), not counting "I" and its contractions;
  - every word of the first copy is a number;
  - the phrase has two words, the first copy ends with punctuation and its last
    word is not a function word ("Fine thanks, fine thanks");
  - the word before the first copy is in `subordinators` and the first copy
    ends with punctuation ("If you can, you can come").

### 3. Cue corrections and clause takebacks

These rules run for English only.

A **cue** is one of `cues`, matched word by word, longest first in the order of
the list. Inside a cue only a comma may follow a word. A cue whose last word
ends a sentence is an apology, not a cue ("I can't do Monday, sorry."), except
for the clause cues. A bare "no" is not a cue, because it is usually an answer.

After a cue comes the **repair**. Skip punctuation-only words, then up to two
words from `repair_prefixes` that have no punctuation, then one of:

- **day:** a word in `weekdays` or `relative_days`;
- **month:** a word in `months` that starts with a capital;
- **number:** a run of number tokens with no punctuation between them,
  optionally followed by a counted word. An "and" with no punctuation joins
  the run when it sits between a scale word and a cardinal ("one hundred and
  six"), as in the number grammar of the spoken forms;
- **name:** one to three name words;
- **term:** an occurrence of a dictionary term, written exactly as the term.

A **counted word** is a word in `counted_units` (ignoring trailing full
stops), or a lowercase word made only of letters that is not a function word,
not in `follows_repair`, not a weekday or relative day, and not a number. A
**name word** starts with a capital, has at least two letters ("O" is allowed),
contains only letters, apostrophes and hyphens, does not end in `'s`, and is
not in `not_names`, `weekdays`, `months` or `relative_days`.

The repair must stand alone. Its last word has punctuation, or ends the line,
or the next word is in `follows_repair`. When a number repair could take a
counted word or not, both readings are tried, with the counted word first.

The **reparandum** is the words just before the cue, of the same class as the
repair. Its last word may not have `?` or `!`, so an answered question is not
a correction. For a day or a month it is one word. For a number it is a run of
number tokens, read the same way as the repair's, optionally followed by a
counted word. When the repair has a
counted word, the reparandum must have the same one, in the singular or the
plural, or both must be time markers (`am`, `pm`, `a.m`, `p.m`, `o'clock`).
"2 kids, sorry, 3 dogs" is not a correction. For a name it is one to three
name words that do not start the sentence. For a term it is a term occurrence.
When the repair has prefixes, the same words just before the reparandum are
part of it too ("on Tuesday, sorry, on Wednesday").

The stage removes everything from the start of the reparandum to the start of
the repair: the reparandum, the cue and the punctuation between them. When the
repair is a bare number and the reparandum had a counted word, that word moves
after the repair and takes the repair's trailing punctuation: "50 euros, sorry,
60." becomes "60 euros.".

A **clause takeback** uses one of `clause_cues` ("scratch that", "let me
rephrase") with no typed repair after it. It applies only when the cue is set
off on both sides. Before it, the cue starts a sentence or the word before it
has punctuation. After it, the cue ends the line or its last word has
punctuation. "The button says scratch that" keeps every word. When the cue is
inside a sentence, it takes back that sentence up to and including the cue.
When it starts a sentence, it takes back the sentence before it and the cue.
It never takes back a quoted word, and it needs at least one word before the
cue.

### 4. Partial restarts

This rule runs for English only. A clause that the speaker abandoned and
restarted with the same opening words is removed: "where you could, where you
can find it" becomes "where you can find it".

Take a word K that does not end a sentence and that ends with a comma, a
semicolon or a cut-off mark (`…`, `...`, `-`, `—`, `–`). When the mark is only
a comma or a semicolon, K must also be a clearly unfinished ending: a word in
`determiners`, `subject_pronouns`, `auxiliaries`, `prepositions` or
`conjunctions`, but not in `incomplete_end_exclusions`. The restart begins at
the next word R, which must be on the same line, with at least two more words
after it. Look back from the word before K, no further than the start of the
sentence or twelve words, for a word P where P and the word after it equal R
and the word after R. Then:

- at least two words from P must equal the words from R;
- one to three words of the abandoned clause must come after the matching
  words;
- no word from P to the word before K may have punctuation;
- nothing from P to the end of the matching words after R is quoted;
- the word before P is not in `subordinators`.

The words from P to K are removed.

### 5. Soft fillers

These run for English only. A word is **set off before** when it starts a
sentence, or the word before it ends with a comma or a semicolon.

- **"you know"** is removed when "you" has no punctuation and either "know"
  ends with a comma, a word follows in the same sentence, and the word before
  "you" is not in `you_know_verb_cues`; or "know" ends the sentence and the
  word before "you" ends with a comma. "Do you know, I think it works" and "It
  was, you know the one" stay.
- **"I mean"** is removed when it is set off before, and "mean" ends with a
  comma and a word follows in the same sentence, or "mean" ends the sentence
  and the word before "I" ends with a comma. "I mean it" stays.
- **"like"** is removed when it is set off before, ends with a comma, and the
  next word is in `like_followers` and not quoted. "It was, like, really good"
  loses it. "She was like, no way" keeps it as a quote marker, "I like it"
  keeps the verb, and "It was, like, 40 people" keeps it because there it means
  "about".

### The sentence rule

A deletion never removes words on both sides of a sentence end. Because a
full stop after a word in `cannot_end_sentence` is not a sentence end, an exact
repeat across such a full stop is still one sentence: "We need to talk about
the. We need to talk about the budget." becomes "We need to talk about the
budget.". There are two exceptions, both explicit:

- a cue correction whose cue opens the sentence right after the reparandum's
  sentence end: "See you on Tuesday. Sorry, Wednesday." becomes "See you on
  Wednesday.";
- a clause takeback, which takes back the sentence before it by design.

### The guard

Before a deletion is applied, the stage checks what it would remove. The
**protected items** in the removed words are:

- **negations:** a word in `negations`, or a word ending in `n't` or `n’t`;
- **numbers:** number tokens, as defined above;
- **dictionary terms:** every word of an occurrence of a term or a misspelling,
  matched as whole words and ignoring case.

The words of the cue itself are not counted, so "no wait" may go.

For each kind of protected item that the deletion would remove, the **repair
window** must hold an item of the same kind: a number for a number, a
negation for a negation, a whole term occurrence for a term. If any kind has
no such item, the deletion is dropped and the words stay. The repair window
is:

- for a cue correction, the repair, including its prefixes;
- for a repeated phrase or a partial restart, the words after the removed
  ones, as many as were removed, stopping at a sentence end or the end of the
  line;
- for a filler or a stutter, nothing, so a filler or stutter that holds a
  protected item is never removed ("With With", when it is a dictionary term).

Clause takebacks are not checked by the guard, because the speaker named the
deletion. They are still bound by the line rule.

Examples: "make it 42, sorry, 24" becomes "make it 24", because a number
replaces a number. "make it 42, not 24" stays, because "not" is not a cue.
"We should not be, we should be there" stays, because the restart would delete
"not" and nothing in its window is a negation. "It's not, it's working" stays
for the same reason: removing "It's not," would flip what was said.

### Repairs at the seam

When words are removed, the words on each side are repaired like this, in
order:

1. **A sentence end moves back.** If the last removed word ends a sentence and
   the word before the removed words is on the same line and does not end a
   sentence, that word loses any trailing `,` `;` `:` or dash and takes the
   sentence-ending mark (`...` stays three full stops). With no word before,
   the mark is dropped.
2. **A capital moves forward.** If the removed words started a sentence and
   the first of them started with a capital, the word after them gets a capital
   first letter. A code-like word, a quoted word and a dictionary term written
   in lowercase keep their case.
3. **A stray capital goes.** If the removed words did not start a sentence, and
   the word after them starts with a capital, is a function word, is not "I"
   or one of its contractions, is not all capitals and is not quoted, its first
   letter is lowered: "for a For a time" becomes "for a time".
4. **One comma goes with a filler.** For English, when a filler was set off by
   commas on both sides (the word before it and its own last word both end
   with a comma or a semicolon), the word before it loses its comma, unless:
   the word after the filler is in `comma_keeping_conjunctions`, or is "so"
   followed by a subject pronoun or a determiner; the word before is
   capitalised, does not start the sentence and is not an "I" form, so it is a
   name ("Hi Aoife,"); the word before starts the sentence and is in
   `interjections` ("Yes,"); or the clause that ends at the word before opens
   with a word in `subordinators` ("If you can,"). "I think, um, we should go"
   becomes "I think we should go". For other languages, the filler's own
   punctuation goes with it and the comma before it stays.

## Stage 3: spoken forms

The spoken-forms stage writes numbers, amounts, times, addresses and a few
code forms the way they are read. It removes the words that it replaces with
symbols, and it never adds a word. It runs only for English. Its first rule is
that **a span that is not clearly recognised stays as spoken**.

It never changes a quoted word, a code-like word or a word that is part of a
dictionary term occurrence (whole words, ignoring case). It never turns digits
into words.

The code forms run first, in the order below, and the number grammar runs
after them.

### Web addresses and file names

"example dot com" becomes `example.com` and "package dot json" becomes
`package.json`. The stage works from the right of the line to the left, so
chains join: "api dot example dot com" becomes `api.example.com`. A "dot" that
has no punctuation joins the word before it and the word after it when:

- the word before has no trailing punctuation, is not quoted and is not a
  function word ("in dot net" and "the dot com bubble" stay);
- the word after has no leading punctuation and is a word in
  `top_level_domains` (a web address), a word in `file_extensions` (a file
  name), or an address of the same kind that the rule has just made.

A word made only of letters joins a web address even when it is code-like
because of a capital inside it: "GitHub dot com" becomes `github.com`. This
holds only when a bare "dot" and a word in `top_level_domains` follow it.
Everywhere else such a word stays code, so "the GitHub dot product idea" and
"fetchUser dot json" stay as spoken.

A web address is lower-cased. A file name keeps the speaker's case
(`README.md`). The trailing punctuation of the last word is kept.

### Email addresses

"dev at example dot com" becomes `dev@example.com`. An "at" with no
punctuation joins the word before it and a web address after it that the dot
rule made, when the word before is not a function word and is not in
`not_email_names` ("Have a look at example dot com" stays an address). When
the words before the name are a word and a bare "dot" ("first dot last"), they
join the local part too. The whole address is lower-cased.

### Slashes

A bare "slash" joins the word before it and the word after it only when one of
them is an address or a file name that the stage made, or a path that it
joined onto one: "docs slash readme dot md" becomes `docs/readme.md`. People
say "slash" as a word far more often than they dictate a path, so "slash
command" and "and slash or" stay.

### Flags

"dash dash dry run" becomes `--dry-run`, in every format. Two bare "dash"
words are followed by one to three flag words. A flag word is not a function
word, except that "no" may be the first one (`--no-verify`). It is not a number
word and has no digit. The flag ends after a word with trailing punctuation,
which the flag keeps. The flag words are lower-cased and joined with hyphens.
"dash dash" with no flag word after it stays.

In the `code` format only, a bare "dash" followed by a single letter becomes a
short flag: "ls dash l" becomes `ls -l`. In prose a single "dash" stays a word
("a dash of salt").

### Underscores

"user underscore id" becomes `user_id`. A bare "underscore" joins the word
before it and the word after it when neither is a function word, the word
before has no trailing punctuation and the word after has no leading
punctuation. Joins chain: "max underscore retry underscore count" becomes
`max_retry_count`.

### Casing cues

In the `code` format only, a cue from `casing_cues` ("camel case", "pascal
case", "snake case", "kebab case") is followed by two to four words. They stop
before a function word, a number word or a word with a digit, and after a word
with trailing punctuation. The cue is removed and the words become one
identifier: `userName`, `UserProfile`, `max_retries` or `dry-run`. With fewer
than two words the cue and the words stay as spoken. Outside the `code` format
the cues are ordinary words.

The stage never camel-cases words without a cue: "fetch user" stays "fetch user"
even in code, because nothing in the words says where an identifier starts and
ends. A dictionary term such as `fetchUser` joins those words instead.

### The number grammar

A **number phrase** is a run of words, with no punctuation inside it except on
its last word, built from `cardinals` and `scales`. A hyphenated word counts
when every part is a cardinal. "and" may sit inside a number only after a
scale word and before more cardinals ("one hundred and five"). A leading "a"
counts as one before a scale word only when more number words follow ("a
hundred and twenty") or a unit, currency word or "percent" follows ("a hundred
euros"). The value is read in the usual English way, and "one hundred twenty"
is 120. A capitalised number word in the middle of a sentence is part of a
name and is not read ("Apollo Eleven"). Ordinal words are read
the same way, alone or after cardinals ("twenty first", "one hundredth"), and
so is a hyphenated word whose last part is an ordinal and whose other parts are
cardinals ("twenty-second").

A number phrase is written in digits when one of these **forcing contexts**
applies:

- a currency word, cents or pence follows (see Amounts);
- "percent" or "per cent" follows;
- a word in `abbreviated_units` or `digit_unit_words` follows;
- it is part of a time or a year;
- it is part of a decimal;
- a word in `counters` comes right before it ("page seven" becomes "page 7");
- it is joined by a word in `range_joiners` to another number phrase whose
  value is 10 or more, or that a forcing context writes in digits: "between
  five and twelve" becomes "between 5 and 12".

Otherwise the **house style** applies:

- a value from zero to nine that is said as one word stays a word ("seven
  people", "one of the best");
- a value of 10 or more becomes digits ("12 people");
- a number phrase that starts a sentence stays as words ("Twelve people
  came.");
- a scale word on its own, or with "a", stays as words ("a hundred tries", "a
  million times"), and plural scale words are not numbers ("thousands of
  them").

Digits are written like this:

- **Separators.** In prose, numbers from 10,000 up have a comma between each
  group of three digits. Numbers from 1000 to 9999 have none, so years and
  four-digit counts read the same. The `code` format never uses separators.
- **Large scales.** A whole or decimal number below 1000 followed by "million",
  "billion" or "trillion", with nothing after the scale word in the phrase,
  keeps the scale word: "3 million", "2.5 billion".
- **Ordinals.** "first" to "ninth" stay as words. From "tenth" up an ordinal
  becomes digits with its suffix: 21st, 22nd, 23rd, 11th, 12th, 13th, 100th.
  A day ordinal right after a capitalised month, or before "of" and a
  capitalised month, is always digits: "March 3rd", "the 3rd of March". A
  lowercase "may" is a verb, not a month.
- **Decimals.** A number phrase, "point" and one or more digit words ("zero" to
  "nine", or "oh") make a decimal: "two point five" is 2.5. More "point" groups
  make a dotted version: "three point one point two" is 3.1.2. "point" with no
  number before it is a noun.
- **Idiom.** "twenty four seven" is written 24/7. It is the only idiom.

### Times and years

- A **clock time** is an hour from one to twelve said as one word, then minutes
  from 10 to 59, or "oh" and a digit word, optionally followed by an am or pm
  word. The am or pm word is `am`, `pm`, `a.m.` or `p.m.` in any case, and it is
  kept exactly as written. Without one, the time needs a word in `time_cues`
  just before the hour. "two thirty pm" becomes "2:30 pm", "at two thirty"
  becomes "at 2:30", and "seven oh five a.m." becomes "7:05 a.m.". An hour
  followed directly by an am or pm word is written in digits ("3 pm").
- "about" and "around" also mean "roughly", so after one of them an hour and
  minutes without am or pm are a time only when they end the clause, or when
  "o'clock", a word in `relative_days` or a word in `weekdays` follows them:
  "around two thirty." becomes "around 2:30.". Otherwise the hour and the
  minutes stay as spoken, because "about twelve thirty people" could be a
  count.
- "o'clock" times stay as words ("five o'clock"), and so do "noon",
  "midnight" and spoken fractions of the hour ("half two").
- A **year** is said as two pairs. The first pair is "nineteen" or "twenty",
  and the second is from 10 to 99, or "oh" and a digit word. Only the 1900s and
  the 2000s are read this way, so "in eighteen sixty five" stays as spoken. "in
  twenty twenty four" becomes "in 2024" and "in nineteen oh five" becomes "in
  1905".
- A year from the 1900s needs no cue, because nothing else is said that way:
  "I read nineteen eighty four" becomes "I read 1984". Like any number, it
  stays as words when it starts a sentence.
- A year from the 2000s needs a cue, because "twenty twenty" is also said of
  eyesight. The cue is a word in `year_cues` or a capitalised month just before
  it, or "the" just before it and a lowercase word that is not a function word
  just after it: "the twenty twenty four budget" becomes "the 2024 budget",
  but "twenty twenty vision" stays.
- A **decade** is "nineteen" or "twenty" and a plural tens word, or
  "hundreds": "the nineteen eighties" becomes "the 1980s". One from the 2000s
  needs a cue as a year does, and "the" before it is enough.
- A year said with "thousand" is an ordinary number with no separator: "since
  two thousand and nine" becomes "since 2009".

### Amounts

- A number followed by a word in `currency_words` becomes the symbol and the
  digits: "five dollars" is $5, "twenty euros" is €20. Digits work the same
  way: "2.50 euro" is €2.50.
- "dollars and fifty cents" joins into one amount: $5.50, with two digits for
  the cents.
- The words in `minor_currency_words` follow a number on their own. Cents
  keep their word ("50 cents"), and pence become a "p" suffix ("5p").
- A currency amount in millions keeps the scale word: "$2 million".
- "pound" and "pounds" are money, except when "of" follows them or a word in
  `weight_cues` comes before the number. Then they are a weight and act like a
  digit unit word: "lost 10 pounds", "5 pounds of flour".
- A currency amount is written as a symbol even at the start of a sentence.

### Units and percentages

- A number followed by a word in `abbreviated_units` becomes the digits, a
  space and the symbol: "five hundred milliseconds" is "500 ms", "sixteen
  gigabytes" is "16 GB".
- A number followed by a word in `digit_unit_words` becomes digits and keeps the
  word: "two pixels", "20 degrees".
- Time words (seconds, minutes, hours, days) are not units. They follow the
  house style: "five minutes", "15 minutes".
- "percent" and "per cent" after a number become `%`: "five percent" is 5%,
  even at the start of a sentence.

## House style

These are the decisions behind the spoken-forms cases, in one place.

- Zero to nine stay as words in prose. From 10 up, numbers are digits.
- A unit, a currency, a percentage, a time, a decimal, a counter word, or a
  range with a number of 10 or more makes even a small number digits.
- A number that starts a sentence stays as words, unless it is an amount, a
  percentage, a unit, a time or a decimal.
- "first" to "ninth" stay as words, except for days of a month.
- Separators start at 10,000 in prose and never appear in code.
- Measurement units become symbols (ms, GB, Hz, kg). Time words keep their
  words. "o'clock" times keep their words.
- The am or pm that the recogniser wrote is kept as it was written.
- Web and email addresses are lower-cased. File names keep their case.
- Digits are never turned into words.

## Out of scope

These are not part of the stages, and the corpus does not test them:

- spoken punctuation commands, the punctuation tidy, sentence case, the stray
  full stop and stray capital rules, and layout;
- the polish model, and the user's corrections and snippets except as
  dictionary misspellings;
- fractions ("two thirds"), negative numbers ("minus five"), phone numbers,
  Roman numerals, ranges written with a dash, and dates other than day
  ordinals;
- spoken web addresses with a scheme ("h t t p s colon slash slash");
- noun-phrase corrections ("the blue folder, sorry, the red folder"). The Swift
  implementation has them and uses the system word tagger to find them, which
  Rust cannot match. An implementation that keeps them must still pass them
  through the guard and the sentence rule. No case depends on whether they
  exist;
- fillers for languages other than English, such as "äh" and "euh";
- plurals of dictionary terms;
- grammatical doubles other than those in `stutter_words`. "is is" and "had
  had" are never stutters here.

## Changing the corpus

Add a case when a bug shows a rule that the corpus does not pin down, and give
it a `why` that names the rule. When a rule changes, change this README, the
cases and `lexicon.json` in one commit, so that both implementations move
together. Run `node shared/cleanup-conformance/validate.mjs` before
committing.
