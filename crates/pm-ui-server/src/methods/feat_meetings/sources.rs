//! Which audio a line of an edited transcript came from.
//!
//! The page saves the transcript as one text, which does not say where a line was heard. [`keep_sources`] finds the
//! line of the stored transcript each saved line was, so that transcribing the audio again replaces it. Two mistakes
//! are possible and not equal: a heard line taken for the user's own stays next to the new text, a line of the user's
//! own taken for a heard one is deleted. So a line counts as heard only when its words were; an equal time is no proof.
//!
//! The work is close to linear in the length of the transcript: identical lines are found through maps, edited ones
//! through an index of their words, looked at only near the place where the line should be (or anywhere for rare words).

use std::collections::{BTreeSet, HashMap};

use super::{folded, Segment};

/// How far from the expected place a line is looked for when its words alone do not say enough.
const NEAR: usize = 50;
/// An identical line this long (characters) is the same line wherever it is now.
const LONG_LINE: usize = 20;
/// A word in at most this many lines is looked up in the whole transcript.
const RARE: usize = 8;
/// The most stored lines one saved line is compared with (a paragraph can hold many short lines).
const MAX_CANDIDATES: usize = 24;
/// The longest line (characters) compared letter by letter.
const MAX_SPELLED: usize = 64;

fn second(s: &Segment) -> Option<u64> {
    s.start_ms.map(|t| t / 1000)
}

/// Both lines have a time and it is not the same one.
fn times_differ(a: &Segment, b: &Segment) -> bool {
    matches!((second(a), second(b)), (Some(x), Some(y)) if x != y)
}

fn same_second(a: &Segment, b: &Segment) -> bool {
    a.start_ms.is_some() && second(a) == second(b)
}

/// The line as it is written in the text: "Bakın: ..." was heard as text and is read back as a speaker.
fn written(s: &Segment) -> String {
    match &s.speaker {
        Some(sp) => format!("{sp}: {}", s.text),
        None => s.text.clone(),
    }
}

/// Scripts written without spaces: every character counts as a word.
fn unspaced(c: char) -> bool {
    matches!(c, '\u{0E00}'..='\u{0EFF}' | '\u{1000}'..='\u{109F}' | '\u{1780}'..='\u{17FF}' | '\u{3040}'..='\u{30FF}' | '\u{3400}'..='\u{4DBF}' | '\u{4E00}'..='\u{9FFF}' | '\u{F900}'..='\u{FAFF}' | '\u{20000}'..='\u{3FFFF}')
}

fn words(text: &str) -> Vec<String> {
    let mut out = vec![];
    let mut word = String::new();
    for c in folded(text).chars() {
        let single = unspaced(c);
        if (single || !c.is_alphanumeric()) && !word.is_empty() {
            out.push(std::mem::take(&mut word));
        }
        if single {
            out.push(c.to_string());
        } else if c.is_alphanumeric() {
            word.push(c);
        }
    }
    if !word.is_empty() {
        out.push(word);
    }
    out
}

/// The words of one line that no line on the other side has taken yet: (word, how often), sorted by word.
#[derive(Default)]
struct Words {
    left: Vec<(u32, u32)>,
    /// How many words the line has.
    total: usize,
}

impl Words {
    fn new(text: &str, ids: &mut HashMap<String, u32>) -> Self {
        let mut all: Vec<u32> = words(text)
            .into_iter()
            .map(|w| {
                let next = ids.len() as u32;
                *ids.entry(w).or_insert(next)
            })
            .collect();
        all.sort_unstable();
        let mut left: Vec<(u32, u32)> = vec![];
        for w in &all {
            match left.last_mut() {
                Some((last, n)) if last == w => *n += 1,
                _ => left.push((*w, 1)),
            }
        }
        Self { left, total: all.len() }
    }

    fn shared(&self, other: &Words) -> usize {
        let count = |w: &u32| other.left.binary_search_by_key(w, |x| x.0).map_or(0, |k| other.left[k].1);
        self.left.iter().map(|(w, n)| (*n).min(count(w)) as usize).sum()
    }

    fn unused(&self) -> usize {
        self.left.iter().map(|(_, n)| *n as usize).sum()
    }

    /// Takes the shared words out of both lines, so no word is the proof for two lines.
    fn take_shared(&mut self, other: &mut Words) {
        for (w, n) in self.left.iter_mut() {
            if let Ok(k) = other.left.binary_search_by_key(w, |x| x.0) {
                let taken = (*n).min(other.left[k].1);
                *n -= taken;
                other.left[k].1 -= taken;
            }
        }
    }
}

