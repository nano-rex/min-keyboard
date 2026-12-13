//! Pinyin to Chinese conversion. Lexicon candidates are stored most frequent first. Input that is
//! not a single dictionary entry ("woaini") is segmented into the fewest dictionary words.

use std::collections::{BTreeMap, BTreeSet};
use std::io;

use crate::{for_each_line, for_each_line_if_present, java_split, prefixed, split_candidates, Assets, Candidates};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ScriptMode {
    Simplified,
    Traditional,
}

const LEXICON_ASSET: &str = "pinyin_lexicon.tsv";
const SHORTCUTS_ASSET: &str = "pinyin_shortcuts.tsv";
const CHENGYU_ASSET: &str = "pinyin_chengyu.tsv";
const MAX_CHENGYU_CANDIDATES: usize = 12;
const PARTICLE_BASES: usize = 5;
const MAX_CONTINUATIONS: usize = 40;
const SHORTCUT_CONTINUATIONS: usize = 12;
/// Cost given to hand-written phrases and idioms when ranking what may follow a word.
const PHRASE_COST: f64 = 11.0;
const IDIOM_COST: f64 = 12.0;
const MAX_CANDIDATES: usize = 64;
const MAX_KEY_LENGTH: usize = 30;
/// Single characters shown before the words that start with the same pinyin.
const LEADING_CHARACTERS: usize = 5;
/// Common words shown before the hand-written phrases that continue the typed letters.
const LEADING_WORDS: usize = 6;
const MAX_PHRASE_COMPLETIONS: usize = 8;
const MAX_WORD_SUGGESTIONS: usize = 24;
const MAX_ABBREVIATION_CANDIDATES: usize = 10;
const LEADING_PIECE_CANDIDATES: usize = 8;
const MAX_FUZZY_CANDIDATES: usize = 16;
const MAX_FUZZY_VARIANTS: usize = 256;

/// Roughly the token count behind the lexicon frequencies (jieba's dictionary totals ~6e7).
fn log_corpus_size() -> f64 {
    6e7f64.ln()
}

struct Entry {
    simplified: Vec<String>,
    traditional: Vec<String>,
    /// Segmentation cost of the top candidate: -log(frequency / corpus size).
    cost: f64,
}

impl Entry {
    fn new(simplified: Vec<String>, traditional: Vec<String>, frequency: u64) -> Self {
        Entry { simplified, traditional, cost: log_corpus_size() - (frequency as f64 + 1.0).ln() }
    }

    fn candidates(&self, mode: ScriptMode) -> &[String] {
        match mode {
            ScriptMode::Traditional => &self.traditional,
            ScriptMode::Simplified => &self.simplified,
        }
    }
}

pub struct PinyinEngine {
    lexicon: BTreeMap<String, Entry>,
    shortcuts: BTreeMap<String, Entry>,
    /// Every valid toneless syllable ("shi", "a"), learned from the lexicon's single characters.
    syllables: BTreeSet<String>,
    /// First letters of each syllable ("lj", "nh") to the cheapest words they abbreviate.
    abbreviations: BTreeMap<String, Vec<(f64, usize)>>,
    /// Backing words of `abbreviations`: (simplified, traditional) top candidates.
    abbreviated: Vec<(String, String)>,
    /// Four-character idioms (chengyu): (simplified, traditional).
    chengyu: Vec<(String, String)>,
    /// First letters ("yfsf") to indexes into `chengyu`, most common first.
    chengyu_by_initials: BTreeMap<String, Vec<usize>>,
    /// Full toneless pinyin ("yifanfengshun") to an index into `chengyu`.
    chengyu_by_pinyin: BTreeMap<String, usize>,
    /// Known words (Simplified, Traditional) to their cost, for suggesting what may follow a word.
    words: [BTreeMap<String, f64>; 2],
}

