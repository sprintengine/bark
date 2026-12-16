#!/usr/bin/env python3
"""Deterministic synthetic training data for the cleanup tagger.

Every example starts as clean text: one or more sentences, written the way
they should end up on screen. Speech is then put back in: fillers, stutters,
restarted phrases, self-corrections with a cue ("Tuesday, no wait,
Wednesday"), retracted sentences ("scratch that") and spoken line breaks.
Finally the text is "heard": rendered the way a speech recognizer prints it,
with its own punctuation and case. Every heard word gets three labels (see
contract.py), and the target text is what those labels decode to.

About a third of the examples have nothing to remove, and a quarter of the
sentences come from a bank of near misses where a cue word, a repeat or
"like" is meant: "I like the new layout", "it's 42, not 24", a quoted
"scratch that", code and file paths.

    python3 -I generate_data.py --out <dir> [--seed 11] [--train 60000]
                                [--valid 2000] [--test 3000]

Writes train.jsonl, valid.jsonl and test.jsonl. Each row has `words` (the
heard words), `action`, `punctuation` and `case` (one label per word),
`target` (the clean text), `source` (the heard text) and `kinds` (what was
injected). The test split is built only from templates that train and valid
never use, so a score on it is not memorisation.

No network and no randomness outside `random.Random(seed)`. No real
dictation text is used.
"""
import argparse
import json
import random
import re
import sys
import zlib
from dataclasses import dataclass, field
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import contract  # noqa: E402

# ---------------------------------------------------------------------------
# Slot values.

NAMES = ["Sam", "Sarah", "John", "Priya", "Marcus", "Tom", "Laura", "Declan", "Emma", "Michael", "Rachel",
         "Grace", "Fiona", "Kevin", "Orla", "Ravi", "Hannah", "David", "Anna", "Peter", "Lucy", "Brian",
         "Chloe", "Daniel", "Aoife", "Niamh", "Ciarán", "Mei", "Tomás", "Olu", "Jess", "Nadia"]
DAYS = ["Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday", "Sunday"]
MONTHS = ["January", "February", "March", "April", "May", "June", "July", "August", "September",
          "October", "November", "December"]
TIMES = ["three", "ten AM", "half ten", "two o'clock", "four thirty", "noon", "nine AM", "six PM",
         "seven thirty", "eleven", "quarter past two", "five", "10:30", "3 PM", "9:15"]
PLACES = ["the main room", "the Dublin office", "Galway", "the Cork office", "the boardroom", "the café",
          "Limerick", "the second floor", "the London office", "Belfast", "the kitchen", "the lab"]
MONEY = ["two hundred euros", "four hundred euros", "fifteen thousand dollars", "five thousand euros",
         "three hundred pounds", "€1,200", "$50", "fifty euros", "£300"]
THINGS = ["the report", "the slides", "the invoice", "the contract", "the budget", "the release notes",
          "the proposal", "the agenda", "the quote", "the minutes", "the floor plan", "the timesheet",
          "the mock-up", "the roadmap", "the changelog", "the screenshots", "the onboarding flow",
          "the settings page", "the landing page", "the design doc"]
TEAMS = ["the finance team", "the accounts team", "the design team", "the platform team", "the sales team",
         "the support team", "the legal team", "the marketing team", "the mobile team"]
COLOURS = ["blue", "dark", "green", "light", "red", "grey", "cream", "orange"]
NUMS = ["two", "three", "four", "five", "ten", "twenty", "12", "42", "100", "250", "3.5", "7"]
TOPICS = ["rust ownership", "a mutex", "the stock market", "photosynthesis", "inflation", "the sea",
          "garbage collection", "compound interest", "a semaphore", "tides", "vector search", "caching"]
ANIMALS = ["cats", "dogs", "penguins", "owls", "horses"]
PLACE_WORDS = ["France", "Spain", "Japan", "Canada", "Italy"]
DEV_TERMS = ["kubectl", "PostgreSQL", "Kubernetes", "GitHub", "TypeScript", "useEffect", "getUserById",
             "MAX_RETRIES", "pnpm", "Redis", "nginx", "OAuth", "SQLite", "Tauri", "WebSocket", "Grafana",
             "Terraform", "FastAPI", "Dockerfile", "localhost", "Elasticsearch", "ONNX", "Swift", "Rust",
             "the API", "the CLI", "the JSON file", "Core ML", "npm", "cargo", "Xcode", "the CI"]
