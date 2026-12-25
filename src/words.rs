//! Advanced Tracking: the words, word pairs, phrases and sentences you type.
//!
//! Off by default (Settings → Advanced tracking). While it's on, the input hook sends each
//! key press with its context ([`crate::input::TextEvent`]) to the thread in this module,
//! which turns them back into text ([`crate::input::interpret`]), keeps the sentence being
//! typed in memory, and counts it once it's finished: on Enter, after `.` `!` `?` and a
//! space, on a click, a shortcut, a switch to another field or window, or a pause.
//!
//! Only counts are kept, in `words.json` on this computer, and they are never uploaded.
//! Backspace edits the sentence before it's counted, so typos you fix aren't recorded.
//! Nothing is recorded from password fields that Windows can identify, from keypulse itself,
//! from password managers ([`input::PRIVATE_APPS`]), or from apps excluded in Settings
//! ([`crate::exclude`]). Tokens holding digits or symbols
//! (passwords, emails, URLs, code) and lone letters other than "a" and "I" (game keys,
//! shortcuts) are never counted as words.
//!
//! Words you hide on the Words page ([`Hidden`]) are taken out of the counts, and a sentence
//! holding one isn't counted at all, so the rest of a password it came from isn't either.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

use rune::AppHandle;
use serde::{Deserialize, Serialize};

use crate::State;
use crate::input::{self, TextEvent};
use crate::stats::{Shared, now_ms};
use crate::store::Store;

/// Punctuation that may open or close a word in prose. Any other symbol (`@alice`,
/// `secret$`, `/admin`) keeps the token from being a word.
const PROSE_OPEN: &[char] = &['"', '\'', '(', '[', '{', '“', '‘', '¿', '¡'];
const PROSE_CLOSE: &[char] = &['"', '\'', ')', ']', '}', '”', '’', '.', ',', '!', '?', ';', ':', '…', '-'];

/// Words longer than this aren't words (hashes, keyboard mashing).
const MAX_WORD_CHARS: usize = 32;
/// Phrases are runs of this many words.
const PHRASE_WORDS: std::ops::RangeInclusive<usize> = 3..=6;
/// Sentences outside this many words aren't kept as sentences.
const SENTENCE_WORDS: std::ops::RangeInclusive<usize> = 2..=14;
/// A sentence longer than this is counted and a new one started.
const MAX_BUFFER_CHARS: usize = 600;
/// Gaps between keystrokes shorter than this count as time spent typing.
const ACTIVE_GAP_MS: u32 = 5_000;
/// A sentence left alone this long is counted.
const IDLE_COMMIT: Duration = Duration::from_secs(10);
/// After a letter key is held down until it repeats (walking in a game, not typing), keys in
/// that app aren't read as text until it has gone this long without another.
const GAME_QUIET_MS: u32 = 15_000;

// Each table is pruned back to three quarters of its cap, dropping the rarest entries.
const CAP_WORDS: usize = 30_000;
const CAP_PAIRS: usize = 80_000;
const CAP_PHRASES: usize = 80_000;
const CAP_SENTENCES: usize = 20_000;

const TOP_WORDS: usize = 10;
const TOP_NEXT: usize = 5;
const TOP_PHRASES: usize = 4;
const TOP_SENTENCES: usize = 4;
const CHAIN_LEN: usize = 6;

/// One key press, read as an edit to the text being typed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Edit {
    /// Printable characters (usually one; more after a dead key or an IME commit).
    Text(String),
    /// Backspace.
    Back,
    /// Ctrl+Backspace: deletes the word before the cursor.
    WordBack,
    /// The cursor may have moved or the text changed in ways we can't follow (a click, an
    /// arrow key, a shortcut): count what was typed and start over.
    Break,
    /// Enter: the end of a line or message.
    End,
}

/// An [`Edit`] with where and when it happened.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Typed {
    pub edit: Edit,
    /// The process and focused control typed into; a change ends the sentence.
    pub context: (u32, usize),
    /// The hook's millisecond clock (wraps).
    pub time_ms: u32,
    /// A password field, keypulse itself, or an excluded app: drop it and what came before.
    pub private: bool,
    /// An auto-repeat: the key has been held down past the repeat delay.
    pub held: bool,
}

/// Words and phrases never to show or count, such as one from a password. The list would give
/// that away, so it's kept in the OS credential store rather than in a file, has no `Debug`, and
/// the window only ever says how many there are.
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hidden(Vec<String>);

impl Hidden {
    /// `typed` as an entry for the list, or `None` when it holds something that's never counted
    /// anyway (digits, symbols, lone letters).
    pub fn entry(typed: &str) -> Option<String> {
        let words: Option<Vec<String>> =
            typed.split_whitespace().map(|raw| word(raw.trim_start_matches(PROSE_OPEN).trim_end_matches(PROSE_CLOSE))).collect();
        words.map(|w| spaced(&w.join(" "))).filter(|e| !e.is_empty())
    }

    /// Adds an [`entry`](Self::entry); `false` if it was already there.
    pub fn add(&mut self, entry: String) -> bool {
        let new = !self.0.contains(&entry);
        if new {
            self.0.push(entry);
        }
        new
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Whether `text` (words joined by spaces, as counted) holds a hidden word or phrase, also as
    /// part of a hyphenated word.
    fn covers(&self, text: &str) -> bool {
        if self.is_empty() {
            return false;
        }
        let text = format!(" {} ", spaced(text));
        self.0.iter().any(|entry| text.contains(&format!(" {entry} ")))
    }
}

/// `text` with hyphenated words split up, one space between words.
fn spaced(text: &str) -> String {
    text.split([' ', '-']).filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" ")
}

/// Everything Advanced Tracking has counted: the contents of `words.json`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WordStats {
    /// When counting started, or the data was last cleared (Unix ms).
    pub since: i64,
    pub words_total: u64,
    pub sentences_total: u64,
    /// Characters typed, before corrections.
    pub chars: u64,
    pub backspaces: u64,
    /// Time spent typing: the sum of gaps under five seconds between keystrokes.
    pub active_ms: u64,
    /// Times each word was typed, lower case.
    pub words: BTreeMap<String, u64>,
    /// Times each word followed another, as `"first second"`. This is the word map.
    pub pairs: BTreeMap<String, u64>,
    /// Runs of three to six words, as typed within a sentence.
    pub phrases: BTreeMap<String, u64>,
    /// Whole sentences of two to fourteen words.
    pub sentences: BTreeMap<String, u64>,
}

impl WordStats {
    pub fn new(since: i64) -> Self {
        Self { since, ..Self::default() }
    }

    /// Counts a finished stretch of typed text, leaving out sentences that hold a `hidden` word.
    pub fn record(&mut self, text: &str, hidden: &Hidden) {
        // The sentence so far, in runs of words with nothing uncounted between them.
        let mut runs: Vec<Vec<String>> = vec![Vec::new()];
        let mut clean = true;
        for raw in text.split_whitespace() {
            let core = raw.trim_start_matches(PROSE_OPEN).trim_end_matches(PROSE_CLOSE);
            match word(core) {
                Some(w) => runs.last_mut().expect("runs is never empty").push(w),
                None => {
                    // Digits, symbols, emails, URLs: never counted, and phrases don't span them.
                    runs.push(Vec::new());
                    // A lone dash or ellipsis is punctuation; anything with letters or digits
                    // in it isn't prose.
                    if core.chars().any(char::is_alphanumeric) {
                        clean = false;
                    }
                }
            }
            let tail = raw.trim_end_matches(['"', '\'', ')', ']', '’', '”']);
            if tail.ends_with(['.', '!', '?', '…']) {
                self.count_sentence(&runs, clean, hidden);
                runs = vec![Vec::new()];
                clean = true;
            } else if tail.ends_with([';', ':']) || core.is_empty() {
                runs.push(Vec::new());
            }
        }
        self.count_sentence(&runs, clean, hidden);
        prune(&mut self.words, CAP_WORDS);
        prune(&mut self.pairs, CAP_PAIRS);
        prune(&mut self.phrases, CAP_PHRASES);
        prune(&mut self.sentences, CAP_SENTENCES);
    }