/// Two short lines that are one word heard and spelled differently ("Frday", "Friday").
fn spelled_alike(a: &str, b: &str) -> bool {
    let (a, b): (Vec<char>, Vec<char>) = (folded(a.trim()).chars().collect(), folded(b.trim()).chars().collect());
    let longest = a.len().max(b.len());
    if a.is_empty() || b.is_empty() || longest > MAX_SPELLED || a.len().abs_diff(b.len()) * 5 > longest * 2 {
        return false;
    }
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, x) in a.iter().enumerate() {
        let mut diagonal = std::mem::replace(&mut row[0], i + 1);
        for (k, y) in b.iter().enumerate() {
            let cost = (diagonal + usize::from(x != y)).min(row[k] + 1).min(row[k + 1] + 1);
            diagonal = std::mem::replace(&mut row[k + 1], cost);
        }
    }
    row[b.len()] * 5 <= longest * 2
}

/// The longest run of pairs (saved line, stored line) that is in order on both sides; `pairs` is sorted by saved line.
fn in_order(pairs: &[(usize, usize)]) -> Vec<(usize, usize)> {
    let mut ends: Vec<usize> = vec![]; // the pair that ends the best run of each length
    let mut before: Vec<Option<usize>> = vec![None; pairs.len()];
    for (k, (_, j)) in pairs.iter().enumerate() {
        let at = ends.partition_point(|&e| pairs[e].1 < *j);
        before[k] = at.checked_sub(1).map(|p| ends[p]);
        if at == ends.len() {
            ends.push(k);
        } else {
            ends[at] = k;
        }
    }
    let mut run = vec![];
    let mut cur = ends.last().copied();
    while let Some(k) = cur {
        run.push(pairs[k]);
        cur = before[k];
    }
    run.reverse();
    run
}

/// Stored lines that no saved line is identical to yet, by what is written in them (and their second).
#[derive(Default)]
struct Unused {
    by_text: HashMap<u32, BTreeSet<usize>>,
    by_time: HashMap<(u32, Option<u64>), BTreeSet<usize>>,
}

impl Unused {
    fn add(&mut self, key: u32, j: usize, line: &Segment) {
        self.by_text.entry(key).or_default().insert(j);
        self.by_time.entry((key, second(line))).or_default().insert(j);
    }

    fn remove(&mut self, key: u32, j: usize, line: &Segment) {
        if let Some(s) = self.by_text.get_mut(&key) {
            s.remove(&j);
        }
        if let Some(s) = self.by_time.get_mut(&(key, second(line))) {
            s.remove(&j);
        }
    }

    /// The stored line that `line` is, unchanged: with the same time anywhere, without one near `near` (a long line
    /// anywhere).
    fn find(&self, key: u32, line: &Segment, near: usize) -> Option<usize> {
        let pick = |set: Option<&BTreeSet<usize>>, anywhere: bool| {
            let set = set?;
            let after = set.range(near..).next().copied();
            let before = set.range(..near).next_back().copied();
            let close = |j: &usize| j.abs_diff(near) <= NEAR;
            after.filter(close).or_else(|| before.filter(close)).or_else(|| after.or(before).filter(|_| anywhere))
        };
        let long = line.text.chars().count() >= LONG_LINE;
        match second(line) {
            None => pick(self.by_text.get(&key), long),
            at => pick(self.by_time.get(&(key, at)), true).or_else(|| pick(self.by_time.get(&(key, None)), long)),
        }
    }
}

/// `new` gets the marks (and the exact start times) of the lines of `old` it still holds: unchanged, corrected, moved,
/// split or joined. Lines the user added or wrote anew have none.
pub(super) fn keep_sources(old: &[Segment], new: &mut [Segment]) {
    let parts = stored_lines_of(old, new);
    for (line, parts) in new.iter_mut().zip(parts) {
        let Some(&(best, _)) = parts.iter().max_by_key(|(_, share)| *share) else { continue };
        // a line joined with one the user typed stays: the next transcription must not take the user's words with it
        if parts.iter().all(|(j, _)| old[*j].src.is_some()) {
            line.src = old[best].src.clone();
        }
        if let Some((j, _)) = parts.iter().find(|(j, _)| same_second(&old[*j], line)) {
            line.start_ms = old[*j].start_ms;
        }
    }
}

