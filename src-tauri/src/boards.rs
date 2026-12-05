//! Boards: kanban lists in `boards/<name>.md` (`type: board`), editable as Markdown.
//!
//! ```markdown
//! ## Doing
//!
//! - [ ] **T1** Show types on hover #ui #bug — @me
//!   - a note
//! ```
//!
//! Each `## ` heading is a list; moving an item under another heading moves it. Items written by
//! hand without `**T<n>**` get an id on the next save. `#words` at the end of the title are labels.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::error::{Error, Result};
use crate::vault;

/// One change at a time, so concurrent edits never drop each other.
static LOCK: Mutex<()> = Mutex::new(());

const DEFAULT_LISTS: [&str; 3] = ["Todo", "Doing", "Done"];

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Card {
    pub id: String,
    pub title: String,
    pub done: bool,
    pub owner: Option<String>,
    /// Without the `#`.
    pub labels: Vec<String>,
    pub notes: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct List {
    pub name: String,
    pub cards: Vec<Card>,
}

#[derive(Debug, Default, PartialEq, Serialize)]
pub struct Board {
    /// Everything before the first list (frontmatter, title, text), kept as is.
    #[serde(skip)]
    pub head: String,
    pub lists: Vec<List>,
}

#[derive(Debug, Default, Deserialize)]
pub struct Change {
    /// The list to move the card to.
    pub list: Option<String>,
    /// Position in that list; the end when absent.
    pub index: Option<usize>,
    pub owner: Option<String>,
    pub title: Option<String>,
    pub done: Option<bool>,
    /// Replaces the card's labels.
    pub labels: Option<Vec<String>>,
    /// Appended as a nested item.
    pub note: Option<String>,
    /// Index of a nested item to remove; applied before `note`.
    pub remove_note: Option<usize>,
}

/// A label as written after `#`: no spaces or `#`, and not a bare number such as an issue (`#12`).
fn label(s: &str) -> Option<String> {
    let l = s.trim().trim_start_matches('#').split_whitespace().collect::<Vec<_>>().join("-");
    (!l.is_empty() && !l.contains('#') && !l.chars().all(|c| c.is_ascii_digit())).then_some(l)
}

fn labels_of<S: AsRef<str>>(labels: impl IntoIterator<Item = S>) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    for l in labels.into_iter().filter_map(|l| label(l.as_ref())) {
        if !out.iter().any(|o| o.eq_ignore_ascii_case(&l)) {
            out.push(l);
        }
    }
    out
}

/// Splits the `#labels` off the end of a title.
pub fn split_labels(title: &str) -> (String, Vec<String>) {
    let mut words: Vec<&str> = title.split_whitespace().collect();
    let mut labels = vec![];
    while words.len() > 1 && let Some(w) = words.last().filter(|w| w.starts_with('#') && label(w).is_some_and(|l| l.len() + 1 == w.len())) {
        labels.insert(0, *w);
        words.pop();
    }
    (words.join(" "), labels_of(labels))
}

fn parse_card(item: &str, done: bool) -> Card {
    let (id, rest) = match item.strip_prefix("**").and_then(|r| r.split_once("**")) {
        Some((id, rest)) => (id.trim().to_string(), rest.trim()),
        None => (String::new(), item.trim()),
    };
    let (title, owner) = match rest.rsplit_once(" — @") {
        Some((t, o)) if !o.contains(' ') => (t.trim(), Some(o.trim().to_string())),
        _ => (rest, None),
    };
    let (title, labels) = split_labels(title);
    Card { id, title, done, owner, labels, notes: vec![] }
}

/// The query that picks the headings and list items out of the Markdown.
const PARSE_QUERY: &str = include_str!("boards.mq");