    /// `clean`: nothing but words and punctuation was in it, so it can be kept whole.
    fn count_sentence(&mut self, runs: &[Vec<String>], clean: bool, hidden: &Hidden) {
        let sentence = runs.concat();
        let whole = sentence.join(" ");
        if sentence.is_empty() || hidden.covers(&whole) {
            return;
        }
        self.sentences_total += 1;
        self.words_total += sentence.len() as u64;
        for w in &sentence {
            *self.words.entry(w.clone()).or_default() += 1;
        }
        for run in runs {
            for pair in run.windows(2) {
                *self.pairs.entry(pair.join(" ")).or_default() += 1;
            }
            for n in PHRASE_WORDS {
                for phrase in run.windows(n) {
                    *self.phrases.entry(phrase.join(" ")).or_default() += 1;
                }
            }
        }
        if clean && SENTENCE_WORDS.contains(&sentence.len()) {
            *self.sentences.entry(whole).or_default() += 1;
        }
    }

    /// Takes out everything holding a `hidden` word, and what the sentences holding one added to
    /// the other counts: their remaining words would still give most of a password away. Kept
    /// sentences don't say where a `;` or `:` was, so a pair or phrase across one, which was never
    /// counted there, loses a count it got elsewhere. Whether anything was taken out.
    pub fn forget(&mut self, hidden: &Hidden) -> bool {
        if hidden.is_empty() {
            return false;
        }
        let words_before: u64 = self.words.values().sum();
        let entries = |s: &Self| s.words.len() + s.pairs.len() + s.phrases.len() + s.sentences.len();
        let entries_before = entries(self);
        let gone: Vec<(String, u64)> = self.sentences.iter().filter(|(k, _)| hidden.covers(k)).map(|(k, &c)| (k.clone(), c)).collect();
        for (sentence, count) in &gone {
            self.sentences_total = self.sentences_total.saturating_sub(*count);
            let words: Vec<&str> = sentence.split(' ').collect();
            for w in &words {
                take(&mut self.words, w, *count);
            }
            for pair in words.windows(2) {
                take(&mut self.pairs, &pair.join(" "), *count);
            }
            for n in PHRASE_WORDS {
                for phrase in words.windows(n) {
                    take(&mut self.phrases, &phrase.join(" "), *count);
                }
            }
        }
        for table in [&mut self.words, &mut self.pairs, &mut self.phrases, &mut self.sentences] {
            table.retain(|k, _| !hidden.covers(k));
        }
        self.words_total = self.words_total.saturating_sub(words_before - self.words.values().sum::<u64>());
        entries(self) != entries_before
    }

    /// Forgets lone letters counted before they stopped being words, along with the pairs,
    /// phrases and sentences holding them. Whether anything was dropped.
    pub fn drop_non_words(&mut self) -> bool {
        // Only single characters: some saved words wouldn't pass [`word`] again once lower-cased
        // ("i̇stanbul" carries a combining dot).
        let is_word = |w: &str| w.chars().nth(1).is_some() || word(w).is_some();
        let before: u64 = self.words.values().sum();
        self.words.retain(|w, _| is_word(w));
        self.words_total = self.words_total.saturating_sub(before - self.words.values().sum::<u64>());
        for table in [&mut self.pairs, &mut self.phrases, &mut self.sentences] {
            table.retain(|k, _| k.split(' ').all(is_word));
        }
        before != self.words.values().sum::<u64>()
    }

    /// The words typed most often after `word`.
    pub fn next_words(&self, word: &str, n: usize) -> Vec<(String, u64)> {
        let prefix = format!("{word} ");
        let followers = self
            .pairs
            .range(prefix.clone()..)
            .take_while(|(k, _)| k.starts_with(&prefix))
            .map(|(k, &c)| (&k[prefix.len()..], c));
        top(followers, n)
    }

    /// Starting from `word`, the most likely word after each word in turn, up to `len` words
    /// long, never revisiting a word.
    pub fn chain(&self, word: &str, len: usize) -> Vec<String> {
        let mut chain = vec![word.to_owned()];
        while chain.len() < len {
            let last = chain.last().expect("chain starts non-empty");
            let next = self.next_words(last, 8).into_iter().map(|(w, _)| w).find(|w| !chain.contains(w));
            match next {
                Some(w) => chain.push(w),
                None => break,
            }
        }
        chain
    }

    /// What the Words page shows.
    pub fn view(&self) -> WordView {
        let top_words = top(self.words.iter().map(|(k, &c)| (k.as_str(), c)), TOP_WORDS);
        let sentences = distinct(&self.sentences, TOP_SENTENCES, &[], false);
        // Phrases that are just part of a repeated sentence add nothing to it.
        let repeated: Vec<(&str, u64)> = self.sentences.iter().filter(|(_, c)| **c >= 2).map(|(k, &c)| (k.as_str(), c)).collect();
        let maps = top_words
            .into_iter()
            .map(|(word, count)| WordMap {
                next: self.next_words(&word, TOP_NEXT),
                chain: self.chain(&word, CHAIN_LEN),
                word,
                count,
            })
            .collect();
        WordView {
            words_total: self.words_total,
            unique: self.words.len() as u64,
            chars: self.chars,
            backspaces: self.backspaces,
            active_ms: self.active_ms,
            since: self.since,
            maps,
            phrases: distinct(&self.phrases, TOP_PHRASES, &repeated, true),
            sentences,
        }
    }
}

/// `core` as a counted word: letters, with apostrophes or hyphens inside, lower case. One starting
/// with a hyphen is a command's option (`--release`). A lone
/// letter isn't a word (game keys, shortcuts typed into a text field), apart from "a" and "I",
/// or a character from a script without capitals, where one character is often a word.
fn word(core: &str) -> Option<String> {
    let mut letters = core.chars().filter(|c| c.is_alphabetic());
    let ok = match (letters.next(), letters.next()) {
        (None, _) => false,
        (Some(c), None) => matches!(c, 'a' | 'A' | 'i' | 'I') || !(c.is_lowercase() || c.is_uppercase()),
        _ => true,
    } && !core.starts_with('-')
        && core.chars().count() <= MAX_WORD_CHARS
        && core.chars().all(|c| c.is_alphabetic() || matches!(c, '\'' | '’' | '-'));
    ok.then(|| core.to_lowercase().replace('’', "'"))
}

/// Lowers `key`'s count by `n`, dropping it at zero.
fn take(map: &mut BTreeMap<String, u64>, key: &str, n: u64) {
    if let Some(count) = map.get_mut(key) {
        *count = count.saturating_sub(n);
        if *count == 0 {
            map.remove(key);
        }
    }
}

/// The `n` entries with the highest counts, ties alphabetically.
fn top<'a>(entries: impl Iterator<Item = (&'a str, u64)>, n: usize) -> Vec<(String, u64)> {
    let mut all: Vec<(&str, u64)> = entries.collect();
    let by_count = |a: &(&str, u64), b: &(&str, u64)| b.1.cmp(&a.1).then_with(|| a.0.cmp(b.0));
    if all.len() > n {
        all.select_nth_unstable_by(n, by_count);
        all.truncate(n);
    }
    all.sort_unstable_by(by_count);
    all.into_iter().map(|(k, c)| (k.to_owned(), c)).collect()
}