/// For every saved line the stored lines its words come from, with the number of words of each. Empty for a new line.
fn stored_lines_of(old: &[Segment], new: &[Segment]) -> Vec<Vec<(usize, usize)>> {
    let mut parts: Vec<Vec<(usize, usize)>> = vec![vec![]; new.len()];
    let mut keys: HashMap<String, u32> = HashMap::new();
    let mut key_of = |s: &Segment| {
        let next = keys.len() as u32;
        *keys.entry(written(s)).or_insert(next)
    };
    let old_keys: Vec<u32> = old.iter().map(&mut key_of).collect();
    let new_keys: Vec<u32> = new.iter().map(&mut key_of).collect();
    let same = |j: usize, i: usize| old_keys[j] == new_keys[i] && (new[i].start_ms.is_none() || second(&old[j]) == second(&new[i]));

    // most edits touch one place: what is before and after it is the same
    let shorter = old.len().min(new.len());
    let head = (0..shorter).take_while(|&i| same(i, i)).count();
    let tail = (1..=shorter - head).take_while(|&k| same(old.len() - k, new.len() - k)).count();
    let (old_end, new_end) = (old.len() - tail, new.len() - tail);
    for (i, p) in parts.iter_mut().enumerate() {
        if i < head {
            p.push((i, 1));
        } else if i >= new_end {
            p.push((i - new_end + old_end, 1));
        }
    }
    if head == old_end || head == new_end {
        return parts;
    }

    // identical lines that are there once on both sides show where everything else belongs
    let mut unused = Unused::default();
    let mut times_here: HashMap<u32, usize> = HashMap::new();
    for j in head..old_end {
        unused.add(old_keys[j], j, &old[j]);
    }
    for k in &new_keys[head..new_end] {
        *times_here.entry(*k).or_default() += 1;
    }
    let mut once: Vec<(usize, usize)> = vec![];
    for i in head..new_end {
        let k = new_keys[i];
        let Some(j) = unused.by_text.get(&k).filter(|s| s.len() == 1 && times_here[&k] == 1).and_then(|s| s.first().copied()) else { continue };
        if same_second(&old[j], &new[i]) || (!times_differ(&old[j], &new[i]) && new[i].text.chars().count() >= LONG_LINE) {
            once.push((i, j));
        }
    }
    // the place in `old` after the last sure line above, and the next sure line below
    let mut sure: Vec<Option<usize>> = vec![None; new.len()];
    for (i, j) in in_order(&once) {
        sure[i] = Some(j);
    }
    for (i, j) in once {
        parts[i].push((j, 1));
        unused.remove(old_keys[j], j, &old[j]);
    }
    let mut below = vec![old_end; new.len()];
    let mut next = old_end;
    for i in (head..new_end).rev() {
        next = sure[i].unwrap_or(next);
        below[i] = next;
    }

    // the other identical lines
    let mut near = head;
    for i in head..new_end {
        if let Some(j) = sure[i] {
            near = j + 1;
        } else if parts[i].is_empty() {
            let Some(j) = unused.find(new_keys[i], &new[i], near) else { continue };
            parts[i].push((j, 1));
            unused.remove(old_keys[j], j, &old[j]);
            if j.abs_diff(near) <= NEAR {
                near = j + 1;
                sure[i] = Some(j);
            }
        }
    }

    // edited lines: by the words of the stored lines that are left
    let mut ids: HashMap<String, u32> = HashMap::new();
    let mut old_words: Vec<Words> = Vec::new();
    old_words.resize_with(old.len(), Words::default);
    let mut free = vec![false; old.len()];
    for j in unused.by_text.values().flatten() {
        free[*j] = true;
    }
    let mut lines_with: Vec<Vec<usize>> = vec![];
    let mut at_second: HashMap<u64, Vec<usize>> = HashMap::new();
    for j in (head..old_end).filter(|j| free[*j]) {
        old_words[j] = Words::new(&old[j].text, &mut ids);
        lines_with.resize_with(ids.len(), Vec::new);
        for (w, _) in &old_words[j].left {
            lines_with[*w as usize].push(j);
        }
        if let Some(s) = second(&old[j]) {
            at_second.entry(s).or_default().push(j);
        }
    }
    let mut new_words: Vec<Words> = Vec::new();
    new_words.resize_with(new.len(), Words::default);

    struct Pair {
        i: usize,
        j: usize,
        score: usize,
        close: bool,
        same_second: bool,
        away: usize,
    }
    // `close`: the stored line is about where the saved one should be
    let alike = |i: usize, j: usize, shared: usize, mine: usize, theirs: usize, close: bool| {
        let (a, b) = (&old[j], &new[i]);
        let at_once = same_second(a, b);
        if shared == 0 {
            return false;
        }
        if shared == mine && shared == theirs && (at_once || (close && !times_differ(a, b))) {
            return true; // the same words, now with a speaker or other punctuation
        }
        let fewer = mine.min(theirs);
        if times_differ(a, b) || (b.speaker.is_some() && a.speaker != b.speaker) || !(close || at_once) {
            return shared >= 2 && shared * 4 >= fewer * 3;
        }
        shared >= if at_once { 1 } else { 2 } && shared * 2 >= fewer
    };
    let mut pairs: Vec<Pair> = vec![];
    let mut votes = vec![0u32; old.len()];
    let mut near = head;
    for i in head..new_end {
        if let Some(j) = sure[i] {
            near = j + 1;
        }
        if !parts[i].is_empty() {
            continue;
        }
        new_words[i] = Words::new(&new[i].text, &mut ids);
        let window = |at: usize| (at.saturating_sub(NEAR), at + NEAR);
        let (mut first, mut second_window) = (window(near), window(below[i]));
        if first.0 <= second_window.1 && second_window.0 <= first.1 {
            first = (first.0.min(second_window.0), first.1.max(second_window.1));
            second_window = (0, 0);
        }
        let close = |j: usize| (first.0..first.1).contains(&j) || (second_window.0..second_window.1).contains(&j);
        let mut found: Vec<usize> = vec![];
        for (w, _) in &new_words[i].left {
            let Some(list) = lines_with.get(*w as usize) else { continue };
            let mut vote = |from: usize, to: usize| {
                for &j in &list[from..to] {
                    if votes[j] == 0 {
                        found.push(j);
                    }
                    votes[j] += 1;
                }
            };
            if list.len() <= RARE {
                vote(0, list.len());
            } else {
                for (from, to) in [first, second_window] {
                    vote(list.partition_point(|&j| j < from), list.partition_point(|&j| j < to));
                }
            }
        }
        found.sort_unstable_by_key(|&j| (std::cmp::Reverse(votes[j]), j.abs_diff(near)));
        for &j in &found {
            votes[j] = 0;
        }
        found.truncate(MAX_CANDIDATES);
        if let Some(list) = second(&new[i]).and_then(|s| at_second.get(&s)) {
            let at = list.partition_point(|&j| j < near);
            for &j in &list[at.saturating_sub(4)..(at + 4).min(list.len())] {
                if !found.contains(&j) {
                    found.push(j);
                }
            }
        }
        let mut best: Option<(usize, usize)> = None;
        for j in found {
            let (mine, theirs) = (new_words[i].total, old_words[j].total);
            let shared = new_words[i].shared(&old_words[j]);
            let (at_once, close) = (same_second(&old[j], &new[i]), close(j));
            let other_speaker = new[i].speaker.is_some() && new[i].speaker != old[j].speaker;
            let score = if alike(i, j, shared, mine, theirs, close) {
                shared * 20_000 / (mine + theirs)
            } else if at_once && !other_speaker && spelled_alike(&old[j].text, &new[i].text) {
                0
            } else {
                continue;
            };
            if close && best.is_none_or(|(s, _)| score > s) {
                best = Some((score, j));
            }
            pairs.push(Pair { i, j, score, close, same_second: at_once, away: j.abs_diff(near) });
        }
        if let Some((_, j)) = best {
            near = j;
        }
    }

    // the surest pairs first; a word that was used for one line is no proof for another
    pairs.sort_by_key(|p| (std::cmp::Reverse((p.score, p.same_second)), p.away));
    for p in pairs {
        let (mine, theirs) = (&mut new_words[p.i], &mut old_words[p.j]);
        if p.score == 0 {
            // one line spelled in another way: only when neither has another partner
            if parts[p.i].is_empty() && theirs.unused() == theirs.total {
                parts[p.i].push((p.j, mine.total.max(1)));
                theirs.left.clear();
            }
            continue;
        }
        let shared = mine.shared(theirs);
        if alike(p.i, p.j, shared, mine.total, theirs.total, p.close) {
            mine.take_shared(theirs);
            parts[p.i].push((p.j, shared));
        }
    }
    // mostly the user's own words: the user's line
    for i in head..new_end {
        if parts[i].iter().map(|(_, share)| share).sum::<usize>() * 2 < new_words[i].total {
            parts[i].clear();
        }
    }
    // the short rest of a line that was split ("Evet." / "Tamam."): next to its other half, all of it from that line
    let up = (head + 1..new_end).map(|i| (i, i - 1));
    let down = (head..new_end - 1).rev().map(|i| (i, i + 1));
    for (i, beside) in up.chain(down) {
        if !parts[i].is_empty() || new_words[i].total == 0 {
            continue;
        }
        let rest_of = |j: &usize| free[*j] && !times_differ(&old[*j], &new[i]) && (new[i].speaker.is_none() || new[i].speaker == old[*j].speaker) && new_words[i].shared(&old_words[*j]) == new_words[i].total;
        if let Some(j) = parts[beside].iter().map(|(j, _)| *j).find(rest_of) {
            new_words[i].take_shared(&mut old_words[j]);
            let total = new_words[i].total;
            parts[i].push((j, total));
        }
    }
    parts
}