/// Splits the Markdown with mq (`boards.mq`). mq says what each node is and where it is; the text of
/// a heading or item is the source line itself, so nothing is re-rendered or escaped. The card's own
/// syntax is read by `parse_card`.
pub fn parse(text: &str) -> Result<Board> {
    let mut engine = mq_lang::DefaultEngine::default();
    engine.load_builtin_module();
    engine.set_timeout(std::time::Duration::from_secs(10));
    let input = mq_lang::parse_markdown_input(text).map_err(|e| Error::Mq(e.to_string()))?;
    let nodes = engine.eval(PARSE_QUERY, input.into_iter()).map_err(|e| Error::Mq(format!("{e:?}")))?;

    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    let mut b = Board::default();
    // A list nested on its item's own line (`- 1) text`, `- - text`) is a second node on the same line;
    // only the first is read, or each save would write the line once more.
    let mut last_line = 0;
    for value in nodes {
        let mq_lang::RuntimeValue::Markdown(node, _) = value else { continue };
        let Some(n) = node.position().map(|p| p.start.line as usize) else { continue };
        if n == last_line {
            continue;
        }
        last_line = n;
        let Some(line) = lines.get(n.wrapping_sub(1)).copied() else { continue };
        let line = line.trim_end_matches(['\n', '\r']);
        match &*node {
            mq_markdown::Node::Heading(h) if h.depth == 2 => {
                if b.lists.is_empty() {
                    // Everything before the first list is kept as written.
                    b.head = lines[..(node.position().unwrap().start.line as usize - 1)].concat();
                }
                b.lists.push(List { name: line.trim_start_matches('#').trim().to_string(), cards: vec![] });
            }
            mq_markdown::Node::List(l) => {
                let Some(list) = b.lists.last_mut() else { continue };
                let item = line.trim_start();
                let item = item.strip_prefix("- ").or_else(|| item.strip_prefix("* ")).or_else(|| item.strip_prefix("+ ")).unwrap_or(item);
                if l.level == 0 {
                    let item = item.strip_prefix("[ ] ").or_else(|| item.strip_prefix("[x] ")).or_else(|| item.strip_prefix("[X] ")).unwrap_or(item);
                    list.cards.push(parse_card(item, l.checked == Some(true)));
                } else if let Some(c) = list.cards.last_mut() {
                    c.notes.push(item.trim().into());
                }
            }
            _ => {}
        }
    }
    // Ids for items written by hand.
    let mut next = b.max_id();
    for c in b.lists.iter_mut().flat_map(|l| l.cards.iter_mut()).filter(|c| c.id.is_empty()) {
        next += 1;
        c.id = format!("T{next}");
    }
    Ok(b)
}

pub fn render(b: &Board) -> String {
    let mut out = b.head.trim_end().to_string();
    for l in &b.lists {
        out.push_str(&format!("\n\n## {}", l.name));
        if !l.cards.is_empty() {
            out.push('\n');
        }
        for c in &l.cards {
            let owner = c.owner.as_ref().map(|o| format!(" — @{o}")).unwrap_or_default();
            let labels: String = c.labels.iter().map(|l| format!(" #{l}")).collect();
            out.push_str(&format!("\n- [{}] **{}** {}{labels}{owner}", if c.done { "x" } else { " " }, c.id, c.title));
            for n in &c.notes {
                out.push_str(&format!("\n  - {}", n.replace('\n', " ")));
            }
        }
    }
    out.push('\n');
    out
}

impl Board {
    fn max_id(&self) -> u32 {
        self.lists.iter().flat_map(|l| &l.cards).filter_map(|c| c.id.strip_prefix('T')?.parse().ok()).max().unwrap_or(0)
    }

    fn list_index(&self, name: &str) -> Result<usize> {
        let n = name.trim().to_lowercase();
        self.lists.iter().position(|l| l.name.to_lowercase() == n).ok_or_else(|| {
            let names: Vec<_> = self.lists.iter().map(|l| l.name.as_str()).collect();
            Error::Other(format!("no list \"{name}\"; lists: {}", names.join(", ")))
        })
    }

    /// Removes a card, returning it with the list it was in.
    fn take(&mut self, id: &str) -> Result<(usize, usize, Card)> {
        for (li, l) in self.lists.iter_mut().enumerate() {
            if let Some(ci) = l.cards.iter().position(|c| c.id.eq_ignore_ascii_case(id)) {
                return Ok((li, ci, l.cards.remove(ci)));
            }
        }
        Err(Error::Other(format!("no card {id}")))
    }
}