impl PinyinEngine {
    pub fn new(assets: &dyn Assets) -> io::Result<Self> {
        let mut engine = PinyinEngine {
            lexicon: BTreeMap::new(),
            shortcuts: BTreeMap::new(),
            syllables: BTreeSet::new(),
            abbreviations: BTreeMap::new(),
            abbreviated: Vec::new(),
            chengyu: Vec::new(),
            chengyu_by_initials: BTreeMap::new(),
            chengyu_by_pinyin: BTreeMap::new(),
            words: [BTreeMap::new(), BTreeMap::new()],
        };
        engine.add_fallback_shortcuts();
        let shortcuts = &mut engine.shortcuts;
        for_each_line(assets, SHORTCUTS_ASSET, |line| {
            let parts: Vec<&str> = line.split('\t').collect();
            if parts.len() >= 3 && !normalize(parts[0]).is_empty() {
                shortcuts.insert(normalize(parts[0]), Entry::new(split_candidates(parts[1]), split_candidates(parts[2]), 0));
            }
        })?;
        let lexicon = &mut engine.lexicon;
        for_each_line(assets, LEXICON_ASSET, |line| {
            let parts: Vec<&str> = line.split('\t').collect();
            if parts.len() >= 3 && !normalize(parts[0]).is_empty() {
                let frequency = parts.get(3).and_then(|f| f.parse().ok()).unwrap_or(0);
                lexicon.insert(normalize(parts[0]), Entry::new(split_candidates(parts[1]), split_candidates(parts[2]), frequency));
            }
        })?;
        let chengyu = &mut engine.chengyu;
        let by_initials = &mut engine.chengyu_by_initials;
        let by_pinyin = &mut engine.chengyu_by_pinyin;
        for_each_line_if_present(assets, CHENGYU_ASSET, |line| {
            let parts: Vec<&str> = line.split('\t').collect();
            if parts.len() >= 4 {
                chengyu.push((parts[1].to_string(), parts[2].to_string()));
                by_initials.entry(parts[3].to_string()).or_default().push(chengyu.len() - 1);
                by_pinyin.insert(parts[0].to_string(), chengyu.len() - 1);
            }
        })?;
        engine.index_syllables();
        engine.index_abbreviations();
        engine.index_words();
        Ok(engine)
    }

    /// Words by their text, so that what may follow a typed word can be looked up.
    fn index_words(&mut self) {
        let mut simplified = BTreeMap::new();
        let mut traditional = BTreeMap::new();
        let mut add = |s: &str, t: &str, cost: f64| {
            if s.chars().count() >= 2 {
                let cheaper = |map: &mut BTreeMap<String, f64>, word: &str| {
                    let entry = map.entry(word.to_string()).or_insert(f64::MAX);
                    *entry = entry.min(cost);
                };
                cheaper(&mut simplified, s);
                cheaper(&mut traditional, t);
            }
        };
        for entry in self.lexicon.values() {
            // Words the corpus never saw would only add noise. Later candidates of a reading
            // ("shiyong": 使用, 试用 …) are rarer than the first.
            if entry.cost < log_corpus_size() - 1.0 {
                for (i, (s, t)) in entry.simplified.iter().zip(&entry.traditional).take(5).enumerate() {
                    add(s, t, entry.cost + 1.5 * i as f64);
                }
            }
        }
        for entry in self.shortcuts.values() {
            for (s, t) in entry.simplified.iter().zip(&entry.traditional) {
                add(s, t, PHRASE_COST);
            }
        }
        for (s, t) in &self.chengyu {
            add(s, t, IDIOM_COST);
        }
        self.words = [simplified, traditional];
    }

    /// Words that start with `text`, the most common first: what to suggest after `text` was typed
    /// ("试" -> 试试, 试用, 试图 …). The words are complete, `text` included.
    pub fn continuations(&self, text: &str, mode: ScriptMode) -> Vec<String> {
        if text.is_empty() {
            return Vec::new();
        }
        let map = &self.words[usize::from(mode == ScriptMode::Traditional)];
        let mut found: Vec<(&String, f64)> = prefixed(map, text, text).map(|(word, cost)| (word, *cost)).collect();
        found.sort_by(|a, b| a.1.total_cmp(&b.1).then(a.0.cmp(b.0)));
        found.into_iter().take(MAX_CONTINUATIONS).map(|(word, _)| word.clone()).collect()
    }

    fn index_syllables(&mut self) {
        for (key, entry) in &self.lexicon {
            if key.len() <= 6 && entry.simplified.first().is_some_and(|c| c.chars().count() == 1) {
                self.syllables.insert(key.clone());
            }
        }
    }