#[cfg(test)]
mod tests {
    use super::*;

    fn heard(text: &str, start_ms: u64) -> Segment {
        Segment { text: text.into(), start_ms: Some(start_ms), src: Some("rec-1".into()), ..Default::default() }
    }

    /// The saved text line by line: true for a line that belongs to the audio.
    fn marks(old: &[Segment], text: &str) -> Vec<bool> {
        let mut new = super::super::parse_transcript(text);
        keep_sources(old, &mut new);
        new.iter().map(|s| s.src.is_some()).collect()
    }

    fn call() -> Vec<Segment> {
        vec![heard("Hello and welcome to the weekly call", 200), heard("We ship the new version on Friday", 4_700), heard("Yes", 9_100), heard("Then let us close the meeting now", 12_300)]
    }

    #[test]
    fn a_note_with_the_time_of_a_heard_line_stays_the_users() {
        // above the line it belongs to, which is corrected in the same edit
        let rest = "[00:04] We ship the new version on Friday\n[00:09] Yes\n[00:12] Then let us close the meeting now";
        assert_eq!(marks(&call(), &format!("[00:00] Ali: benim ekim\n[00:00] Hello and welcome to the monthly call\n{rest}")), [false, true, true, true, true]);
        assert_eq!(marks(&call(), &format!("[00:00] Hello and welcome to the monthly call\n[00:00] benim ekim\n{rest}")), [true, false, true, true, true]);
        // in place of a deleted line, with and without a speaker
        assert_eq!(marks(&call(), &format!("[00:00] Ali: benim ekim\n{rest}")), [false, true, true, true]);
        assert_eq!(marks(&call(), &format!("[00:00] benim ekim\n{rest}")), [false, true, true, true]);
    }