/// Reads, edits and writes a board under the lock.
fn edit<T>(path: &Path, f: impl FnOnce(&mut Board) -> Result<T>) -> Result<T> {
    let _lock = LOCK.lock().unwrap();
    let mut b = read(path)?;
    let out = f(&mut b)?;
    write(path, &b)?;
    Ok(out)
}

/// The lists, card ids and note counts: what a save must keep. Text may be tidied (spaces trimmed,
/// `#labels` and `— @owner` read out of a title), but nothing may appear or vanish.
fn shape(b: &Board) -> Vec<(&str, Vec<(&str, usize)>)> {
    b.lists.iter().map(|l| (l.name.as_str(), l.cards.iter().map(|c| (c.id.as_str(), c.notes.len())).collect())).collect()
}

/// Renders the board and writes it only if it reads back as the same board. A parse that does not
/// match render would otherwise change the file on every save; refusing the save keeps the board as
/// it was, so one bad card cannot grow it until it no longer opens.
fn write(path: &Path, b: &Board) -> Result<()> {
    let text = render(b);
    let back = parse(&text)?;
    if shape(&back) != shape(b) {
        let cards = || back.lists.iter().flat_map(|l| &l.cards);
        let card = b.lists.iter().flat_map(|l| &l.cards).find(|c| cards().find(|d| d.id == c.id).is_none_or(|d| d.notes.len() != c.notes.len()));
        return Err(Error::Other(match card {
            Some(c) => format!("not saved: card {} would not read back as written; check its title and notes", c.id),
            None => "not saved: the board would not read back as written".into(),
        }));
    }
    // Written beside it and renamed, so a failed write never leaves half a board.
    let tmp = path.with_extension("md.tmp");
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, path)?;
    Ok(())
}

pub fn read(path: &Path) -> Result<Board> {
    parse(&crate::vault::read_text(path)?)
}

/// Creates `boards/<name>.md` with `lists` (Todo, Doing and Done when empty). Returns its path.
pub fn create(vault: &Path, name: &str, lists: &[String]) -> Result<PathBuf> {
    let name = name.trim().trim_end_matches(".md");
    if name.is_empty() {
        return Err(Error::Other("a board needs a name".into()));
    }
    let rel = format!("boards/{name}.md");
    if name.split('/').any(|p| p == "..") {
        return Err(Error::OutsideVault(rel));
    }
    std::fs::create_dir_all(vault.join(&rel).parent().unwrap())?;
    let path = vault::resolve(vault, &rel)?;
    if path.exists() {
        return Err(Error::Other(format!("already exists: {rel}")));
    }
    let title = Path::new(name).file_name().unwrap_or_default().to_string_lossy().into_owned();
    let b = Board {
        head: format!(
            "---\nid: {}\ntype: board\ntitle: {}\ncreated: {}\n---\n# {title}\n",
            vault::new_id(),
            serde_json::to_string(&title).unwrap(),
            vault::now()
        ),
        lists: {
            let given: Vec<&str> = lists.iter().map(|n| n.trim()).filter(|n| !n.is_empty()).collect();
            let names = if given.is_empty() { DEFAULT_LISTS.to_vec() } else { given };
            let mut seen = std::collections::HashSet::new();
            names.into_iter().filter(|n| seen.insert(n.to_lowercase())).map(|n| List { name: n.to_string(), cards: vec![] }).collect()
        },
    };
    write(&path, &b)?;
    Ok(path)
}

/// Every board with its lists and card counts.
pub fn list(vault: &Path) -> Vec<Value> {
    vault::list_files(vault)
        .into_iter()
        .filter(|f| f.kind.as_deref() == Some("board"))
        .map(|f| {
            let b = read(Path::new(&f.path)).unwrap_or_default();
            let lists: Vec<_> = b.lists.iter().map(|l| json!({"name": l.name, "cards": l.cards.len()})).collect();
            json!({"path": f.path, "rel": f.rel, "title": f.title, "lists": lists})
        })
        .collect()
}