/// The most frequent entries typed at least twice, skipping any that only echo another about as
/// often: one sitting inside a longer one already chosen or in `inside_of` ("know what to do"
/// under "i don't know what to do"), or, with `overlaps`, one extending one already chosen or
/// sharing two or more words with its end or start (the sliding windows of a longer stretch).
fn distinct(map: &BTreeMap<String, u64>, n: usize, inside_of: &[(&str, u64)], overlaps: bool) -> Vec<(String, u64)> {
    /// Candidates looked at before giving up; a list that is mostly echoes stays short.
    const LOOK_AT: usize = 2_000;
    let mut candidates: Vec<(&str, u64)> = map.iter().filter(|(_, c)| **c >= 2).map(|(k, &c)| (k.as_str(), c)).collect();
    candidates.sort_unstable_by(|a, b| {
        b.1.cmp(&a.1).then_with(|| b.0.split(' ').count().cmp(&a.0.split(' ').count())).then_with(|| a.0.cmp(b.0))
    });
    let mut out: Vec<(String, u64)> = Vec::new();
    for &(phrase, count) in candidates.iter().take(LOOK_AT) {
        let padded = format!(" {phrase} ");
        let words: Vec<&str> = phrase.split(' ').collect();
        // Typed inside `kept` nearly every time it was typed.
        let inside = |kept: &str, k: u64| count * 3 <= k * 4 && format!(" {kept} ").contains(&padded);
        // About as often as `kept`, and either holds the other ("let me know" and "let me know
        // if") or they overlap end to start by two words or more.
        let near = |kept: &str, k: u64| {
            let similar = count * 4 >= k * 3 && k * 4 >= count * 3;
            let kept_words: Vec<&str> = kept.split(' ').collect();
            similar
                && (format!(" {phrase} ").contains(&format!(" {kept} "))
                    || (2..words.len().min(kept_words.len()))
                        .any(|j| words[..j] == kept_words[kept_words.len() - j..] || kept_words[..j] == words[words.len() - j..]))
        };
        let echo = inside_of.iter().any(|&(kept, k)| inside(kept, k))
            || out.iter().any(|(kept, k)| inside(kept, *k) || overlaps && near(kept, *k));
        if echo {
            continue;
        }
        out.push((phrase.to_owned(), count));
        if out.len() == n {
            break;
        }
    }
    out
}

/// Drops the rarest entries once `map` grows past `cap`, keeping three quarters of it.
fn prune(map: &mut BTreeMap<String, u64>, cap: usize) {
    if map.len() <= cap {
        return;
    }
    let keep = cap * 3 / 4;
    let cut = map.len() - keep;
    let mut counts: Vec<u64> = map.values().copied().collect();
    let threshold = *counts.select_nth_unstable(cut - 1).1;
    let below = counts.iter().filter(|&&c| c < threshold).count();
    let mut at_threshold = cut - below;
    map.retain(|_, c| {
        if *c < threshold {
            false
        } else if *c == threshold && at_threshold > 0 {
            at_threshold -= 1;
            false
        } else {
            true
        }
    });
}

/// One of the most-typed words, with what tends to come after it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WordMap {
    pub word: String,
    pub count: u64,
    /// The words typed most often right after it.
    pub next: Vec<(String, u64)>,
    /// The most likely run of words starting with it.
    pub chain: Vec<String>,
}

/// What the Words page shows.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WordView {
    pub words_total: u64,
    pub unique: u64,
    pub chars: u64,
    pub backspaces: u64,
    pub active_ms: u64,
    pub since: i64,
    /// The most-typed words, most first.
    pub maps: Vec<WordMap>,
    pub phrases: Vec<(String, u64)>,
    pub sentences: Vec<(String, u64)>,
}

impl WordView {
    /// Typing speed while typing, in words per minute (five characters to a word).
    pub fn wpm(&self) -> Option<u64> {
        (self.active_ms >= 60_000).then(|| (self.chars as f64 / 5.0 / (self.active_ms as f64 / 60_000.0)).round() as u64)
    }

    /// Share of keystrokes that weren't corrections, as a whole percentage.
    pub fn accuracy(&self) -> Option<u64> {
        let total = self.chars + self.backspaces;
        (total >= 100).then(|| (self.chars as f64 * 100.0 / total as f64).round() as u64)
    }

    /// Made-up data for headless renders (`--scene words`).
    pub fn demo() -> Self {
        let mut stats = WordStats::new(0);
        let lines = [
            ("i think we should ship it today.", 14),
            ("i don't know what to do about the build.", 9),
            ("sounds good to me!", 12),
            ("can you take a look at the pr when you get a chance?", 7),
            ("thanks for the review.", 10),
            ("i think the test is flaky.", 6),
            ("let me know if you need anything else.", 8),
            ("the build is green now.", 5),
            ("i'm going to grab lunch.", 4),
            ("that makes sense to me.", 6),
            ("i think it's fine.", 5),
            ("we should probably add a test for that.", 3),
            ("let me know if it breaks again.", 5),
            ("let me know when it's merged.", 4),
            ("i think we should wait until monday.", 4),
            ("can you take a look at the logs?", 3),
        ];
        for (line, times) in lines {
            for _ in 0..times {
                stats.record(line, &Hidden::default());
            }
        }
        stats.chars = 3_480;
        stats.backspaces = 212;
        stats.active_ms = 12 * 60_000;
        stats.view()
    }
}

/// Turns [`Typed`] edits into finished text and counts it.
pub struct Collector {
    pub stats: WordStats,
    /// Never counted.
    pub hidden: Hidden,
    /// The last word hidden couldn't be saved, so it's only hidden until keypulse closes.
    hidden_unsaved: bool,
    buffer: String,
    context: Option<(u32, usize)>,
    last_ms: Option<u32>,
    /// Changed since the last save.
    pub dirty: bool,
    /// When to save next, if there's anything to.
    save_at: Instant,
    /// Bumped whenever the counts change, so the view is only rebuilt when it might differ.
    pub version: u64,
    /// Dropping the rest of an over-long token, up to the next space.
    skipping: bool,
    /// The process a letter key was last held down in, and when: a game, most likely.
    game: Option<(u32, u32)>,
}

impl Collector {
    pub fn new(stats: WordStats) -> Self {
        Self { stats, hidden: Hidden::default(), hidden_unsaved: false, buffer: String::new(), context: None, last_ms: None, dirty: false, save_at: Instant::now() + SAVE_COUNTS_EVERY, version: 0, skipping: false, game: None }
    }