    #[test]
    fn a_corrected_line_stays_linked() {
        let head = "[00:00] Hello and welcome to the weekly call\n[00:04] We ship the new version on Friday\n";
        let tail = "\n[00:12] Then let us close the meeting now";
        // one short word: spelled in another way, with a speaker, with other punctuation
        for short in ["Yess", "Ali: Yes", "YES!"] {
            assert_eq!(marks(&call(), &format!("{head}[00:09] {short}{tail}")), [true; 4], "{short}");
        }
        assert_eq!(marks(&call(), &format!("{head}[00:09] Milk{tail}")), [true, true, false, true]);
        // scripts without spaces
        let old = [heard("今日は天気がいいですね", 1_000)];
        assert_eq!(marks(&old, "[00:01] 今日は電気がいいですね"), [true]);
        assert_eq!(marks(&old, "[00:01] 買い物リスト"), [false]);
        // a heard "word:" is read back as a speaker
        assert_eq!(marks(&[heard("Bakın: bu önemli", 1_000), heard("x", 2_000)], "[00:01] Bakın: bu önemli\n[00:02] y"), [true, false]);
    }

    #[test]
    fn split_moved_and_joined_lines_stay_linked() {
        let (a, b, c, d) = ("[00:00] Hello and welcome to the weekly call", "[00:04] We ship the new version on Friday", "[00:09] Yes", "[00:12] Then let us close the meeting now");
        assert_eq!(marks(&call(), &format!("[00:00] Hello and welcome\n\nto the weekly call\n{b}\n{c}\n{d}")), [true; 5]);
        assert_eq!(marks(&call(), &format!("[00:00] Hello and welcome to the weekly\n\ncall\n{b}\n{c}\n{d}")), [true; 5], "one word is left over");
        assert_eq!(marks(&call(), &format!("{b}\n{a}\n{d}\n{c}")), [true; 4]);
        assert_eq!(marks(&call(), "Then let us close the meeting now\n\nWe ship the new version on Friday\n\nHello and welcome to the weekly call\n\nYes"), [true; 4]);
        assert_eq!(marks(&call(), "[00:00] Hello and welcome to the weekly call We ship the new version on Friday Yes Then let us close the meeting now"), [true]);
        // a note between the halves, and one with a few words of the line it is about
        assert_eq!(marks(&call(), &format!("[00:00] Hello and welcome\n\nbuy some milk\n\nto the weekly call\n{b}\n{c}\n{d}")), [true, false, true, true, true, true]);
        assert_eq!(marks(&call(), &format!("{a}\n{b}\n\nask who tests the new version\n{c}\n{d}")), [true, true, false, true, true]);
    }