FILES = ["src/lib.rs", "package.json", "README.md", "src/main.ts", "~/Downloads", "config.yaml",
         "/usr/local/bin", "index.html", "Cargo.toml", "app/settings.py", "docs/setup.md", ".env.example"]
DRUGS = ["atorvastatin", "levothyroxine", "bisoprolol", "salbutamol", "ramipril", "sertraline", "apixaban",
         "metformin", "amoxicillin", "furosemide", "prednisolone", "warfarin", "lansoprazole"]
DOSES = ["500", "20", "40", "10", "5", "2.5", "100", "250", "75"]
ABBR = ["HbA1c", "eGFR", "COPD", "BP", "FBC", "LFTs", "TFTs", "UTI", "CKD"]

TABLES = {"name": NAMES, "day": DAYS, "month": MONTHS, "time": TIMES, "place": PLACES, "money": MONEY,
          "thing": THINGS, "team": TEAMS, "colour": COLOURS, "num": NUMS, "topic": TOPICS, "topic2": TOPICS,
          "animal": ANIMALS, "place_word": PLACE_WORDS, "dev": DEV_TERMS, "dev2": DEV_TERMS, "file": FILES,
          "drug": DRUGS, "drug2": DRUGS, "abbr": ABBR, "abbr2": ABBR}
# Slots whose value a speaker might correct ("Tuesday, no, Wednesday").
CORRECTABLE = {"name", "day", "month", "time", "place", "money", "thing", "team", "colour", "num", "dev", "file",
               "drug"}
# Slot values that are proper nouns even at the start of a sentence.
PROPER_SLOTS = {"name", "day", "month", "place_word", "dev", "dev2", "abbr", "abbr2"}

# ---------------------------------------------------------------------------
# Clean sentences. Literal words never start with a proper noun unless it is
# "I"; a slot may carry punctuation after it ("{day}.").