    /// "liaojie" -> "lj", for words whose syllable count matches their character count.
    fn index_abbreviations(&mut self) {
        let mut found: Vec<(String, f64, (String, String))> = Vec::new();
        for (key, entry) in &self.lexicon {
            let (Some(simplified), Some(traditional)) = (entry.simplified.first(), entry.traditional.first()) else { continue };
            let length = simplified.chars().count();
            // Skip words the corpus never saw: they would only add noise.
            if entry.cost >= log_corpus_size() - 1.0 || !(2..=8).contains(&length) || key.len() < length * 2 {
                continue;
            }
            let Some(parts) = self.split_syllables(key, Some(length)) else { continue };
            let initials: String = parts.iter().filter_map(|p| p.chars().next()).collect();
            found.push((initials, entry.cost, (simplified.clone(), traditional.clone())));
        }
        found.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)));
        for (initials, cost, words) in found {
            let list = self.abbreviations.entry(initials).or_default();
            if list.len() < MAX_ABBREVIATION_CANDIDATES {
                self.abbreviated.push(words);
                list.push((cost, self.abbreviated.len() - 1));
            }
        }
    }

    /// Splits toneless pinyin into valid syllables, preferring longer ones. With `count`, the split must have exactly that many.
    fn split_syllables(&self, text: &str, count: Option<usize>) -> Option<Vec<String>> {
        fn go(syllables: &BTreeSet<String>, text: &str, count: Option<usize>, out: &mut Vec<String>) -> bool {
            if text.is_empty() {
                return count.is_none_or(|c| c == out.len());
            }
            if count.is_some_and(|c| out.len() >= c) {
                return false;
            }
            for end in (1..=text.len().min(6)).rev() {
                if syllables.contains(&text[..end]) {
                    out.push(text[..end].to_string());
                    if go(syllables, &text[end..], count, out) {
                        return true;
                    }
                    out.pop();
                }
            }
            false
        }
        let mut out = Vec::new();
        (text.is_ascii() && go(&self.syllables, text, count, &mut out)).then_some(out)
    }

    pub fn is_composing_char(ch: char) -> bool {
        ch.is_ascii_lowercase() || ch == '\''
    }

    pub fn candidates(&self, raw_input: &str, mode: ScriptMode) -> Vec<String> {
        let input = normalize(raw_input);
        if input.is_empty() {
            return Vec::new();
        }
        let compact = input.replace('\'', "");
        let mut results = Candidates::default();
        if let Some(shortcut) = self.shortcuts.get(&compact) {
            add_all(&mut results, shortcut.candidates(mode));
        }
        // "duima" is 对吗 (a word and a question particle), not 对马.
        self.add_particles(&compact, mode, &mut results, true);
        // Typed by first letters, a word list beats a guessed sentence: "yfsf" is 一帆顺风, not a string of rare words.
        let exact = self.lexicon.get(&compact);
        if exact.is_none() {
            self.add_abbreviations(&compact, mode, &mut results);
        }
        if exact.is_none() || input.contains('\'') {
            if let Some(sentence) = self.sentence(&input, mode) {
                results.add(&sentence);
            }
        }
        // A few single characters, then the common words that start the same way, then more characters.
        let exact_candidates = exact.map(|entry| entry.candidates(mode)).unwrap_or(&[]);
        let leading = exact_candidates.len().min(LEADING_CHARACTERS);
        add_all(&mut results, &exact_candidates[..leading]);
        // A syllable's hand-picked first character brings the words that start with it, after the
        // single characters: 试 是 事 时 使 … 试试 试一下 试图.
        if self.syllables.contains(&compact) {
            if let Some(first) = self.shortcuts.get(&compact).and_then(|shortcut| top(shortcut, mode)) {
                for word in self.continuations(first, mode).into_iter().take(SHORTCUT_CONTINUATIONS) {
                    results.add(&word);
                }
            }
        }
        self.add_particles(&compact, mode, &mut results, false);
        if exact.is_some() {
            self.add_abbreviations(&compact, mode, &mut results);
        }
        self.add_fuzzy(&compact, mode, &mut results);
        let mut words: Vec<&Entry> = prefixed(&self.lexicon, &compact, &compact).map(|(_, entry)| entry).collect();
        words.sort_by(|a, b| a.cost.total_cmp(&b.cost));
        let mut words = words.into_iter().take(MAX_WORD_SUGGESTIONS);
        for entry in words.by_ref().take(LEADING_WORDS) {
            if let Some(word) = top(entry, mode) {
                results.add(word);
            }
        }
        self.add_phrase_completions(&compact, mode, &mut results);
        for entry in words {
            if results.len() >= MAX_CANDIDATES {
                break;
            }
            if let Some(word) = top(entry, mode) {
                results.add(word);
            }
        }
        self.add_chengyu_completions(&compact, mode, &mut results);
        add_all(&mut results, &exact_candidates[leading..]);
        // The start of long input, so it can be typed piece by piece: "changshi" offers 长 常 场 尝 …
        // for "chang", and picking one leaves "shi" to be completed (see `consumed`).
        self.add_leading_pieces(&compact, mode, &mut results);
        if let Some(first) = self.first_word(&input, mode) {
            results.add(first);
        }
        results.into_vec(MAX_CANDIDATES)
    }

    /// What picking `candidate` commits and what input is still left to convert.
    /// Candidates of the leading syllables ("尝" for "changshi") leave the rest ("shi"). Candidates
    /// of the trailing syllables ("是") get the best guess for the start ("长") in front of them.
    /// Anything else uses all of the input.
    pub fn resolve(&self, raw_input: &str, candidate: &str, mode: ScriptMode) -> (String, String) {
        let compact = normalize(raw_input).replace('\'', "");
        let has = |key: &str| self.lexicon.get(key).is_some_and(|entry| entry.candidates(mode).iter().any(|c| c == candidate));
        if let Some(used) = (1..=compact.len()).rev().find(|&k| has(&compact[..k])) {
            return (candidate.to_string(), compact[used..].to_string());
        }
        if let Some(parts) = self.split_syllables(&compact, None) {
            let mut start = 0;
            for part in &parts[..parts.len().saturating_sub(1)] {
                start += part.len();
                if has(&compact[start..]) {
                    if let Some((_, head)) = self.segment(&compact[..start], mode, false, None) {
                        return (head + candidate, String::new());
                    }
                }
            }
        }
        (candidate.to_string(), String::new())
    }

    /// Candidates for the start ("chang") and the end ("shi") of long input.
    fn add_leading_pieces(&self, compact: &str, mode: ScriptMode, results: &mut Candidates) {
        let Some(parts) = self.split_syllables(compact, None) else { return };
        let mut end = compact.len();
        for part in parts.iter().rev() {
            end -= part.len();
            if end == 0 {
                break;
            }
            self.add_piece(&compact[..end], mode, results);
        }
        let mut start = 0;
        for part in &parts[..parts.len().saturating_sub(1)] {
            start += part.len();
            self.add_piece(&compact[start..], mode, results);
        }
    }

    fn add_piece(&self, key: &str, mode: ScriptMode, results: &mut Candidates) {
        if let Some(entry) = self.lexicon.get(key) {
            let shown = entry.candidates(mode);
            add_all(results, &shown[..shown.len().min(LEADING_PIECE_CANDIDATES)]);
        }
    }

    /// Words typed by their first letters: "lj" -> 了解.
    fn add_abbreviations(&self, compact: &str, mode: ScriptMode, results: &mut Candidates) {
        // A real syllable ("wo") is a syllable, not the first letters of 玩偶.
        if self.syllables.contains(compact) {
            return;
        }
        for &index in self.chengyu_by_initials.get(compact).into_iter().flatten().take(MAX_CHENGYU_CANDIDATES) {
            results.add(self.chengyu_text(index, mode));
        }
        for &(_, index) in self.abbreviations.get(compact).into_iter().flatten() {
            let (simplified, traditional) = &self.abbreviated[index];
            results.add(if mode == ScriptMode::Traditional { traditional } else { simplified });
        }
    }

    /// Hand-written phrases that continue what is typed: "shishi" -> 试试看 (from "shishikan").
    fn add_phrase_completions(&self, compact: &str, mode: ScriptMode, results: &mut Candidates) {
        if compact.len() < 2 {
            return;
        }
        let mut phrases: Vec<(&String, &Entry)> = prefixed(&self.shortcuts, compact, compact).collect();
        phrases.sort_by_key(|(key, _)| key.len());
        for (_, entry) in phrases.into_iter().take(MAX_PHRASE_COMPLETIONS) {
            add_all(results, &entry.candidates(mode)[..entry.candidates(mode).len().min(1)]);
        }
    }

    /// A word with a sentence-final particle: duima -> 对吗, haoba -> 好吧, xingne -> 行呢.
    /// 吗 goes in front (it is what "…ma" nearly always means); 吧 and 呢 follow the first candidates.
    fn add_particles(&self, compact: &str, mode: ScriptMode, results: &mut Candidates, front: bool) {
        let traditional = mode == ScriptMode::Traditional;
        for (suffix, simplified, particle, is_front) in [("ma", "吗", if traditional { "嗎" } else { "吗" }, true), ("ba", "吧", "吧", false), ("ne", "呢", "呢", false)] {
            let _ = simplified;
            if is_front != front {
                continue;
            }
            let Some(base) = compact.strip_suffix(suffix).filter(|b| b.len() >= 2) else { continue };
            let mut words: Vec<&str> = Vec::new();
            if let Some(first) = self.shortcuts.get(base).and_then(|entry| top(entry, mode)) {
                words.push(first);
            }
            if let Some(entry) = self.lexicon.get(base) {
                words.extend(entry.candidates(mode).iter().take(PARTICLE_BASES).map(String::as_str));
            }
            let mut seen = BTreeSet::new();
            for word in words.into_iter().filter(|w| seen.insert(*w)).take(PARTICLE_BASES) {
                results.add(&format!("{word}{particle}"));
            }
        }
    }

    fn chengyu_text(&self, index: usize, mode: ScriptMode) -> &str {
        let (simplified, traditional) = &self.chengyu[index];
        if mode == ScriptMode::Traditional { traditional } else { simplified }
    }

    /// Idioms that start with the typed pinyin, once enough is typed to tell them apart.
    fn add_chengyu_completions(&self, compact: &str, mode: ScriptMode, results: &mut Candidates) {
        if compact.len() < 4 {
            return;
        }
        for (_, &index) in prefixed(&self.chengyu_by_pinyin, compact, compact).take(MAX_CHENGYU_CANDIDATES) {
            results.add(self.chengyu_text(index, mode));
        }
        if let Some(&index) = self.chengyu_by_pinyin.get(compact) {
            results.add(self.chengyu_text(index, mode));
        }
    }

    /// Fuzzy pinyin: z/zh, c/ch, s/sh, l/n, f/h, r/l and an/ang, en/eng, in/ing are treated as typos of each other.
    fn add_fuzzy(&self, compact: &str, mode: ScriptMode, results: &mut Candidates) {
        let Some(parts) = self.split_syllables(compact, None) else { return };
        let options: Vec<Vec<String>> = parts.iter().map(|p| self.fuzzy_syllables(p)).collect();
        let mut variants: Vec<Vec<&str>> = vec![Vec::new()];
        for choices in &options {
            if variants.len() * choices.len() > MAX_FUZZY_VARIANTS {
                return;
            }
            variants = variants.iter().flat_map(|v| choices.iter().map(move |c| [v.as_slice(), &[c.as_str()]].concat())).collect();
        }
        let mut found: Vec<&Entry> = Vec::new();
        for variant in variants {
            let key = variant.concat();
            if key != compact {
                found.extend(self.lexicon.get(&key));
            }
        }
        found.sort_by(|a, b| a.cost.total_cmp(&b.cost));
        for entry in found.into_iter().take(MAX_FUZZY_CANDIDATES) {
            if let Some(word) = top(entry, mode) {
                results.add(word);
            }
        }
    }

    /// The syllable itself first, then its fuzzy twins that are real syllables.
    fn fuzzy_syllables(&self, syllable: &str) -> Vec<String> {
        const INITIALS: [(&str, &str); 6] = [("zh", "z"), ("ch", "c"), ("sh", "s"), ("n", "l"), ("f", "h"), ("r", "l")];
        const FINALS: [(&str, &str); 3] = [("ang", "an"), ("eng", "en"), ("ing", "in")];
        let mut initials = vec![syllable.to_string()];
        for (a, b) in INITIALS {
            if let Some(rest) = syllable.strip_prefix(a) {
                initials.push(format!("{b}{rest}"));
            }
            if let Some(rest) = syllable.strip_prefix(b) {
                initials.push(format!("{a}{rest}"));
            }
        }
        let mut all = initials.clone();
        for base in &initials {
            for (a, b) in FINALS {
                if let Some(stem) = base.strip_suffix(a) {
                    all.push(format!("{stem}{b}"));
                } else if let Some(stem) = base.strip_suffix(b) {
                    all.push(format!("{stem}{a}"));
                }
            }
        }
        let mut seen = BTreeSet::new();
        all.retain(|s| (s == syllable || self.syllables.contains(s)) && seen.insert(s.clone()));
        all
    }

    /// Splits the input into the most probable sequence of lexicon words (a unigram model) and joins each key's top candidate.
    /// The last piece may be an unfinished syllable, completed with the most frequent match.
    /// Apostrophes force a split. Returns `None` when the input cannot be segmented.
    pub fn sentence(&self, input: &str, mode: ScriptMode) -> Option<String> {
        let pieces = java_split(input, '\'');
        let mut result = String::new();
        let mut segments = 0;
        for (p, piece) in pieces.iter().enumerate() {
            if piece.is_empty() {
                continue;
            }
            let (count, text) = self.segment(piece, mode, p == pieces.len() - 1, None)?;
            result.push_str(&text);
            segments += count;
        }
        ((segments >= 2 || input.contains('\'')) && !result.is_empty()).then_some(result)
    }

    /// Candidates for pinyin typed syllable by syllable, as the Bopomofo keyboard does: words may
    /// span several syllables but never split one.
    pub fn syllable_candidates(&self, syllables: &[String], mode: ScriptMode) -> Vec<String> {
        let compact = syllables.concat();
        if compact.is_empty() {
            return Vec::new();
        }
        let mut cuts = vec![false; compact.len() + 1];
        let mut at = 0;
        cuts[0] = true;
        for syllable in syllables {
            at += syllable.len();
            cuts[at] = true;
        }
        let mut results = Candidates::default();
        let exact = self.lexicon.get(&compact);
        if exact.is_none() {
            if let Some((count, text)) = self.segment(&compact, mode, true, Some(&cuts)) {
                if count >= 2 {
                    results.add(&text);
                }
            }
        }
        if let Some(exact) = exact {
            add_all(&mut results, exact.candidates(mode));
        }
        for (_, entry) in prefixed(&self.lexicon, &compact, &compact) {
            if results.len() >= MAX_CANDIDATES {
                break;
            }
            add_all(&mut results, entry.candidates(mode));
        }
        // The first syllable on its own, so long input can be typed piece by piece.
        if let Some(first) = self.lexicon.get(&syllables[0]).and_then(|entry| top(entry, mode)) {
            results.add(first);
        }
        results.into_vec(MAX_CANDIDATES)
    }

    /// The cheapest split of one apostrophe-free piece: (word count, joined top candidates).
    /// With `cuts`, words may only start and end where it is true.
    fn segment(&self, piece: &str, mode: ScriptMode, allow_prefix_at_end: bool, cuts: Option<&[bool]>) -> Option<(usize, String)> {
        // Normalized input is ASCII, so byte offsets are character offsets.
        let n = piece.len();
        let mut best = vec![f64::MAX; n + 1];
        let mut count = vec![0usize; n + 1];
        let mut word: Vec<Option<&str>> = vec![None; n + 1];
        let mut previous = vec![0usize; n + 1];
        best[0] = 0.0;
        for i in 0..n {
            if best[i] == f64::MAX {
                continue;
            }
            for j in i + 1..=n.min(i + MAX_KEY_LENGTH) {
                if cuts.is_some_and(|cuts| !cuts[j]) {
                    continue;
                }
                let key = &piece[i..j];
                let mut entry = self.lexicon.get(key);
                if entry.is_none() && j == n && allow_prefix_at_end {
                    entry = self.completion(key, mode);
                }
                let Some(entry) = entry else { continue };
                let Some(candidate) = top(entry, mode) else { continue };
                if best[i] + entry.cost < best[j] {
                    best[j] = best[i] + entry.cost;
                    count[j] = count[i] + 1;
                    word[j] = Some(candidate);
                    previous[j] = i;
                }
            }
        }
        if best[n] == f64::MAX {
            return None;
        }
        let mut parts = Vec::new();
        let mut at = n;
        while at > 0 {
            parts.push(word[at].unwrap_or_default());
            at = previous[at];
        }
        parts.reverse();
        Some((count[n], parts.concat()))
    }

    fn first_word(&self, input: &str, mode: ScriptMode) -> Option<&str> {
        let compact = input.replace('\'', "");
        let longest = compact.len().saturating_sub(1).min(6);
        (1..=longest).rev().find_map(|j| self.lexicon.get(&compact[..j]).and_then(|entry| top(entry, mode)))
    }

    /// The most frequent entry whose key completes the prefix, e.g. the unfinished last syllable.
    fn completion(&self, prefix: &str, mode: ScriptMode) -> Option<&Entry> {
        let mut best: Option<&Entry> = None;
        for (_, entry) in prefixed(&self.lexicon, prefix, prefix).take(200) {
            if top(entry, mode).is_some() && best.is_none_or(|b| entry.cost < b.cost) {
                best = Some(entry);
            }
        }
        best
    }

    fn add_fallback_shortcuts(&mut self) {
        for (key, simplified, traditional) in
            [("bzd", "不知道", "不知道"), ("wsm", "为什么", "為什麼"), ("yyds", "永远的神", "永遠的神"), ("xswl", "笑死我了", "笑死我了")]
        {
            self.shortcuts.insert(key.to_string(), Entry::new(vec![simplified.to_string()], vec![traditional.to_string()], 0));
        }
    }
}