/// What `read_board` and `search_cards` keep. Absent fields match every card.
#[derive(Debug, Default)]
pub struct Filter {
    /// Cards with every one of these labels, case-insensitive, with or without the `#`.
    pub labels: Vec<String>,
    pub owner: Option<String>,
    pub done: Option<bool>,
}

impl Filter {
    pub fn from_params(p: &Value) -> Self {
        let mut labels: Vec<String> = p["labels"].as_array().into_iter().flatten().filter_map(|l| l.as_str().map(String::from)).collect();
        labels.extend(p["label"].as_str().map(String::from));
        Filter {
            labels: labels_of(labels),
            owner: p["owner"].as_str().map(|o| o.trim().trim_start_matches('@').to_lowercase()).filter(|o| !o.is_empty()),
            done: p["done"].as_bool(),
        }
    }

    fn matches(&self, c: &Card) -> bool {
        self.labels.iter().all(|l| c.labels.iter().any(|x| x.eq_ignore_ascii_case(l)))
            && self.owner.as_ref().is_none_or(|o| c.owner.as_ref().is_some_and(|x| x.to_lowercase() == *o))
            && self.done.is_none_or(|d| c.done == d)
    }
}

/// The board with only the cards that match; every list stays, so the columns keep their place.
pub fn filtered(mut b: Board, f: &Filter) -> Board {
    for l in &mut b.lists {
        l.cards.retain(|c| f.matches(c));
    }
    b
}

/// The matching cards of every board, each with its board and list.
pub fn search(vault: &Path, f: &Filter) -> Vec<Value> {
    let mut out = vec![];
    for file in vault::list_files(vault).into_iter().filter(|f| f.kind.as_deref() == Some("board")) {
        let Ok(b) = read(Path::new(&file.path)) else { continue };
        for l in b.lists {
            for c in l.cards.into_iter().filter(|c| f.matches(c)) {
                let mut v = json!(c);
                v["board"] = json!(file.rel);
                v["list"] = json!(l.name);
                out.push(v);
            }
        }
    }
    out
}

/// A board by path, vault-relative path, title or file name; the only board when `board` is empty.
pub fn find(vault: &Path, board: &str) -> Result<PathBuf> {
    let boards: Vec<_> = vault::list_files(vault).into_iter().filter(|f| f.kind.as_deref() == Some("board")).collect();
    let b = board.trim().trim_end_matches(".md").to_lowercase();
    let found = if b.is_empty() && boards.len() == 1 {
        boards.first()
    } else {
        boards.iter().find(|f| {
            let stem = Path::new(&f.rel).file_stem().map(|s| s.to_string_lossy().to_lowercase());
            f.path.trim_end_matches(".md").to_lowercase() == b
                || f.rel.trim_end_matches(".md").to_lowercase() == b
                || f.title.as_deref().map(str::to_lowercase).as_deref() == Some(b.as_str())
                || stem.as_deref() == Some(b.as_str())
        })
    };
    found.map(|f| PathBuf::from(&f.path)).ok_or_else(|| {
        let names: Vec<_> = boards.iter().map(|f| f.rel.as_str()).collect();
        Error::Other(format!("no board \"{board}\"; boards: {}", if names.is_empty() { "none".into() } else { names.join(", ") }))
    })
}

/// Adds a card to `list` (the first list when absent).
pub fn add(path: &Path, title: &str, list: Option<&str>, owner: Option<&str>, note: Option<&str>) -> Result<Card> {
    let (title, labels) = split_labels(&title.replace('\n', " "));
    if title.is_empty() {
        return Err(Error::Other("a card needs a title".into()));
    }
    edit(path, |b| {
        let li = match list.filter(|l| !l.trim().is_empty()) {
            Some(l) => b.list_index(l)?,
            None if b.lists.is_empty() => return Err(Error::Other("the board has no lists".into())),
            None => 0,
        };
        let card = Card {
            id: format!("T{}", b.max_id() + 1),
            title,
            done: false,
            owner: owner.map(str::trim).filter(|o| !o.is_empty()).map(str::to_string),
            labels,
            notes: note.map(str::trim).filter(|n| !n.is_empty()).map(|n| vec![n.to_string()]).unwrap_or_default(),
        };
        b.lists[li].cards.push(card.clone());
        Ok(card)
    })
}