EVERYDAY = [
    "Let's meet on {day} at {time}.",
    "Can you send {thing} to {name} by {day}?",
    "I'll be in {place} on {day} morning.",
    "The invoice is for {money} and it is due in {month}.",
    "Please ask {name} to review {thing} before {day}.",
    "We should move the call to {time} because {name} is out.",
    "I've attached {thing} for {team} to look at.",
    "Could we push the review back to {day}?",
    "The workshop is in {place} at {time} on {day}.",
    "I spoke to {name} and they are happy with {thing}.",
    "Remind me to call {name} at {time}.",
    "The deadline for {thing} is next {day}.",
    "Let's use the {colour} theme for the dashboard.",
    "I think we should go with the second option.",
    "Thanks for the update, I'll review it tonight.",
    "The budget is {money} for the quarter.",
    "Can you book {place} for {day} afternoon?",
    "I'm running about ten minutes late.",
    "We need sign-off from {team} before we publish.",
    "My train gets in at {time}, so I'll come straight to {place}.",
    "Assign the ticket to {name} and copy in {team}.",
    "The client wants {thing} by the end of {month}.",
    "I'm out of the office until {day}.",
    "There is a fire drill on {day} at {time}.",
    "It was great to see everyone at the offsite.",
    "We had a really productive session with {team} today.",
    "Could you check whether {name} is free on {day}?",
    "Lunch is booked for {time} at {place}.",
    "The new hire starts on {day} and will sit with {team}.",
    "We're still waiting on {team} for the final numbers.",
    "Can you forward me the latest version of {thing}?",
    "Let me know if {time} works for you.",
    "I've moved our one-to-one to {day}.",
    "The heating in {place} is broken again.",
    "We've agreed to pay {money} upfront.",
    "Please don't share {thing} outside the team yet.",
    "I have a dentist appointment at {time} on {day}.",
    "Our flight to {place_word} leaves at {time}.",
    "Pick up some milk on the way home.",
    "Happy birthday, hope you have a lovely day.",
    "I really appreciate you covering for me on {day}.",
    "Sorry, I missed your call earlier.",
    "No worries, take your time.",
    "Hi {name}, just checking in about {thing}.",
    "Thanks, {name}, that's really helpful.",
    "Okay, sounds good to me.",
    "Yes, {day} works for me.",
    "Can you give me a call when you get a chance?",
    "I'll send over {thing} first thing tomorrow.",
    "The kids have a half day on {day}, so I'll leave early.",
    "We ordered {num} chairs for {place}.",
    "Dinner is at {time} if you want to join us.",
    "Don't forget to bring {thing} to the meeting.",
    "I left my keys in {place}.",
    "Is it okay if I bring {name} along?",
    "The parcel should arrive on {day} between {time} and five.",
    "We'll need about {num} copies of {thing}.",
    "It's raining here, so the match might be cancelled.",
    "Good morning everyone, the stand-up is moved to {time}.",
    "I'll pay you back the {money} on {day}.",
]
WORK = [
    "I think the layout is fine, but the spacing on the left looks a bit off.",
    "Can you take another look at {thing} and tighten up the wording?",
    "The button on the settings page doesn't do anything when I click it.",
    "Let's keep the first version simple and add the extras later.",
    "I'm not sure the new colours work in dark mode.",
    "What would happen if we moved the search bar to the top?",
    "Could you make the cards a little smaller on mobile?",
    "The text in the sidebar is too small to read.",
    "We should probably write a test for that before we change it.",
    "Can you check why the build is failing on {dev}?",
    "Run the tests again and tell me what fails.",
    "I want the empty state to explain what the page is for.",
    "Let's rename the setting so it's clearer what it does.",
    "The onboarding takes too long, so let's cut it down to three steps.",
    "Can you open a pull request with those changes?",
    "Please don't merge it until {name} has reviewed it.",
    "It looks good overall, but the animation feels slow.",
    "I'd like the history to show the time each dictation took.",
    "Make the default model the smaller one, since it's faster.",
    "The download stalls at about ninety percent.",
    "Have a look at the logs and see if anything stands out.",
    "Can we show a warning when the disk is almost full?",
    "That fixed it, thanks.",
    "Go ahead and ship it.",
    "This is much better than the last version.",
    "We can do it in one big feature branch.",
    "Try to do it as quickly as possible, but it doesn't really matter.",
    "We can just do it one step at a time if needed.",
    "I think it's reasonably good, but it's not perfect.",
    "What other options do we have?",
    "Are you able to connect to that machine, or do you need me to do something?",
    "So have you updated the roadmap?",
    "What is still in progress?",
    "Can you come up with a few mock-ups for how this might look?",
    "I wanted to make it really clear what was searched and what was found.",
    "Delete the two old screenshots as well.",
    "The menu bar icon should turn red while it's recording.",
    "Can you add a keyboard shortcut for that?",
    "Let's use {dev} for the cache.",
    "We should deploy it to {dev} tonight.",
    "Open {file} and check the version number.",
    "The config lives in {file}, not in the home folder.",
    "I pushed the fix to the main branch this morning.",
    "Bump the version to 0.3.6 and tag the release.",
    "Run cargo test before you push.",
    "Set MAX_RETRIES to three in the config.",
    "Ask {name} to review the pull request.",
    "The tests fail when {dev} is not running.",
    "I'll pair with {name} on the {dev} upgrade.",
    "Check that {file} still compiles on Windows.",
    "The latency went from 900 milliseconds to 300.",
    "Use the smaller model for short dictations and the larger one for long ones.",
    "Why did the build fail this morning?",
    "How long will the migration take?",
    "Can you explain how {topic} works?",
    "Write me a short poem about {topic}.",
    "Summarize this article in three bullet points.",
    "Draft a reply saying I can't make it on {day}.",
    "Give me five ideas for a team lunch.",
    "Translate this paragraph into French.",
    "What's the difference between {topic} and {topic2}?",
    "Is {name} coming to the meeting on {day}?",
    "When is the next release planned?",
    "Who is presenting at the town hall?",
    "Has anyone heard back from {name}?",
    "That's brilliant news!",
    "Congratulations on the new job!",
    "Well done on the launch!",
    "See you all on {day}!",
    "What a great result for {team}!",
]
CLINICAL = [
    "Continue {drug} {dose} once daily and review in three months.",
    "Start {drug} {dose} twice daily for seven days.",
    "Her {abbr} was checked last week and is stable.",
    "Please repeat the {abbr} and {abbr2} in six weeks.",
    "Reduce {drug} to {dose} at night.",
    "Stop {drug} and start {drug2} {dose} each morning.",
    "She is allergic to penicillin, so avoid {drug}.",
    "No change to her medication today.",
    "Repeat prescription issued for one month.",
]
# Colon lists: (intro, items).
COLON_LISTS = [
    ("we have three goals for the sprint", ["fix the login bug", "write the onboarding docs", "ship the beta"]),
    ("the steps are", ["clone the repo", "run the installer", "start the dev server"]),
    ("on the agenda today", ["the budget", "hiring", "the office move"]),
    ("my priorities this week are", ["the board pack", "the audit", "the team survey"]),
    ("the risks are", ["the timeline", "the budget", "staff turnover"]),
    ("there are two problems", ["the download is slow", "the progress bar is wrong"]),
    ("here's what I need from you", ["the final numbers", "a short summary", "the slides"]),
    ("the plan for {day} is", ["review the designs", "call the supplier", "send the quotes"]),
]
# Near misses: clean sentences where a cue word, a filler word or a repeat is
# meant. Nothing in these may ever be removed.
NEGATIVES = [
    "I like the new layout.",
    "I really like how the sidebar looks now.",
    "It looks like the build failed again.",
    "It feels like we're close.",
    "Do you like the blue one or the green one?",
    "We need something like a progress bar here.",
    "Make it look like the settings page.",
    "I'd like a coffee, please.",
    "Would you like me to send it again?",
    "Do you know where the keys are?",
    "You know the answer better than I do.",
    "Let me know what you think.",
    "I know that that is wrong, but it's what they asked for.",
    "He said that that was fine.",
    "It's 42, not 24.",
    "The total is {money}, not {money}.",
    "It's on {day}, not {day}.",
    "Send it to {name}, not to {name}.",
    "No, that's fine.",
    "No, I haven't seen it yet.",
    "There is no reason to wait.",
    "No problem at all.",
    "Sorry, I can't make it on {day}.",
    "I'm sorry to hear that.",
    "Sorry for the late reply.",
    "Actually, {day} works better for me.",
    "It actually works now.",
    "I actually prefer the old version.",
    "I mean it this time.",
    "That's not what I mean.",
    "What do you mean by that?",
    "Please wait for the build to finish.",
    "Wait until {name} gets back.",
    "I can't wait to see it.",
    "There's a scratch on the screen.",
    "Start from scratch if you need to.",
    "She said \"scratch that\" and walked out.",
    "The error message says \"no wait\" for some reason.",
    "Type \"never mind\" into the search box.",
    "Rather than {day}, let's do {day}.",
    "I would rather stay in tonight.",
    "It's very, very good.",
    "That's very very important.",
    "No, no, no, that's not it.",
    "Bye bye, see you soon.",
    "It was so so good.",
    "We had had enough by then.",
    "The the in the title is a typo.",
    "It went well, thanks.",
    "Well, I think it's ready.",
    "So that's the plan.",
    "Okay, so what's next?",
    "Right, let's get started.",
    "What kind of file is it?",
    "It's sort of the same as before.",
    "I mean, it works, but it's slow.",
    "Run npm install in the root folder.",
    "Open {file} and look at line 42.",
    "The path is {file}.",
    "Set the timeout to 30 seconds, not 3.",
    "Use git rebase main, then force push.",
    "The variable is called is_like, with an underscore.",
    "Call getUserById with the new ID.",
    "The function returns no value.",
    "Delete the line that says um.",
    "The word uh is a filler.",
    "Add a new paragraph about pricing.",
    "Start each item on a new line.",
    "The next line should be shorter.",
    "Mark it as a correction, not a new task.",
    "The option is called \"sorry, try again\".",
    "Say no to the second offer.",
    "Never mind the noise in the background.",
    "Erm is how people spell that sound.",
    "Hmm, let me think about it.",
    "I said no, and I meant no.",
    "Version two, not version three, is the stable one.",
    "Room 101 is on the left.",
    "The sale ends on {day}.",
    "We like to keep the defaults simple.",
    "He was like a brother to me.",
    "They look alike.",
    "Like I said, it's fine.",
    "The model is good, I mean really good.",
    "I'm going to go with option two.",
    "We need to, we really need to fix this.",
]
# Cues that announce a correction, and what retracts a whole sentence.
CUES = ["no", "no wait", "sorry", "no sorry", "actually", "I mean", "or rather", "wait", "wait no",
        "sorry I meant", "I meant", "oops", "make that", "no no"]
