import Foundation

/// Spoken symbols that the speech model leaves as words: "dot" in web addresses and file names,
/// "slash" in the paths that follow or lead to them, "at" in email addresses, and amounts of money and per cent.
/// Each rule joins a few words into one, keeps the punctuation that followed the last of them,
/// and records one formatting edit. Words in quotes are never touched.
extension CleanupWork {
    mutating func applySpokenSymbols() {
        let made = joinDots()
        joinEmails(made.webAddresses)
        joinSlashes(made.addresses)
        formatAmounts()
    }

    static let topLevelDomains: Set<String> = ["com", "ie", "io", "org", "net", "dev", "ai", "app", "co", "uk", "eu", "edu", "gov"]
    static let fileExtensions: Set<String> = [
        "md", "json", "ts", "tsx", "js", "jsx", "rs", "swift", "py", "txt", "yml", "yaml", "html", "css", "sh", "toml", "csv",
    ]

    /// Words that are followed by "at" in ordinary speech, so "look at example dot com" stays an address.
    private static let notEmailNames: Set<String> = [
        "look", "looks", "looked", "looking", "go", "goes", "went", "available", "online", "live", "hosted", "out",
    ]

    private static let currencySymbols: [String: String] = [
        "euro": "€", "euros": "€", "pound": "£", "pounds": "£", "dollar": "$", "dollars": "$",
    ]

    private static let spelledNumbers: [String: Int] = [
        "zero": 0, "one": 1, "two": 2, "three": 3, "four": 4, "five": 5, "six": 6, "seven": 7, "eight": 8, "nine": 9,
        "ten": 10, "eleven": 11, "twelve": 12, "thirteen": 13, "fourteen": 14, "fifteen": 15, "sixteen": 16,
        "seventeen": 17, "eighteen": 18, "nineteen": 19, "twenty": 20, "thirty": 30, "forty": 40, "fifty": 50,
        "sixty": 60, "seventy": 70, "eighty": 80, "ninety": 90,
    ]

    /// A word with no punctuation around it, outside quotes.
    private func isBare(_ i: Int) -> Bool {
        i >= 0 && i < t.count && !t[i].quoted && !t[i].isPunctuationOnly && t[i].lead.isEmpty && t[i].trail.isEmpty
    }

    /// A word that can be the left part of a join: it may have opening punctuation, but nothing after it.
    private func canJoinLeft(_ i: Int) -> Bool {
        i >= 0 && i < t.count && !t[i].quoted && !t[i].isPunctuationOnly && t[i].trail.isEmpty
    }

    /// A word that can be the right part of a join: it may have punctuation after it, but nothing before it.
    private func canJoinRight(_ i: Int) -> Bool {
        i >= 0 && i < t.count && !t[i].quoted && !t[i].isPunctuationOnly && t[i].lead.isEmpty
    }

    /// Replaces words `r` with one word whose core is `core`, keeping the lead of the first word
    /// and the trail of the last.
    private mutating func merge(_ r: ClosedRange<Int>, into core: String) {
        let removed = TranscriptTokenizer.render(t[r])
        var merged = t[r.lowerBound]
        merged.core = core
        merged.trail = t[r.upperBound].trail
        t.replaceSubrange(r, with: [merged])
        tags.invalidate()
        record(.formatting, removed: removed, inserted: merged.text, at: merged.origin)
    }

    /// "example dot com" becomes "example.com", and "readme dot md" becomes "readme.md". Works from
    /// the right so that chains join too ("api dot example dot com"). Returns the origins of every
    /// address that it made, and separately of the web addresses, which are lower-cased; file names
    /// keep the speaker's case.
    private mutating func joinDots() -> (addresses: Set<Int>, webAddresses: Set<Int>) {
        var addresses = Set<Int>()
        var webAddresses = Set<Int>()
        var made: (index: Int, web: Bool)?
        var i = t.count - 2
        while i >= 1 {
            if t[i].lower == "dot", isBare(i), canJoinLeft(i - 1), canJoinRight(i + 1), !L.functionWords.contains(t[i - 1].lower) {
                let ending = t[i + 1].lower
                let web: Bool? = made?.index == i + 1 ? made?.web
                    : Self.topLevelDomains.contains(ending) ? true
                    : Self.fileExtensions.contains(ending) ? false : nil
                if let web {
                    let core = t[i - 1].core + "." + t[i + 1].core
                    merge((i - 1)...(i + 1), into: web ? core.lowercased() : core)
                    addresses.insert(t[i - 1].origin)
                    if web { webAddresses.insert(t[i - 1].origin) }
                    made = (i - 1, web)
                    i -= 2
                    continue
                }
            }
            i -= 1
        }
        return (addresses, webAddresses)
    }