/// Moves and edits a card. Moving into a list named Done checks it, moving out unchecks it.
pub fn update(path: &Path, id: &str, change: Change) -> Result<Card> {
    edit(path, |b| {
        let (from, at, mut c) = b.take(id)?;
        let to = match &change.list {
            Some(l) => b.list_index(l)?,
            None => from,
        };
        if to != from {
            c.done = b.lists[to].name.eq_ignore_ascii_case("done");
        }
        if let Some(d) = change.done {
            c.done = d;
        }
        if let Some(o) = &change.owner {
            c.owner = Some(o.trim().to_string()).filter(|o| !o.is_empty());
        }
        if let Some(t) = change.title.as_deref().map(|t| split_labels(&t.replace('\n', " "))).filter(|(t, _)| !t.is_empty()) {
            c.title = t.0;
            // `#labels` typed at the end of a title are added.
            c.labels = labels_of(c.labels.iter().chain(&t.1));
        }
        if let Some(l) = &change.labels {
            c.labels = labels_of(l);
        }
        if let Some(i) = change.remove_note.filter(|&i| i < c.notes.len()) {
            c.notes.remove(i);
        }
        if let Some(n) = change.note.as_deref().map(str::trim).filter(|n| !n.is_empty()) {
            c.notes.push(n.to_string());
        }
        let cards = &mut b.lists[to].cards;
        let index = change.index.unwrap_or(if to == from { at } else { cards.len() }).min(cards.len());
        cards.insert(index, c.clone());
        Ok(c)
    })
}

pub fn remove(path: &Path, id: &str) -> Result<()> {
    edit(path, |b| b.take(id).map(|_| ()))
}

pub fn add_list(path: &Path, name: &str) -> Result<()> {
    let name = name.trim().to_string();
    edit(path, |b| {
        if name.is_empty() || b.list_index(&name).is_ok() {
            return Err(Error::Other(format!("list \"{name}\" is empty or exists")));
        }
        b.lists.push(List { name, cards: vec![] });
        Ok(())
    })
}

pub fn rename_list(path: &Path, from: &str, to: &str) -> Result<()> {
    let to = to.trim().to_string();
    edit(path, |b| {
        let i = b.list_index(from)?;
        if to.is_empty() || b.list_index(&to).is_ok_and(|j| j != i) {
            return Err(Error::Other(format!("list \"{to}\" is empty or exists")));
        }
        b.lists[i].name = to;
        Ok(())
    })
}

/// Moves a list by `delta` places.
pub fn move_list(path: &Path, name: &str, delta: i32) -> Result<()> {
    edit(path, |b| {
        let i = b.list_index(name)?;
        let j = (i as i32 + delta).clamp(0, b.lists.len() as i32 - 1) as usize;
        let l = b.lists.remove(i);
        b.lists.insert(j, l);
        Ok(())
    })
}

/// Moves a list to position `index`.
pub fn move_list_to(path: &Path, name: &str, index: usize) -> Result<()> {
    edit(path, |b| {
        let i = b.list_index(name)?;
        let l = b.lists.remove(i);
        b.lists.insert(index.min(b.lists.len()), l);
        Ok(())
    })
}