    pub fn feed(&mut self, typed: Typed) {
        if self.context != Some(typed.context) {
            self.commit();
            self.context = Some(typed.context);
            self.last_ms = None;
            self.skipping = false;
        }
        if typed.private {
            // Whatever was typed here belongs to the private field too; let it all go.
            self.buffer.clear();
            self.last_ms = None;
            return;
        }
        // Nobody holds a letter down in prose, but games do (W to walk). The keys typed here
        // since the last break were likely game keys too.
        if typed.held && matches!(&typed.edit, Edit::Text(t) if t.chars().any(char::is_alphabetic)) {
            self.game = Some((typed.context.0, typed.time_ms));
        }
        if let Some((pid, at)) = self.game
            && pid == typed.context.0
            && typed.time_ms.wrapping_sub(at) < GAME_QUIET_MS
        {
            self.buffer.clear();
            self.last_ms = None;
            self.skipping = false;
            return;
        }
        if let Some(last) = self.last_ms {
            let gap = typed.time_ms.wrapping_sub(last);
            if gap < ACTIVE_GAP_MS {
                self.stats.active_ms += gap as u64;
            }
        }
        self.last_ms = Some(typed.time_ms);
        self.dirty = true;
        match typed.edit {
            Edit::Text(mut text) => {
                self.stats.chars += text.chars().count() as u64;
                if self.skipping {
                    let Some(at) = text.find(char::is_whitespace) else { return };
                    text.drain(..at);
                    self.skipping = false;
                }
                let ends_sentence = self.buffer.trim_end_matches(['"', '\'', ')', '’', '”']).ends_with(['.', '!', '?', '…']);
                if ends_sentence && text.starts_with(char::is_whitespace) {
                    self.commit();
                } else {
                    self.buffer.push_str(&text);
                    if self.buffer.len() > MAX_BUFFER_CHARS {
                        // Count up to the last space and keep the word being typed. A run
                        // this long with no space isn't prose: drop it.
                        let rest = match self.buffer.rfind(char::is_whitespace) {
                            Some(at) => self.buffer.split_off(at),
                            None => String::new(),
                        };
                        if rest.is_empty() {
                            self.buffer.clear();
                            self.skipping = true;
                        }
                        self.commit();
                        self.buffer = rest.trim_start().to_owned();
                    }
                }
            }
            Edit::Back => {
                self.stats.backspaces += 1;
                self.buffer.pop();
            }
            Edit::WordBack => {
                self.stats.backspaces += 1;
                let kept = self.buffer.trim_end().trim_end_matches(|c: char| !c.is_whitespace()).len();
                self.buffer.truncate(kept);
            }
            Edit::Break | Edit::End => {
                self.skipping = false;
                self.commit();
            }
        }
    }

    /// Counts the text typed so far and starts a new sentence.
    pub fn commit(&mut self) {
        if self.buffer.trim().is_empty() {
            self.buffer.clear();
            return;
        }
        let text = std::mem::take(&mut self.buffer);
        self.stats.record(&text, &self.hidden);
        self.dirty = true;
        self.version += 1;
    }

    /// The counts with the text typed so far in them, as [`Self::commit`] would leave them, for a
    /// save that may be the last. The sentence itself carries on, in case it isn't.
    fn if_ended_here(&self) -> WordStats {
        let mut stats = self.stats.clone();
        if !self.buffer.trim().is_empty() {
            stats.record(&self.buffer, &self.hidden);
        }
        stats
    }

    /// Saves for a sign-out that may yet be cancelled ([`Self::if_ended_here`]).
    fn save_as_if_ended(&mut self, store: &Store) {
        let saved = store.save_words(&self.if_ended_here());
        // A sentence still being typed is only counted in the file so far: the next save puts that
        // right if keypulse carries on. Soon, but not before Windows has had time to end it.
        self.dirty = !saved || !self.buffer.is_empty();
        self.save_at = Instant::now() + CORRECT_AFTER;
    }

    /// The regular save.
    fn save_if_due(&mut self, store: &Store) {
        if self.dirty && Instant::now() >= self.save_at {
            self.save_now(store);
        }
    }

    /// Saves the counts, or tries again soon if they can't be.
    fn save_now(&mut self, store: &Store) {
        self.dirty = !store.save_words(&self.stats);
        self.save_at = Instant::now() + if self.dirty { CORRECT_AFTER } else { SAVE_COUNTS_EVERY };
    }

    /// Swaps in the hidden list, and forgets what was counted of it. The file follows next tick.
    fn set_hidden(&mut self, hidden: Hidden) {
        self.hidden = hidden;
        // In case keypulse closed between saving the list and the counts.
        if self.stats.forget(&self.hidden) {
            self.version += 1;
            self.dirty = true;
            self.save_at = Instant::now();
        }
    }

    /// Forgets the sentence in progress without counting it.
    pub fn discard(&mut self) {
        self.buffer.clear();
        self.skipping = false;
        self.context = None;
        self.last_ms = None;
    }

    /// Hides `entry` and saves the list with `save`, or says why it couldn't be. `None` if it was
    /// already hidden, and saved.
    fn hide(&mut self, entry: String, save: impl FnOnce(&Hidden) -> Result<(), String>) -> Option<Result<(), String>> {
        if !self.hidden.add(entry) && !self.hidden_unsaved {
            return None;
        }
        let saved = save(&self.hidden);
        self.hidden_unsaved = saved.is_err();
        Some(saved)
    }

    pub fn clear(&mut self) {
        self.discard();
        self.stats = WordStats::new(now_ms());
        self.dirty = true;
        self.version += 1;
    }

    /// Swaps in the counts of a backup, less the hidden words, once the sync thread has replaced
    /// the files. Whether it did; if not, nothing changes.
    fn swap(&mut self, restore: Restore) -> bool {
        let mut new = restore.stats;
        new.drop_non_words();
        new.forget(&self.hidden);
        let swap = Swap { old: self.stats.clone(), new: new.clone() };
        let done = restore.ready.send(Ok(swap)).is_ok() && restore.done.recv().is_ok();
        if done {
            self.stats = new;
            self.dirty = true;
            self.version += 1;
        }
        done
    }
}

pub enum Command {
    /// Forget every word, phrase and sentence counted so far.
    Clear,
    /// Never show or count this [`Hidden::entry`] again, and forget where it was counted.
    Hide(String),
    /// Empty the hidden list, so those words count again from now on.
    UnhideAll,
    /// Reply with the counts, for a backup.
    Copy(Sender<Result<WordStats, String>>),
    /// Swap in the counts of a backup, in step with the sync thread, which restores the rest.
    Restore(Restore),
    /// Save, reply and carry on; sent when Windows is about to end the session, which may yet be
    /// cancelled.
    Save(Sender<()>),
    /// Save, reply and stop; sent on quit.
    Shutdown(Sender<()>),
}

/// The words thread's side of a restore. It says what there is and waits, so that nothing here is
/// counted or saved while the sync thread replaces `words.json` with the other files.
pub struct Restore {
    pub stats: WordStats,
    pub ready: Sender<Result<Swap, String>>,
    /// Hears once the files are replaced. Closed without a word, nothing changed.
    pub done: Receiver<()>,
}

/// The counts going out and coming in, both without the words hidden here.
pub struct Swap {
    pub old: WordStats,
    pub new: WordStats,
}

/// The sync thread's ends of a [`Restore`].
pub struct RestoreEnds {
    pub ready: Receiver<Result<Swap, String>>,
    pub done: Sender<()>,
}

/// Both sides of restoring `stats`.
pub fn restore(stats: WordStats) -> (Restore, RestoreEnds) {
    let (ready_tx, ready_rx) = std::sync::mpsc::channel();
    let (done_tx, done_rx) = std::sync::mpsc::channel();
    (Restore { stats, ready: ready_tx, done: done_rx }, RestoreEnds { ready: ready_rx, done: done_tx })
}

const HIDDEN_UNREADABLE: &str = "The words you've hidden can't be read, so they can't be left out.";

const TICK: Duration = Duration::from_millis(200);
/// How often the counts are saved while they change. The file can be 2 MB or more, rewritten whole.
const SAVE_COUNTS_EVERY: Duration = Duration::from_secs(5 * 60);
/// How soon a save for a sign-out is put right, if the sign-out was cancelled, or one that failed
/// is tried again.
const CORRECT_AFTER: Duration = Duration::from_secs(30);
/// How often to try reading the hidden list again, after it couldn't be.
const UNLOCK_EVERY: Duration = Duration::from_secs(30);
const PUBLISH_EVERY: Duration = Duration::from_secs(1);