fn top(entry: &Entry, mode: ScriptMode) -> Option<&str> {
    entry.candidates(mode).first().map(String::as_str)
}

fn add_all(results: &mut Candidates, candidates: &[String]) {
    for candidate in candidates {
        if results.len() >= MAX_CANDIDATES {
            return;
        }
        if !candidate.is_empty() {
            results.add(candidate);
        }
    }
}

// ---------------------------------------------------------------- Bopomofo ----

/// Whether a key belongs to the Bopomofo (Zhuyin) keyboard: a symbol or a tone mark.
pub fn is_bopomofo_key(c: char) -> bool {
    ('ㄅ'..='ㄩ').contains(&c) || is_tone_mark(c)
}

fn is_tone_mark(c: char) -> bool {
    matches!(c, 'ˊ' | 'ˇ' | 'ˋ' | '˙')
}

/// The pinyin each Bopomofo initial stands for.
fn initial(c: char) -> Option<&'static str> {
    Some(match c {
        'ㄅ' => "b",
        'ㄆ' => "p",
        'ㄇ' => "m",
        'ㄈ' => "f",
        'ㄉ' => "d",
        'ㄊ' => "t",
        'ㄋ' => "n",
        'ㄌ' => "l",
        'ㄍ' => "g",
        'ㄎ' => "k",
        'ㄏ' => "h",
        'ㄐ' => "j",
        'ㄑ' => "q",
        'ㄒ' => "x",
        'ㄓ' => "zh",
        'ㄔ' => "ch",
        'ㄕ' => "sh",
        'ㄖ' => "r",
        'ㄗ' => "z",
        'ㄘ' => "c",
        'ㄙ' => "s",
        _ => return None,
    })
}