RETRACT_CUES = ["scratch that", "forget that", "never mind", "delete that", "let me rephrase", "start again"]
HARD_FILLERS = ["um", "uh", "er", "erm", "hmm", "mm", "mm-hmm", "uh-huh", "ah", "umm", "uhh"]
SOFT_FILLERS = ["you know", "like"]
LINE_BREAKS = ["new line", "new paragraph", "next line"]
FALSE_STARTS = ["I think", "can you", "so we", "the", "what if", "we should", "I was", "it's", "maybe we",
                "could you", "let's", "do we", "I want", "and the"]
# Words that people repeat on purpose, so a stutter is never made of them.
EMPHATIC = {"very", "no", "so", "really", "bye", "yes", "had", "that", "ha", "go", "far", "more", "on"}
I_FORMS = {"I", "I'm", "I'll", "I've", "I'd"}


# ---------------------------------------------------------------------------


def held_out(key, percent=15):
    """A stable split that does not depend on PYTHONHASHSEED."""
    return zlib.crc32(key.encode()) % 100 < percent


def split(items, percent=15):
    """Disjoint train and test pools. When the hash leaves the test side
    empty, the item with the lowest hash moves across."""
    key = lambda t: t if isinstance(t, str) else t[0]
    train = [t for t in items if not held_out(key(t), percent)]
    test = [t for t in items if held_out(key(t), percent)]
    if not test:
        first = min(train, key=lambda t: zlib.crc32(key(t).encode()))
        train.remove(first)
        test.append(first)
    assert train and test, "a pool too small to split"
    return train, test