    /// "name at example.com" becomes "name@example.com", only when the dot rule made the address.
    private mutating func joinEmails(_ webAddresses: Set<Int>) {
        var i = 1
        while i + 1 < t.count {
            let name = t[i - 1].lower
            if t[i].lower == "at", isBare(i), canJoinLeft(i - 1), canJoinRight(i + 1), webAddresses.contains(t[i + 1].origin),
               !L.functionWords.contains(name), !Self.notEmailNames.contains(name) {
                merge((i - 1)...(i + 1), into: (t[i - 1].core + "@" + t[i + 1].core).lowercased())
            }
            i += 1
        }
    }

    /// "example.com slash pricing" becomes "example.com/pricing", and "docs slash readme.md" becomes
    /// "docs/readme.md". A slash joins only when one of its two words is an address that the dot rule
    /// made, or a path that was joined onto one. People say "slash" as a word far more often than they
    /// dictate a path, so "a forward slash in the terminal" and "slash command" stay as words.
    private mutating func joinSlashes(_ addresses: Set<Int>) {
        var paths = addresses
        var joined = true
        while joined {
            joined = false
            var i = 1
            while i + 1 < t.count {
                if t[i].lower == "slash", isBare(i), canJoinLeft(i - 1), canJoinRight(i + 1),
                   paths.contains(t[i - 1].origin) || paths.contains(t[i + 1].origin) {
                    let core = t[i - 1].core + "/" + t[i + 1].core
                    merge((i - 1)...(i + 1), into: core)
                    paths.insert(t[i - 1].origin)
                    joined = true
                } else {
                    i += 1
                }
            }
        }
    }

    /// "two euros" becomes "€2", "2.50 euro" becomes "€2.50" and "five per cent" becomes "5%".
    private mutating func formatAmounts() {
        var i = 1
        while i < t.count {
            let unit = t[i].lower
            let symbol = Self.currencySymbols[unit]
            let percentEnd: Int? = unit == "percent" ? i
                : unit == "per" && isBare(i) && i + 1 < t.count && t[i + 1].lower == "cent" && canJoinRight(i + 1) ? i + 1 : nil
            guard symbol != nil || percentEnd != nil, canJoinRight(i), let (start, digits) = amount(endingAt: i - 1) else { i += 1; continue }
            if let symbol {
                merge(start...i, into: symbol + digits)
            } else if let percentEnd {
                merge(start...percentEnd, into: digits + "%")
            }
            i = start + 1
        }
    }

    /// The number that ends at word `e`, in digits or spelled out from zero to ninety-nine, or
    /// "a hundred" and "one hundred". Returns where it starts and its digits. A number that is
    /// part of a larger one ("one hundred twenty") is left alone.
    private func amount(endingAt e: Int) -> (Int, String)? {
        guard canJoinLeft(e) else { return nil }
        let word = t[e].lower
        var start = e
        var digits: String
        if let first = word.first, first.isNumber, word.last?.isNumber == true, word.allSatisfy({ $0.isNumber || $0 == "." || $0 == "," }) {
            digits = t[e].core
        } else if word == "hundred", t[e].lead.isEmpty, canJoinLeft(e - 1), t[e - 1].lower == "a" || t[e - 1].lower == "one" {
            start = e - 1
            digits = "100"
        } else if let value = Self.spelledNumber(word) {
            digits = String(value)
            if value > 0, value < 10, t[e].lead.isEmpty, canJoinLeft(e - 1), let tens = Self.spelledNumbers[t[e - 1].lower], tens >= 20 {
                start = e - 1
                digits = String(tens + value)
            }
        } else {
            return nil
        }
        if start > 0, t[start - 1].trail.isEmpty, Self.isNumber(t[start - 1]) { return nil }
        return (start, digits)
    }

    /// Zero to ninety-nine as one word ("seven", "forty-two").
    private static func spelledNumber(_ word: String) -> Int? {
        if let value = spelledNumbers[word] { return value }
        let parts = word.split(separator: "-").map(String.init)
        guard parts.count == 2, let tens = spelledNumbers[parts[0]], tens >= 20, tens % 10 == 0,
              let units = spelledNumbers[parts[1]], units > 0, units < 10 else { return nil }
        return tens + units
    }
}