fn is_medial(c: char) -> bool {
    matches!(c, 'ㄧ' | 'ㄨ' | 'ㄩ')
}

/// Spells one Bopomofo syllable in pinyin, with ü as v: ㄐㄩㄢ is "juan", ㄨㄟ is "wei", ㄓ is "zhi".
fn syllable(lead: Option<&str>, medial: Option<char>, fin: Option<char>) -> String {
    let rhyme = |c: char| match c {
        'ㄚ' => "a",
        'ㄛ' => "o",
        'ㄜ' | 'ㄝ' => "e",
        'ㄞ' => "ai",
        'ㄟ' => "ei",
        'ㄠ' => "ao",
        'ㄡ' => "ou",
        'ㄢ' => "an",
        'ㄣ' => "en",
        'ㄤ' => "ang",
        'ㄥ' => "eng",
        _ => "er",
    };
    let initial = lead.unwrap_or("");
    let ending = match (medial, fin) {
        (None, None) if matches!(initial, "zh" | "ch" | "sh" | "r" | "z" | "c" | "s") => "i".to_string(),
        (None, None) => String::new(),
        (None, Some(f)) => rhyme(f).to_string(),
        (Some('ㄧ'), f) => match (f, lead.is_some()) {
            (None, false) => "yi".into(),
            (Some('ㄣ'), false) => "yin".into(),
            (Some('ㄥ'), false) => "ying".into(),
            (Some('ㄡ'), true) => "iu".into(),
            (None, true) => "i".into(),
            (Some('ㄣ'), true) => "in".into(),
            (Some('ㄥ'), true) => "ing".into(),
            (Some(f), with_initial) => {
                let rhyme = match f {
                    'ㄝ' => "e",
                    'ㄡ' => "ou",
                    f => rhyme(f),
                };
                if with_initial {
                    format!("i{rhyme}")
                } else {
                    format!("y{rhyme}")
                }
            }
        },
        (Some('ㄨ'), f) => match (f, lead.is_some()) {
            (None, false) => "wu".into(),
            (None, true) => "u".into(),
            (Some('ㄟ'), true) => "ui".into(),
            (Some('ㄣ'), true) => "un".into(),
            (Some('ㄥ'), true) => "ong".into(),
            (Some(f), with_initial) => format!("{}{}", if with_initial { "u" } else { "w" }, rhyme(f)),
        },
        // ㄩ is u after j, q and x, v (ü) after n and l, and yu with no initial.
        (Some(_), f) => {
            let rest = match f {
                None => "",
                Some('ㄝ') => "e",
                Some('ㄢ') => "an",
                Some('ㄣ') => "n",
                Some('ㄥ') => {
                    return format!("{}{}", if lead.is_some() { initial } else { "y" }, if lead.is_some() { "iong" } else { "ong" })
                }
                Some(f) => rhyme(f),
            };
            let vowel = match initial {
                "" => "yu",
                "n" | "l" => "v",
                _ => "u",
            };
            return format!("{initial}{vowel}{rest}");
        }
    };
    format!("{initial}{ending}")
}