@dataclass
class W:
    text: str              # prefix + core + closers, as written in the target
    mark: str = ""         # the target mark after it ("\n" for a line break)
    action: str = "keep"
    proper: bool = False   # keeps its capital even at the start of a sentence
    slot: str = None
    span: int = None       # which slot occurrence it belongs to


@dataclass
class Example:
    words: list = field(default_factory=list)
    kinds: list = field(default_factory=list)


def tokens(text, proper=False, slot=None, span=None):
    out = []
    for piece in text.split(" "):
        prefix, core, closers, mark = contract.split_word(piece)
        out.append(W(prefix + core + closers, mark, proper=proper, slot=slot, span=span))
    return out


class Builder:
    def __init__(self, rng, pools):
        self.r = rng
        self.p = pools
        self.span = 0

    def fill(self, slot):
        if slot == "dose":
            return self.r.choice(DOSES) + " " + self.r.choice(["mg", "milligrams"])
        return self.r.choice(TABLES[slot])

    def sentence(self, template):
        """A clean sentence from a template, as a list of W."""
        out = []
        for i, piece in enumerate(template.split(" ")):
            m = re.fullmatch(r"(.*?)\{(\w+)\}(.*)", piece)
            if not m:
                core = contract.split_word(piece)[1]
                out += tokens(piece, proper=core in I_FORMS or (i > 0 and core[:1].isupper()))
                continue
            pre, slot, post = m.groups()
            self.span += 1
            value = self.fill(slot)
            toks = tokens(pre + value + post, proper=slot in PROPER_SLOTS, slot=slot, span=self.span)
            for t in toks:
                if not t.proper and contract.split_word(t.text)[1][:1].isupper():
                    t.proper = True  # "the Dublin office", "ten AM"
            out += toks
        first = out[0]
        prefix, core, closers, _ = contract.split_word(first.text)
        if core and core[0].islower() and not re.match(r"^[a-z]+[A-Z_]|^[a-z]+\.\w|^[~/.]", core):
            first.text = prefix + core[0].upper() + core[1:] + closers
        return out

    def colon_list(self, intro, items):
        intro = re.sub(r"\{(\w+)\}", lambda m: self.fill(m.group(1)), intro)
        items = list(items)
        text = intro[0].upper() + intro[1:] + ": " + ", ".join(items[:-1]) + " and " + items[-1] + "."
        out = tokens(text)
        for t in out[1:]:
            t.proper = contract.split_word(t.text)[1][:1].isupper()
        return out

    # -- speech -----------------------------------------------------------
    def fillers(self, sent, kinds):
        for _ in range(self.r.choice([1, 1, 1, 2])):
            pos = self.r.randint(0, len(sent))
            f = self.r.choice(HARD_FILLERS)
            sent[pos:pos] = [W(f, action="filler")]
        kinds.append("filler")

    def soft_filler(self, sent, kinds):
        if len(sent) < 4:
            return
        f = self.r.choice(SOFT_FILLERS)
        pos = self.r.randint(1, len(sent) - 1)
        sent[pos:pos] = [W(w, action="filler") for w in f.split(" ")]
        kinds.append("soft-filler")

    def stutter(self, sent, kinds):
        cands = [i for i, t in enumerate(sent) if t.action == "keep" and " " not in t.text
                 and re.fullmatch(r"[A-Za-z']+", t.text) and t.text.lower() not in EMPHATIC]
        if not cands:
            return
        i = self.r.choice(cands)
        word = sent[i].text
        if self.r.random() < 0.35 and len(word) > 3:
            frag = word[: self.r.randint(1, min(3, len(word) - 2))].lower()
            if sent[i].proper:
                frag = frag.capitalize()
            sent[i:i] = [W(frag, action="restart")]
            kinds.append("fragment")
        else:
            sent[i:i] = [W(word, action="restart", proper=sent[i].proper)]
            kinds.append("stutter")

    def restart(self, sent, kinds):
        kept = [t for t in sent if t.action == "keep"]
        if len(kept) < 4:
            return
        roll = self.r.random()
        if roll < 0.45:  # "I think we I think we should"
            n = self.r.randint(1, min(4, len(kept) - 2))
            copy = [W(t.text, action="restart", proper=t.proper) for t in kept[:n]]
            sent[0:0] = copy
        elif roll < 0.75:  # "what if can you send"
            start = self.r.choice(FALSE_STARTS)
            sent[0:0] = [W(w, action="restart", proper=w in I_FORMS) for w in start.split(" ")]
        else:  # "send the report to to Sarah", "the report the report"
            i = self.r.randint(1, len(sent) - 2)
            if sent[i].action != "keep" or sent[i - 1].mark:
                return
            n = self.r.randint(1, 3)
            seg = sent[i:i + n]
            if any(t.action != "keep" or t.mark for t in seg[:-1]) or (n == 1 and seg[0].text.lower() in EMPHATIC):
                return
            sent[i:i] = [W(t.text, action="restart", proper=t.proper) for t in seg]
        kinds.append("restart")

    def correct(self, sent, kinds):
        spans = {}
        for i, t in enumerate(sent):
            if t.slot in CORRECTABLE and t.action == "keep":
                spans.setdefault(t.span, []).append(i)
        if not spans:
            return False
        idx = spans[self.r.choice(sorted(spans))]
        s, e = idx[0], idx[-1] + 1
        slot = sent[s].slot
        right = " ".join(t.text for t in sent[s:e]).lower()
        wrong_pool = [v for v in TABLES[slot] if v.lower() != right]
        wrong = self.r.choice(wrong_pool)
        wrong_toks = [W(w, action="corrected", proper=slot in PROPER_SLOTS or w[:1].isupper())
                      for w in wrong.split(" ")]
        cue = [W(w, action="cue", proper=w == "I") for w in self.r.choice(CUES).split(" ")]
        lead = 0
        if self.r.random() < 0.35 and s >= 1:
            lead = self.r.randint(1, min(3, s))
            if any(t.mark for t in sent[s - lead:s]):
                lead = 0
        lead_toks = [W(t.text, action="corrected", proper=t.proper) for t in sent[s - lead:s]]
        # "[deploy it to vercel] [sorry] deploy it to railway"
        sent[s - lead:s - lead] = lead_toks + wrong_toks + cue
        kinds.append("correction")
        return True

    def retract(self, before, kinds):
        """The sentence `before` is taken back with "scratch that"."""
        for t in before:
            if t.action == "keep":
                t.action = "corrected"
        cue = [W(w, action="cue") for w in self.r.choice(RETRACT_CUES).split(" ")]
        cue[-1].mark = "."  # heard as its own sentence; the target drops it anyway
        kinds.append("retraction")
        return before + cue