/// Starts the thread that reads keystrokes back into text and counts it.
pub fn spawn(
    shared: Arc<Shared>,
    store: Store,
    handle: AppHandle<State>,
    events: Receiver<TextEvent>,
    commands: Receiver<Command>,
) {
    std::thread::Builder::new()
        .name("keypulse-words".into())
        .spawn(move || run(shared, store, handle, events, commands))
        .expect("spawn words thread");
}

fn run(shared: Arc<Shared>, store: Store, handle: AppHandle<State>, events: Receiver<TextEvent>, commands: Receiver<Command>) {
    let mut stats = store.load_words().unwrap_or_else(|| WordStats::new(now_ms()));
    let cleaned = stats.drop_non_words();
    let mut collector = Collector::new(stats);
    collector.dirty = cleaned;
    // Until the hidden list can be read, nothing is counted or shown: it might be hidden.
    let tried = (!load_hidden(&store, &mut collector, &handle)).then(Instant::now);
    serve(shared, store, handle, events, commands, collector, tried);
}

/// Counts and carries out commands, until told to shut down. `tried`: when the hidden list was
/// last tried, if it couldn't be read yet.
fn serve(shared: Arc<Shared>, store: Store, handle: AppHandle<State>, events: Receiver<TextEvent>, commands: Receiver<Command>, mut collector: Collector, tried: Option<Instant>) {
    let mut locked = tried.is_some();
    let mut last_unlock = tried.unwrap_or_else(Instant::now);
    let own_pid = std::process::id();
    // The app last typed in, by process and focused control. Only the last, as Windows reuses
    // process ids: one remembered for longer could name an excluded app as something else.
    let mut typed_in: Option<((u32, usize), String)> = None;
    let mut last_event = Instant::now();
    let mut seen_toggles = shared.advanced_toggles.load(Relaxed);
    let mut window = Window::default();
    loop {
        let received = events.recv_timeout(TICK);
        // Turned off, even briefly: whatever was being typed goes unrecorded. Checked before
        // anything below can commit, and on every tick, because the hook stops sending as soon
        // as the switch flips. The switch waits for this lock, so it can't flip between this
        // check and a commit below.
        let switch = shared.advanced_switch.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let toggles = shared.advanced_toggles.load(Relaxed);
        if locked && last_unlock.elapsed() >= UNLOCK_EVERY {
            last_unlock = Instant::now();
            locked = !load_hidden(&store, &mut collector, &handle);
        }
        if locked || !shared.advanced.load(Relaxed) || toggles != seen_toggles {
            seen_toggles = toggles;
            collector.discard();
        }
        match received {
            Ok(event) => {
                if locked || !shared.advanced.load(Relaxed) || event.generation() != seen_toggles {
                    // Off, the hidden list is unknown, or typed before tracking was last switched: never counted.
                    collector.discard();
                } else if let Some((edit, stroke)) = input::interpret(&event) {
                    let private = match stroke {
                        Some(s) => {
                            let at = (s.pid, s.focus);
                            if typed_in.as_ref().is_none_or(|(last, _)| *last != at) {
                                typed_in = Some((at, input::typed_app(s.pid, s.focus).unwrap_or_else(|| input::UNKNOWN_APP.into())));
                            }
                            s.pid == own_pid
                                || typed_in.as_ref().is_some_and(|(_, app)| shared.excludes(app))
                                || input::is_password_field(s.focus)
                        }
                        None => false,
                    };
                    let context = stroke.map_or_else(|| collector.context.unwrap_or_default(), |s| (s.pid, s.focus));
                    let time_ms = stroke.map_or_else(|| collector.last_ms.unwrap_or_default(), |s| s.time_ms);
                    let held = stroke.is_some_and(|s| s.repeat);
                    collector.feed(Typed { edit, context, time_ms, private, held });
                    last_event = Instant::now();
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => {
                if shared.advanced.load(Relaxed) {
                    collector.commit();
                }
                store.save_words(&collector.stats);
                return;
            }
        }
        let mut restoring = None;
        while let Ok(command) = commands.try_recv() {
            match command {
                Command::Clear => {
                    // Keys typed before the clear mustn't count after it.
                    while events.try_recv().is_ok() {}
                    collector.clear();
                    collector.save_now(&store);
                    store.remove_unreadable_words();
                    store.edit_before_restore(|copy| copy.words = None);
                }
                Command::Hide(entry) => {
                    if locked {
                        locked = !load_hidden(&store, &mut collector, &handle);
                    }
                    let message = if locked {
                        // Saving now would replace the words already hidden.
                        "Couldn't hide it: the words hidden so far can't be read.".to_owned()
                    } else if let Some(saved) = collector.hide(entry, |hidden| store.save_hidden(hidden)) {
                        let found = collector.stats.forget(&collector.hidden);
                        collector.save_now(&store);
                        store.remove_unreadable_words();
                        store.edit_before_restore(|copy| {
                            if let Some(words) = &mut copy.words {
                                words.forget(&collector.hidden);
                            }
                        });
                        collector.version += 1;
                        window.at = None;
                        match saved {
                            Err(err) => format!("Hidden only until keypulse closes. {err}"),
                            Ok(()) if found => "Hidden, and removed from what was counted.".to_owned(),
                            Ok(()) => "Hidden. It hadn't been counted so far; check the spelling if you saw it here.".to_owned(),
                        }
                    } else {
                        "That was already hidden.".to_owned()
                    };
                    let count = collector.hidden.len();
                    handle.update(move |s, _| {
                        s.hide.count = count;
                        s.hide.message = Some(message);
                    });
                }
                Command::UnhideAll => {
                    let result = store.save_hidden(&Hidden::default());
                    if result.is_ok() {
                        collector.hidden = Hidden::default();
                        collector.hidden_unsaved = false;
                        locked = false;
                    }
                    let count = collector.hidden.len();
                    handle.update(move |s, _| {
                        s.hide.count = count;
                        s.hide.locked &= result.is_err();
                        s.hide.message = Some(result.err().unwrap_or_else(|| "Nothing is hidden now. Those words count again from here on.".into()));
                    });
                }
                Command::Copy(reply) => {
                    let _ = reply.send(if locked { Err(HIDDEN_UNREADABLE.into()) } else { Ok(collector.stats.clone()) });
                }
                Command::Restore(restore) if locked => _ = restore.ready.send(Err(HIDDEN_UNREADABLE.into())),
                Command::Restore(restore) => {
                    collector.commit();
                    restoring = Some(restore);
                }
                Command::Save(done) => {
                    collector.save_as_if_ended(&store);
                    let _ = done.send(());
                }
                Command::Shutdown(done) => {
                    collector.commit();
                    store.save_words(&collector.stats);
                    let _ = done.send(());
                    return;
                }
            }
        }
        if last_event.elapsed() >= IDLE_COMMIT {
            collector.commit();
        }
        drop(switch);
        // Without the switch, or flipping it would hold the window up until this is done.
        if let Some(restore) = restoring
            && collector.swap(restore)
        {
            window.at = None;
        }
        collector.save_if_due(&store);
        // Typing speed and accuracy change with every key, but only need refreshing with the
        // counts.
        if !locked && window.due(collector.version, shared.showings.load(Relaxed)) {
            let view = collector.stats.view();
            handle.update(move |s, _| s.words = view);
        }
    }
}

/// What the window was last given.
#[derive(Default)]
struct Window {
    version: Option<u64>,
    /// [`Shared::showings`] by then.
    showings: u64,
    at: Option<Instant>,
}

impl Window {
    /// Whether to hand it the counts now, at most once a second. A showing that comes too soon counts later.
    fn due(&mut self, version: u64, showings: u64) -> bool {
        if self.version == Some(version) {
            self.showings = showings; // it has the latest
            return false;
        }
        let due = self.showings != showings && self.at.is_none_or(|t| t.elapsed() >= PUBLISH_EVERY);
        if due {
            *self = Self { version: Some(version), showings, at: Some(Instant::now()) };
        }
        due
    }
}

/// Reads the hidden list and tells the window how long it is, or that it couldn't be read.
/// Whether it could.
fn load_hidden(store: &Store, collector: &mut Collector, handle: &AppHandle<State>) -> bool {
    let loaded = store.load_hidden();
    let ok = loaded.is_ok();
    match loaded {
        Ok(hidden) => collector.set_hidden(hidden),
        Err(err) => eprintln!("keypulse: {err}"),
    }
    let count = collector.hidden.len();
    handle.update(move |s, _| {
        s.hide.count = count;
        s.hide.locked = !ok;
    });
    ok
}

#[cfg(test)]
mod tests {
    use super::*;

    impl WordStats {
        fn count(&mut self, text: &str) {
            self.record(text, &Hidden::default());
        }
    }

    fn hiding(entries: &[&str]) -> Hidden {
        let mut hidden = Hidden::default();
        for entry in entries {
            hidden.add(Hidden::entry(entry).expect("made of words"));
        }
        hidden
    }

    #[test]
    fn hidden_entries_are_words() {
        assert_eq!(Hidden::entry(" Horse "), Some("horse".into()));
        assert_eq!(Hidden::entry("Correct-Horse  battery."), Some("correct horse battery".into()));
        for never_counted in ["", "  ", "hunter2", "the hunter2", "x", "a@b"] {
            assert_eq!(Hidden::entry(never_counted), None, "{never_counted:?}");
        }
        let mut hidden = hiding(&["horse"]);
        assert!(!hidden.add("horse".into()));
        assert_eq!(hidden.len(), 1);
    }

    #[test]
    fn a_word_that_wasnt_saved_can_be_hidden_again() {
        let mut c = Collector::new(WordStats::new(0));
        let horse = || "horse".to_owned();
        assert_eq!(c.hide(horse(), |_| Err("no".into())), Some(Err("no".into())));
        assert_eq!(c.hide(horse(), |hidden| if hidden.len() == 1 { Ok(()) } else { Err("twice".into()) }), Some(Ok(())));
        assert_eq!(c.hide(horse(), |_| unreachable!("it's saved")), None);
    }

    #[test]
    fn hidden_words_match_whole_words() {
        let hidden = hiding(&["horse", "staple gun"]);
        for text in ["horse", "a horse ran", "correct-horse-battery", "my staple gun"] {
            assert!(hidden.covers(text), "{text}");
        }
        for text in ["horses", "seahorse", "staple", "gun staple"] {
            assert!(!hidden.covers(text), "{text}");
        }
        assert!(!Hidden::default().covers("horse"));
    }

    #[test]
    fn sentences_with_a_hidden_word_arent_counted() {
        let mut c = Collector::new(WordStats::new(0));
        c.hidden = hiding(&["horse"]);
        type_text(&mut c, "see you soon. Correct Horse; battery 9 staple");
        c.feed(typed(Edit::End));
        let mut expected = WordStats::new(0);
        expected.count("see you soon");
        expected.chars = c.stats.chars;
        assert_eq!(c.stats, expected);
        // Clearing the counts keeps the list.
        c.clear();
        type_text(&mut c, "horse");
        c.commit();
        assert!(c.stats.words.is_empty());
    }

    #[test]
    fn hiding_a_word_undoes_the_sentences_it_was_in() {
        let mut expected = WordStats::new(0);
        expected.count("the battery is flat");
        let mut s = expected.clone();
        for _ in 0..5 {
            s.count("correct horse battery staple");
        }
        assert!(s.forget(&hiding(&["horse"])));
        assert_eq!(s, expected, "no trace of the rest of the password");
        assert!(!s.forget(&hiding(&["horse"])));

        // Not kept as a sentence, so only what holds the word can go.
        s.count("battery 9 horse staple");
        assert!(s.forget(&hiding(&["horse"])));
        assert!(!serde_json::to_string(&s).unwrap().contains("horse"));
    }

    fn typed(edit: Edit) -> Typed {
        Typed { edit, context: (1, 1), time_ms: 0, private: false, held: false }
    }

    fn type_text(c: &mut Collector, text: &str) {
        for ch in text.chars() {
            c.feed(typed(Edit::Text(ch.to_string())));
        }
    }

    #[test]
    fn words_are_letters_only() {
        assert_eq!(word("Hello"), Some("hello".into()));
        assert_eq!(word("don’t"), Some("don't".into()));
        assert_eq!(word("well-known"), Some("well-known".into()));
        assert_eq!(word("--release"), None);
        assert_eq!(word("hunter2"), None);
        assert_eq!(word("a_b"), None);
        assert_eq!(word(""), None);
        assert_eq!(word(&"a".repeat(40)), None);
        assert_eq!(word("I"), Some("i".into()));
        assert_eq!(word("a"), Some("a".into()));
        for letter in ["s", "w", "e", "Q", "é"] {
            assert_eq!(word(letter), None, "{letter} is a lone letter");
        }
        assert_eq!(word("人"), Some("人".into()), "one character is a word in scripts without capitals");
    }

    #[test]
    fn lone_letters_counted_before_are_dropped() {
        let mut s = WordStats::new(0);
        s.count("i saw a cat");
        let mut old = s.clone();
        old.words.insert("w".into(), 5);
        old.words_total += 5;
        old.pairs.insert("w a".into(), 2);
        old.phrases.insert("s jw qq".into(), 2);
        old.sentences.insert("e e".into(), 3);
        s.count("İstanbul");
        old.count("İstanbul");
        assert!(old.drop_non_words());
        assert_eq!(old, s);
        assert!(!old.drop_non_words());
    }

    #[test]
    fn records_words_pairs_phrases_and_sentences() {
        let mut s = WordStats::new(0);
        s.count("I don't know what to do. Sounds good!");
        assert_eq!(s.words_total, 8);
        assert_eq!(s.words["i"], 1);
        assert_eq!(s.words["don't"], 1);
        assert_eq!(s.pairs["know what"], 1);
        assert!(!s.pairs.contains_key("do sounds"), "pairs don't cross sentences");
        assert_eq!(s.phrases["i don't know what to do"], 1);
        assert_eq!(s.phrases["know what to"], 1);
        assert_eq!(s.sentences["i don't know what to do"], 1);
        assert_eq!(s.sentences["sounds good"], 1);
        assert_eq!(s.sentences_total, 2);
    }

    #[test]
    fn symbols_break_phrases_and_spoil_sentences() {
        let mut s = WordStats::new(0);
        s.count("mail me at someone@example.com tomorrow please");
        assert!(!s.words.keys().any(|w| w.contains('@')));
        assert!(!s.pairs.contains_key("at tomorrow"));
        assert_eq!(s.pairs["tomorrow please"], 1);
        assert!(s.sentences.is_empty(), "a sentence with an address isn't kept whole");
        s.count("hello, world");
        assert_eq!(s.pairs["hello world"], 1, "commas don't break pairs");
        assert_eq!(s.sentences["hello world"], 1);
        s.count("ping @alice with secret$ at /admin or #general");
        for symbolic in ["alice", "secret", "admin", "general"] {
            assert!(!s.words.contains_key(symbolic), "{symbolic} came from a token with a symbol");
        }
        s.count("(quoted) \"words\" - fine...");
        assert_eq!(s.sentences["quoted words fine"], 1, "prose punctuation is trimmed");
    }

    #[test]
    fn backspace_fixes_typos_before_counting() {
        let mut c = Collector::new(WordStats::new(0));
        type_text(&mut c, "teh");
        c.feed(typed(Edit::Back));
        c.feed(typed(Edit::Back));
        type_text(&mut c, "he cat sta");
        c.feed(typed(Edit::WordBack));
        type_text(&mut c, "sat");
        c.feed(typed(Edit::End));
        assert_eq!(c.stats.sentences["the cat sat"], 1);
        assert!(!c.stats.words.contains_key("teh"));
        assert!(!c.stats.words.contains_key("sta"));
        assert_eq!(c.stats.backspaces, 3);
    }

    fn temp_dir() -> std::path::PathBuf {
        std::env::temp_dir().join(format!("keypulse-test-{}", uuid::Uuid::new_v4()))
    }

    /// The thread, with Advanced Tracking on and nothing more typed.
    fn start(store: Store, collector: Collector, tried: Option<Instant>) -> (Sender<Command>, std::thread::JoinHandle<()>) {
        let shared = Arc::new(Shared::default());
        shared.advanced.store(true, Relaxed);
        let app = rune::App::new(rune::AppSpec::<State>::new("test", (100.0, 100.0), || unreachable!(), crate::view::view));
        let handle = app.handle();
        let (commands, received) = std::sync::mpsc::channel();
        let thread = std::thread::spawn(move || {
            let (_events, no_events) = std::sync::mpsc::channel();
            serve(shared, store, handle, no_events, received, collector, tried);
        });
        (commands, thread)
    }

    fn stop(commands: Sender<Command>, thread: std::thread::JoinHandle<()>) {
        let (done, _answer) = std::sync::mpsc::channel();
        commands.send(Command::Shutdown(done)).unwrap();
        thread.join().unwrap();
    }

    fn copy(commands: &Sender<Command>) -> Result<WordStats, String> {
        let (reply, counts) = std::sync::mpsc::channel();
        commands.send(Command::Copy(reply)).unwrap();
        counts.recv_timeout(Duration::from_secs(10)).unwrap()
    }

    #[test]
    fn counts_are_saved_every_five_minutes() {
        let dir = temp_dir();
        let store = Store::at(dir.clone());
        let secs = Duration::from_secs;
        let mut c = Collector::new(WordStats::new(0));
        type_text(&mut c, "all good. ");
        c.save_if_due(&store);
        assert!(store.load_words().is_none(), "not yet");
        // Moved up rather than waited for. Not into the past, which Windows can't count to just after it starts.
        c.save_at = Instant::now();
        c.save_if_due(&store);
        assert_eq!(store.load_words().unwrap(), c.stats);
        assert!(c.save_at > Instant::now() + secs(240) && c.save_at <= Instant::now() + SAVE_COUNTS_EVERY);
        std::fs::remove_file(dir.join("words.json")).unwrap();
        c.save_at = Instant::now();
        c.save_if_due(&store);
        assert!(store.load_words().is_none(), "nothing changed");

        // It can't be written: tried again soon, not in five minutes.
        std::fs::create_dir_all(dir.join("words.json")).unwrap();
        c.dirty = true;
        c.save_if_due(&store);
        assert!(c.dirty && c.save_at <= Instant::now() + secs(30));
        std::fs::remove_dir(dir.join("words.json")).unwrap();

        // Overdue when Windows signs out: the sentence it counts isn't taken out straight away.
        type_text(&mut c, "see you so");
        c.save_as_if_ended(&store);
        c.save_if_due(&store);
        assert_eq!(store.load_words().unwrap().sentences.len(), 2);
        assert!(c.save_at <= Instant::now() + secs(30));
        c.save_at = Instant::now();
        c.save_if_due(&store);
        assert_eq!(store.load_words().unwrap(), c.stats, "put right soon after, as it was cancelled");
        assert_eq!(c.stats.sentences.len(), 1);

        // Hidden before, but still in the counts: gone from the file at once.
        c.set_hidden(hiding(&["good"]));
        c.save_if_due(&store);
        assert!(!store.load_words().unwrap().words.contains_key("good"));

        // Clearing doesn't wait either.
        type_text(&mut c, "on. ");
        assert!(c.save_at > Instant::now() + secs(200));
        let (commands, thread) = start(store.clone(), c, None);
        commands.send(Command::Clear).unwrap();
        copy(&commands).unwrap(); // so it's done
        assert!(store.load_words().unwrap().words.is_empty());
        stop(commands, thread);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn the_window_gets_new_counts_when_its_due_them_and_misses_no_showing() {
        let mut w = Window::default();
        assert!(!w.due(0, 0), "not opened yet");
        assert!(w.due(0, 1) && !w.due(0, 2), "nothing new");
        w.at = Some(Instant::now() - PUBLISH_EVERY);
        assert!(!w.due(1, 2), "typed since, but the window isn't due it");
        assert!(w.due(1, 3));
        assert!(!w.due(2, 4), "too soon");
        w.at = Some(Instant::now() - PUBLISH_EVERY);
        assert!(w.due(2, 4), "and that showing still counts");
    }

    #[test]
    fn an_unreadable_hidden_list_is_tried_again_after_30_seconds() {
        for (waited, readable) in [(20, false), (30, true)] {
            // With no data folder there's no hidden list to read, so trying works.
            let tried = Instant::now() - Duration::from_secs(waited);
            let (commands, thread) = start(Store::open(true), Collector::new(WordStats::new(0)), Some(tried));
            assert_eq!(copy(&commands).is_ok(), readable, "{waited} s");
            stop(commands, thread);
        }
    }

    #[test]
    fn saving_for_a_sign_out_leaves_the_sentence_being_typed() {
        let mut c = Collector::new(WordStats::new(0));
        type_text(&mut c, "all good. see you so");
        assert_eq!(c.if_ended_here().sentences["see you so"], 1);
        type_text(&mut c, "on. ");
        assert_eq!(c.stats.sentences.keys().collect::<Vec<_>>(), ["all good", "see you soon"], "the sign-out was cancelled");
        type_text(&mut c, "bye for now");

        let dir = temp_dir();
        let store = Store::at(dir.clone());
        let (commands, thread) = start(store.clone(), c, None);
        let saved = |command: fn(Sender<()>) -> Command| {
            let (done, answer) = std::sync::mpsc::channel();
            commands.send(command(done)).unwrap();
            answer.recv_timeout(Duration::from_secs(10)).unwrap();
            store.load_words().unwrap()
        };
        let first = saved(Command::Save);
        assert_eq!(first.sentences["bye for now"], 1);
        assert!(!copy(&commands).unwrap().words.contains_key("bye"), "not counted yet");
        assert_eq!(saved(Command::Save), first);
        assert_eq!(saved(Command::Shutdown), first, "counted once, however often it's saved");
        thread.join().unwrap();
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn sentences_end_at_a_full_stop_and_a_space() {
        let mut c = Collector::new(WordStats::new(0));
        type_text(&mut c, "see you soon. ");
        assert_eq!(c.stats.sentences["see you soon"], 1, "counted once the space follows");
        type_text(&mut c, "version 1.2 is out");
        assert!(!c.stats.words.contains_key("is"), "a dot inside a token doesn't end it");
        c.feed(typed(Edit::Break));
        assert_eq!(c.stats.words["is"], 1);
    }

    #[test]
    fn long_runs_split_at_a_space() {
        let mut c = Collector::new(WordStats::new(0));
        let filler = "word ".repeat(MAX_BUFFER_CHARS / 5);
        type_text(&mut c, &filler);
        type_text(&mut c, "elephant");
        c.feed(typed(Edit::End));
        assert_eq!(c.stats.words["elephant"], 1, "the word crossing the cap stays whole");
        assert!(!c.stats.words.keys().any(|w| w != "word" && w != "elephant"), "{:?}", c.stats.words.keys());

        let mut c = Collector::new(WordStats::new(0));
        type_text(&mut c, &"x".repeat(MAX_BUFFER_CHARS + 3));
        c.feed(typed(Edit::Text("xx ok".into())));
        type_text(&mut c, " then");
        c.feed(typed(Edit::End));
        assert_eq!(c.stats.words.keys().collect::<Vec<_>>(), ["ok", "then"], "a run with no space isn't prose");
    }

    #[test]
    fn private_fields_and_context_switches() {
        let mut c = Collector::new(WordStats::new(0));
        type_text(&mut c, "hello there");
        // Focus moves to another field: the first is counted.
        c.feed(Typed { edit: Edit::Text("x".into()), context: (1, 2), time_ms: 0, private: true, held: false });
        assert_eq!(c.stats.pairs["hello there"], 1);
        for ch in "secret".chars() {
            c.feed(Typed { edit: Edit::Text(ch.into()), context: (1, 2), time_ms: 0, private: true, held: false });
        }
        c.feed(Typed { edit: Edit::End, context: (1, 2), time_ms: 0, private: true, held: false });
        c.commit();
        assert!(!c.stats.words.contains_key("secret"));
        assert!(!c.stats.words.contains_key("xsecret"));
    }

    #[test]
    fn keys_held_down_in_a_game_arent_text() {
        let mut c = Collector::new(WordStats::new(0));
        let key = |pid: u32, time_ms: u32, text: &str, held: bool| Typed {
            edit: if text == "\n" { Edit::End } else { Edit::Text(text.into()) },
            context: (pid, 1),
            time_ms,
            private: false,
            held,
        };
        for (t, k, held) in [(0, "q", false), (100, "e", false), (200, "w", false), (700, "w", true), (733, "w", true)] {
            c.feed(key(1, t, k, held));
        }
        for (i, k) in "jw qq\n".chars().enumerate() {
            c.feed(key(1, 2_000 + i as u32 * 100, &k.to_string(), false));
        }
        assert_eq!(c.stats.words_total, 0, "{:?}", c.stats.words);
        // Other apps are read as usual meanwhile, and the game is once it has gone quiet.
        for (i, k) in "hello there\n".chars().enumerate() {
            c.feed(key(2, 3_000 + i as u32 * 100, &k.to_string(), false));
        }
        for (i, k) in "good game\n".chars().enumerate() {
            c.feed(key(1, 20_000 + i as u32 * 100, &k.to_string(), false));
        }
        assert_eq!(c.stats.words.keys().collect::<Vec<_>>(), ["game", "good", "hello", "there"]);
        // Holding Backspace is editing, not playing.
        c.feed(Typed { edit: Edit::Back, held: true, ..key(3, 22_000, "", false) });
        for (i, k) in "fine\n".chars().enumerate() {
            c.feed(key(3, 22_100 + i as u32 * 100, &k.to_string(), false));
        }
        assert_eq!(c.stats.words["fine"], 1);
    }

    #[test]
    fn active_time_skips_pauses() {
        let mut c = Collector::new(WordStats::new(0));
        for (i, t) in [0u32, 200, 400, 60_000, 60_100].into_iter().enumerate() {
            c.feed(Typed { edit: Edit::Text(i.to_string()), context: (1, 1), time_ms: t, private: false, held: false });
        }
        assert_eq!(c.stats.active_ms, 500);
    }

    #[test]
    fn word_map_and_chain() {
        let mut s = WordStats::new(0);
        for _ in 0..3 {
            s.count("i think so");
        }
        s.count("i know");
        assert_eq!(s.next_words("i", 5), [("think".to_owned(), 3), ("know".to_owned(), 1)]);
        assert_eq!(s.chain("i", 6), ["i", "think", "so"]);
        assert!(s.next_words("so", 5).is_empty());
    }

    #[test]
    fn view_hides_phrases_inside_longer_ones() {
        let mut s = WordStats::new(0);
        for _ in 0..4 {
            s.count("i don't know what to do");
        }
        s.count("once only phrase here");
        for end in ["you", "them", "everyone"] {
            s.count(&format!("let me know if that works for {end}"));
        }
        s.count("i think we should ship it today");
        s.count("i think we should ship it today");
        let view = s.view();
        assert_eq!(view.sentences[0], ("i don't know what to do".to_owned(), 4));
        // Already a sentence; the six-word windows of the seven-word sentence are echoes too.
        assert!(!view.phrases.iter().any(|(p, _)| p.contains("what to do") || p.contains("ship")), "{:?}", view.phrases);
        assert_eq!(view.phrases, [("let me know if that works".to_owned(), 3)]);
        assert_eq!(view.maps[0].word, "know");
    }

    #[test]
    fn prune_keeps_the_most_frequent() {
        let mut map: BTreeMap<String, u64> = (0..100).map(|i| (format!("w{i:03}"), 1)).collect();
        map.insert("common".into(), 50);
        map.insert("often".into(), 9);
        prune(&mut map, 80);
        assert_eq!(map.len(), 60);
        assert_eq!(map["common"], 50);
        assert_eq!(map["often"], 9);
    }

    #[test]
    fn speed_and_accuracy_need_enough_data() {
        let view = WordView { chars: 1000, backspaces: 50, active_ms: 120_000, ..WordView::default() };
        assert_eq!(view.wpm(), Some(100));
        assert_eq!(view.accuracy(), Some(95));
        assert_eq!(WordView::default().wpm(), None);
        assert_eq!(WordView::default().accuracy(), None);
    }

    #[test]
    fn stats_round_trip_as_json() {
        let mut s = WordStats::new(7);
        s.count("hello there friend");
        let back: WordStats = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
        assert_eq!(back, s);
    }

    #[test]
    fn restored_counts_leave_out_what_is_hidden_here() {
        let mut backed_up = WordStats::new(5);
        backed_up.count("my horse is here. all good now.");
        let mut collector = Collector::new(WordStats::new(9));
        collector.hidden = hiding(&["horse"]);
        collector.stats.count("still here.");
        let old = collector.stats.clone();

        // The sync thread gives up: nothing changes.
        let (theirs, ours) = restore(backed_up.clone());
        drop(ours);
        assert!(!collector.swap(theirs));
        assert_eq!(collector.stats, old);

        let (theirs, ours) = restore(backed_up);
        let sync = std::thread::spawn(move || {
            let swap = ours.ready.recv().unwrap().ok().unwrap();
            ours.done.send(()).unwrap();
            swap
        });
        assert!(collector.swap(theirs));
        let swap = sync.join().unwrap();
        assert_eq!((swap.old, &swap.new), (old, &collector.stats), "what the files get is what's kept");
        assert_eq!(collector.stats.since, 5);
        assert!(collector.stats.words.contains_key("good"));
        let json = serde_json::to_string(&swap.new).unwrap();
        assert!(!json.contains("horse") && !json.contains("my"), "{json}");
    }
}