    #[test]
    fn a_line_joined_with_a_typed_one_is_not_deleted_later() {
        let mut old = call();
        old.push(Segment { text: "remember to call the bank".into(), ..Default::default() });
        let text = "[00:00] Hello and welcome to the weekly call\n[00:04] We ship the new version on Friday\n[00:09] Yes\n[00:12] Then let us close the meeting now remember to call the bank";
        assert_eq!(marks(&old, text), [true, true, true, false]);
    }

    #[test]
    fn a_moved_or_cut_part_of_a_long_transcript_is_found() {
        let text = |n: usize| format!("this is what was said about topic{n} today");
        let old: Vec<Segment> = (0..3_000).map(|n| heard(&text(n), n as u64 * 3_000)).collect();
        let join = |lines: Vec<String>| lines.join("\n\n");
        // 2000 lines cut, the first line after the cut corrected; then the last 500 lines moved to the start
        let cut = join((0..500).chain(2_500..3_000).map(|n| if n == 2_500 { "this is what was said about topic2500 yesterday".into() } else { text(n) }).collect());
        assert!(marks(&old, &cut).iter().all(|m| *m));
        assert!(marks(&old, &join((2_500..3_000).chain(0..2_500).map(text).collect())).iter().all(|m| *m));
    }

    /// Comparing every saved line with every stored one takes more than a minute for this in a test build, the index
    /// about a second: the limit is far from both.
    #[test]
    fn a_full_rewrite_of_a_long_transcript_does_not_compare_all_lines() {
        let n = 60_000;
        let old: Vec<Segment> = (0..n).map(|k| heard(&format!("the old line number {k} of a very long meeting"), k * 1_000)).collect();
        let mut new: Vec<Segment> = (0..n).map(|k| Segment { text: format!("completely different words here, item {k}x"), ..Default::default() }).collect();
        let started = std::time::Instant::now();
        keep_sources(&old, &mut new);
        assert!(started.elapsed().as_secs() < 30, "{:?}", started.elapsed());
        assert!(new.iter().all(|s| s.src.is_none()));
    }

    #[test]
    fn many_similar_lines_find_their_own() {
        let old: Vec<Segment> = (0..2_000).map(|k| heard(&format!("the old line number {k} of a very long meeting"), k * 1_000)).collect();
        let mut new: Vec<Segment> = (0..2_000).map(|k| Segment { text: format!("the old line number {k} of a very short meeting"), start_ms: Some(k * 1_000), ..Default::default() }).collect();
        keep_sources(&old, &mut new);
        assert!(new.iter().all(|s| s.src.is_some()));
        // one short line again and again, half of them deleted, and two written anew
        let old: Vec<Segment> = (0..2_000).map(|_| heard("Evet", 1_000)).collect();
        let mut new: Vec<Segment> = std::iter::once("Hayır").chain(std::iter::repeat_n("Evet", 1_000)).chain(["Son"]).map(|t| Segment { text: t.into(), start_ms: Some(1_000), ..Default::default() }).collect();
        keep_sources(&old, &mut new);
        assert_eq!(new.iter().filter(|s| s.src.is_none()).count(), 2);
    }
}