/// Turns Bopomofo keys into pinyin with an apostrophe between syllables: "ㄋㄧˇㄏㄠˇ" is "ni'hao".
pub fn bopomofo_to_pinyin(keys: &str) -> String {
    bopomofo_syllables(keys).join("'")
}

/// The pinyin syllables of Bopomofo keys. A tone mark ends a syllable; so does a key that
/// cannot continue it.
pub fn bopomofo_syllables(keys: &str) -> Vec<String> {
    let mut syllables: Vec<String> = Vec::new();
    let (mut lead, mut medial, mut fin): (Option<&str>, Option<char>, Option<char>) = (None, None, None);
    let mut flush = |lead: &mut Option<&str>, medial: &mut Option<char>, fin: &mut Option<char>| {
        if lead.is_some() || medial.is_some() || fin.is_some() {
            syllables.push(syllable(lead.take(), medial.take(), fin.take()));
        }
    };
    for c in keys.chars() {
        if is_tone_mark(c) {
            flush(&mut lead, &mut medial, &mut fin);
        } else if let Some(i) = initial(c) {
            flush(&mut lead, &mut medial, &mut fin);
            lead = Some(i);
        } else if is_medial(c) {
            if medial.is_some() || fin.is_some() {
                flush(&mut lead, &mut medial, &mut fin);
            }
            medial = Some(c);
        } else if ('ㄚ'..='ㄦ').contains(&c) {
            if fin.is_some() {
                flush(&mut lead, &mut medial, &mut fin);
            }
            fin = Some(c);
        }
    }
    flush(&mut lead, &mut medial, &mut fin);
    syllables
}

/// Lower-cases and keeps letters and apostrophes; ü is typed as v.
fn normalize(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars().flat_map(char::to_lowercase) {
        if ch.is_ascii_lowercase() || ch == '\'' {
            out.push(ch);
        } else if ch == 'ü' {
            out.push('v');
        }
    }
    out
}