class Generator:
    def __init__(self, seed, split_name):
        self.r = random.Random(f"{seed}:{split_name}")
        side = 1 if split_name == "test" else 0
        self.pools = {
            "everyday": split(EVERYDAY)[side],
            "work": split(WORK)[side],
            "clinical": split(CLINICAL)[side],
            "negatives": split(NEGATIVES)[side],
            "lists": split(COLON_LISTS)[side],
        }
        self.b = Builder(self.r, self.pools)

    def clean_sentence(self):
        r = self.r
        roll = r.random()
        if roll < 0.25:
            return self.b.sentence(r.choice(self.pools["negatives"])), True
        if roll < 0.30:
            intro, items = r.choice(self.pools["lists"])
            return self.b.colon_list(intro, items), False
        if roll < 0.34:
            return self.b.sentence(r.choice(self.pools["clinical"])), False
        pool = "everyday" if roll < 0.65 else "work"
        return self.b.sentence(r.choice(self.pools[pool])), False

    def make(self):
        r = self.r
        ex = Example()
        n = r.choice([1, 1, 1, 1, 2, 2, 2, 3, 3, 4, 5, 6, 8])
        clean_only = r.random() < 0.33
        sentences = []
        for k in range(n):
            sent, negative = self.clean_sentence()
            if negative:
                ex.kinds.append("near-miss")
            if not clean_only and not negative:
                if r.random() < 0.18 and self.b.correct(sent, ex.kinds):
                    pass
                if r.random() < 0.35:
                    self.b.fillers(sent, ex.kinds)
                if r.random() < 0.10:
                    self.b.soft_filler(sent, ex.kinds)
                if r.random() < 0.15:
                    self.b.stutter(sent, ex.kinds)
                if r.random() < 0.12:
                    self.b.restart(sent, ex.kinds)
            elif not clean_only and negative and r.random() < 0.2:
                self.b.fillers(sent, ex.kinds)  # a filler beside a near miss
            if (not clean_only and sentences and r.random() < 0.06
                    and all(t.action == "keep" for t in sentences[-1])):
                sentences[-1] = self.b.retract(sentences[-1], ex.kinds)
            if not clean_only and sentences and r.random() < 0.05:
                last = [t for t in sentences[-1] if t.action == "keep"]
                if last and last[-1].mark in (".", "?", "!"):
                    last[-1].mark += "\n"
                    words = r.choice(LINE_BREAKS).split(" ")
                    sentences[-1] = sentences[-1] + [W(w, action="filler") for w in words]
                    sentences[-1][-1].mark = "."  # heard as its own sentence
                    ex.kinds.append("line-break")
            sentences.append(sent)
        if all(t.action != "keep" for s in sentences for t in s):
            return None
        ex.words = [t for s in sentences for t in s]
        if clean_only:
            ex.kinds.append("clean")
        return ex, sentences

    # -- hearing -----------------------------------------------------------
    def hear(self, sentences):
        """Heard words for the example, in one of three recognizer styles."""
        r = self.r
        style = r.choices(["asr", "plain", "runon"], [0.65, 0.2, 0.15])[0]
        heard = []  # (core with prefix and closers, mark, W)
        for si, sent in enumerate(sentences):
            # Where the sentence's final mark goes: the last word, kept or not.
            kept = [i for i, t in enumerate(sent) if t.action == "keep"]
            end_mark = ""
            if kept:
                end_mark = sent[kept[-1]].mark.rstrip("\n")
            for i, t in enumerate(sent):
                if t.action == "keep":
                    mark = t.mark.rstrip("\n") if i != kept[-1] else ""
                    if i == kept[-1] and i != len(sent) - 1 and style != "plain":
                        # "at ten, um." or "at ten. New paragraph."
                        if t.mark.endswith("\n"):
                            mark = t.mark.rstrip("\n") if r.random() < 0.6 else ""
                        elif r.random() < 0.4:
                            mark = ","
                else:
                    mark = t.mark
                if i == len(sent) - 1 and not mark:
                    mark = end_mark
                heard.append([t.text, mark, t])
        # Marks and case, per style.
        out = []
        at_start = True
        for k, (text, mark, t) in enumerate(heard):
            prefix, core, closers, _ = contract.split_word(text)
            if style == "plain":
                mark = ""
                if not (t.proper and r.random() < 0.5) and core not in I_FORMS:
                    core = core.lower() if self._lowerable(core) else core
                elif core in I_FORMS and r.random() < 0.3:
                    core = core.lower()
            else:
                if t.action != "keep":
                    if not mark and r.random() < (0.55 if t.action in ("filler", "cue") else 0.25):
                        nxt = heard[k + 1][2] if k + 1 < len(heard) else None
                        if nxt is None or nxt.action != t.action:
                            mark = ","
                    if t.action == "corrected" and k + 1 < len(heard) and heard[k + 1][2].action == "cue" \
                            and not mark:
                        mark = r.choices([",", ".", ""], [0.5, 0.1, 0.4])[0]
                elif mark == ",":
                    if r.random() < 0.25:
                        mark = ""
                elif mark == ":":
                    mark = r.choice(["", ",", ":"])
                elif mark == "?" and r.random() < 0.15:
                    mark = "."
                elif mark == "!" and r.random() < 0.5:
                    mark = "."
                elif mark == "" and k + 1 < len(heard) and r.random() < 0.006:
                    mark = "."  # a stray period at a pause
                if style == "runon" and mark in (".", "?", "!") and k + 1 < len(heard):
                    mark = r.choice(["", ","])
                proper = t.proper or core in I_FORMS
                if at_start and core[:1].islower() and style == "asr":
                    core = core[:1].upper() + core[1:]
                elif not at_start and not proper and core[:1].isupper() and self._lowerable(core):
                    core = core[:1].lower() + core[1:]
            out.append(prefix + core + closers + mark)
            at_start = mark in (".", "?", "!")
        return out, style

    @staticmethod
    def _lowerable(core):
        return contract.case_label(core.lower(), core) is not None

    def example(self):
        built = self.make()
        if not built:
            return None
        ex, sentences = built
        heard, style = self.hear(sentences)
        actions, puncts, cases = [], [], []
        for h, t in zip(heard, ex.words):
            prefix, core, closers, mark = contract.split_word(h)
            actions.append(t.action)
            if t.action != "keep":
                puncts.append("none")
                cases.append("keep")
                continue
            if t.mark.endswith("\n"):
                puncts.append("newline")
            else:
                puncts.append(contract.mark_label(t.mark))
            want = contract.split_word(t.text)[1]
            label = contract.case_label(core, want)
            assert label is not None, (h, t.text)
            cases.append(label)
        target = contract.render_labels(heard, actions, puncts, cases)
        kept = [contract.split_word(h)[1].lower() for h, a in zip(heard, actions) if a == "keep"]
        if [contract.split_word(w)[1].lower() for w in target.split()] != kept:
            return None  # the decoder's run rules would not make these deletions
        return {"words": heard, "action": actions, "punctuation": puncts, "case": cases, "target": target,
                "source": " ".join(heard), "style": style, "kinds": sorted(set(ex.kinds))}


def generate(seed, split_name, n):
    g = Generator(seed, split_name)
    rows, seen = [], set()
    while len(rows) < n:
        row = g.example()
        if row is None or row["source"] in seen:
            continue
        seen.add(row["source"])
        rows.append(row)
    return rows


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--out", required=True, type=Path)
    ap.add_argument("--seed", type=int, default=11)
    ap.add_argument("--train", type=int, default=60000)
    ap.add_argument("--valid", type=int, default=2000)
    ap.add_argument("--test", type=int, default=3000)
    args = ap.parse_args()
    args.out.mkdir(parents=True, exist_ok=True)
    test = generate(args.seed, "test", args.test)
    train = generate(args.seed, "train", args.train + args.valid)
    test_sources = {r["source"] for r in test}
    train = [r for r in train if r["source"] not in test_sources]
    splits = {"train": train[: args.train], "valid": train[args.train:], "test": test}
    for name, rows in splits.items():
        with open(args.out / f"{name}.jsonl", "w", encoding="utf-8") as f:
            for row in rows:
                f.write(json.dumps(row, ensure_ascii=False) + "\n")
        print(f"{name}: {len(rows)} examples, {sum(len(r['words']) for r in rows)} words")


if __name__ == "__main__":
    main()