/// Removes an empty list.
pub fn remove_list(path: &Path, name: &str) -> Result<()> {
    edit(path, |b| {
        let i = b.list_index(name)?;
        if !b.lists[i].cards.is_empty() {
            return Err(Error::Other(format!("list \"{name}\" still has cards; move them first")));
        }
        b.lists.remove(i);
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hand_written_items_get_ids_and_round_trip() {
        let b = parse("# B\n\n## Ideas\n\n- [ ] **T3** Old — @me\n  - n\n- [ ] new one\n\n## Done\n\n- [x] finished\n").unwrap();
        assert_eq!(b.lists.len(), 2);
        assert_eq!(b.lists[0].cards[1].id, "T4");
        assert_eq!(b.lists[1].cards[0], Card { id: "T5".into(), title: "finished".into(), done: true, owner: None, labels: vec![], notes: vec![] });
        assert_eq!(parse(&render(&b)).unwrap(), b);
    }

    #[test]
    fn a_heading_inside_a_code_block_is_not_a_list() {
        let b = parse("---\ntype: board\n---\n# B\n\n```\n## no\n```\n\n## Todo\n\n- [ ] **T1** A\n  - n\n").unwrap();
        assert_eq!(b.lists.len(), 1);
        assert!(b.head.contains("## no") && b.head.ends_with("```\n\n"));
        assert_eq!(b.lists[0].cards[0].notes, ["n"]);
    }

    #[test]
    fn a_note_that_starts_like_a_list_is_read_once() {
        let text = "## Todo\n\n- [ ] **T1** a\n  - 1) one 2) two\n  - - dash\n";
        let b = parse(text).unwrap();
        assert_eq!(b.lists[0].cards[0].notes, ["1) one 2) two", "- dash"]);
        assert_eq!(parse(&render(&b)).unwrap().lists, b.lists);
    }

    #[test]
    fn a_save_that_would_not_read_back_is_refused() {
        let dir = std::env::temp_dir().join(format!("marq-board-guard-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("b.md");
        std::fs::write(&path, "## Todo\n\n- [ ] **T1** a\n").unwrap();
        // `---` under an item is a rule, not a note: it would be lost on the next read.
        let e = update(&path, "T1", Change { note: Some("---".into()), ..Default::default() }).unwrap_err();
        assert!(e.to_string().contains("T1"), "{e}");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "## Todo\n\n- [ ] **T1** a\n");
        // Notes that look like lists are kept, and saving again changes nothing.
        for n in ["1) one 2) two", "- - dash", "* star", "+ plus", "1. one", "# h", "> q", "[ ] box"] {
            update(&path, "T1", Change { note: Some(n.into()), ..Default::default() }).unwrap();
        }
        let once = std::fs::read_to_string(&path).unwrap();
        add(&path, "b", None, None, None).unwrap();
        remove(&path, "T2").unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), once);
        assert_eq!(read(&path).unwrap().lists[0].cards[0].notes.len(), 8);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn brackets_and_underscores_are_kept_as_written() {
        let text = "## A\n\n- [ ] **T1** a [x] b \\[e\\] _u_ x_y\n  - see [[Note]] and [L](a.md)\n";
        let b = parse(text).unwrap();
        assert_eq!(b.lists[0].cards[0].title, "a [x] b \\[e\\] _u_ x_y");
        assert_eq!(b.lists[0].cards[0].notes, ["see [[Note]] and [L](a.md)"]);
        assert!(render(&b).ends_with(&format!("\n\n{text}")));
    }

    #[test]
    fn labels_end_the_title() {
        let b = parse("## Todo\n\n- [ ] **T1** Fix #12 crash #bug #ui — @me\n- [ ] #only\n").unwrap();
        let c = &b.lists[0].cards[0];
        assert_eq!((c.title.as_str(), c.labels.as_slice(), c.owner.as_deref()), ("Fix #12 crash", &["bug".to_string(), "ui".into()][..], Some("me")));
        assert_eq!(b.lists[0].cards[1].title, "#only");
        assert_eq!(parse(&render(&b)).unwrap().lists, b.lists);
        assert_eq!(split_labels("Ship it #v2 #12"), ("Ship it #v2 #12".into(), vec![]));
        assert_eq!(labels_of(["#Bug", "bug", " needs review ", "7"]), ["Bug", "needs-review"]);
    }

    #[test]
    fn creates_a_board_with_given_lists() {
        let dir = tempfile::tempdir().unwrap();
        let v = &dir.path().canonicalize().unwrap();
        let lists = ["Backlog", " ", "Review", "backlog", "Shipped"].map(String::from);
        let p = create(v, "release", &lists).unwrap();
        let names: Vec<_> = read(&p).unwrap().lists.into_iter().map(|l| l.name).collect();
        assert_eq!(names, ["Backlog", "Review", "Shipped"]);
        assert!(create(v, "release", &[]).is_err());
    }

    #[test]
    fn filters_cards_by_label_owner_and_done() {
        let dir = tempfile::tempdir().unwrap();
        let v = &dir.path().canonicalize().unwrap();
        let p = create(v, "work", &[]).unwrap();
        add(&p, "Write docs #docs #Urgent", None, Some("me"), None).unwrap();
        add(&p, "Fix bug #bug", Some("Doing"), None, None).unwrap();
        let f = Filter::from_params(&json!({"labels": ["#urgent"], "label": "docs"}));
        assert_eq!(filtered(read(&p).unwrap(), &f).lists.iter().map(|l| l.cards.len()).collect::<Vec<_>>(), [1, 0, 0]);
        assert_eq!(search(v, &Filter::from_params(&json!({"owner": "@Me"}))).len(), 1);
        let hits = search(v, &Filter::from_params(&json!({"label": "bug"})));
        assert_eq!((hits[0]["list"].as_str(), hits[0]["board"].as_str(), hits[0]["id"].as_str()), (Some("Doing"), Some("boards/work.md"), Some("T2")));
        assert_eq!(search(v, &Filter::from_params(&json!({"done": true}))).len(), 0);
        assert_eq!(search(v, &Filter::default()).len(), 2);
    }

    #[test]
    fn creates_finds_and_edits_a_board() {
        let dir = tempfile::tempdir().unwrap();
        let v = &dir.path().canonicalize().unwrap();
        let p = create(v, "work", &[]).unwrap();
        assert_eq!(find(v, "").unwrap(), p);
        assert_eq!(find(v, "Work").unwrap(), p);
        let t = add(&p, "Write docs #docs", None, Some("me"), Some("start with SPEC")).unwrap();
        assert_eq!((t.id.as_str(), t.title.as_str(), t.labels.as_slice()), ("T1", "Write docs", &["docs".to_string()][..]));
        let t = update(&p, "T1", Change { labels: Some(vec![]), ..Default::default() }).unwrap();
        assert!(t.labels.is_empty());
        add_list(&p, "Review").unwrap();
        move_list(&p, "Review", -1).unwrap();
        let t = update(&p, "t1", Change { list: Some("done".into()), ..Default::default() }).unwrap();
        assert!(t.done);
        assert!(update(&p, "T1", Change { list: Some("later".into()), ..Default::default() }).is_err());
        let text = crate::vault::read_text(&p).unwrap();
        assert!(text.contains("type: board") && text.contains("## Review\n\n## Done\n\n- [x] **T1** Write docs — @me\n  - start with SPEC"));
        let t = update(&p, "T1", Change { note: Some("[Spec](../notes/spec.md)".into()), ..Default::default() }).unwrap();
        assert_eq!(t.notes, ["start with SPEC", "[Spec](../notes/spec.md)"]);
        let t = update(&p, "T1", Change { remove_note: Some(0), ..Default::default() }).unwrap();
        assert_eq!(t.notes, ["[Spec](../notes/spec.md)"]);
        assert_eq!(read(&p).unwrap().lists[3].cards[0].notes, t.notes);
        assert!(remove_list(&p, "Done").is_err());
        rename_list(&p, "Review", "In review").unwrap();
        move_list_to(&p, "In review", 0).unwrap();
        move_list_to(&p, "In review", 2).unwrap();
        remove(&p, "T1").unwrap();
        remove_list(&p, "Done").unwrap();
        let names: Vec<_> = read(&p).unwrap().lists.into_iter().map(|l| l.name).collect();
        assert_eq!(names, ["Todo", "Doing", "In review"]);
    }
}
