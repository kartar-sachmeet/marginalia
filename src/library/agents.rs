//! The Agents folder: coding agents' replies, collected on the computer by the
//! agent hub (`tools/agents/hub`) and copied into `<data>/agents`:
//!
//! ```text
//! agents/<agent key>/agent.json          name, tool, machine, parent agent, live or ended
//! agents/<agent key>/replies/<id>.pdf    one reply, typeset with wide margins for notes
//! agents/<agent key>/replies/<id>.json   its prompt, text, time and title
//! ```
//!
//! agents/<agent key>/files/<reply id>/<n>.pdf   files that reply changed or mentioned
//!
//! Like the stock library mirror, the folders are kept in step with what's on
//! disk, with as few folders as possible: "Agents" holds each working agent's
//! latest reply, named after the agent (helpers as "Helper · <name>") and shown
//! with its tool's icon; the files those replies touched are in one "Files"
//! folder, and everything older, or from agents that have quit, in "Archive".
//! Replies arrive unread.

use super::model::{AgentTag, DocumentKind, DocumentMeta, ItemId, Library};
use serde::Deserialize;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

pub const AGENTS_FOLDER_NAME: &str = "Agents";
/// Helpers sit beside the agents that started them, marked by name.
const HELPER_NAME_PREFIX: &str = "Helper · ";
const ARCHIVE_FOLDER_NAME: &str = "Archive";
const AGENT_FILE: &str = "agent.json";
/// Touched by the hub after each copy.
const ARRIVED_FILE: &str = ".arrived";
const REPLIES_DIR: &str = "replies";
const FILES_DIR: &str = "files";
const FILES_FOLDER_NAME: &str = "Files";
/// Between an agent's name and what a document is, where several agents' share a folder.
const NAME_SEPARATOR: &str = " · ";
const ENDED_STATE: &str = "ended";
const WORKING_STATUS: &str = "working";
/// Helpers of helpers nest; this bounds the walk up should the hub ever write a loop.
const MAX_TEAM_DEPTH: usize = 16;
const REPLY_EXTENSION: &str = "pdf";
const REPLY_DETAILS_EXTENSION: &str = "json";

// `Folder::stock_id` marks mirrored folders; these prefixes keep them apart from stock uuids.
const ROOT_ID: &str = "agents-root";
const ARCHIVE_ID: &str = "agents-archive";
const FILES_ID: &str = "agents-files";
/// Per-agent folders from earlier layouts; no longer made, listed so they are
/// cleaned up once emptied.
const OLD_FOLDER_PREFIXES: [&str; 5] = ["agent:", "agent-helpers:", "agent-files:", "agent-archive:", "agent-archive-helpers:"];

#[derive(Debug, Deserialize)]
struct Agent {
    key: String,
    name: String,
    agent: String,
    #[serde(default)]
    parent: Option<String>,
    #[serde(default)]
    state: String,
    #[serde(default)]
    status: String,
}

#[derive(Debug, Default, Deserialize)]
struct ReplyDetails {
    #[serde(default)]
    title: String,
    #[serde(default)]
    finished_epoch: Option<u64>,
    /// The page, from 1, with the owner's last prompt.
    #[serde(default)]
    open_page: Option<usize>,
    /// What the agent was called when it wrote this. Its title follows its
    /// task, so an archived reply keeps the one it was written under.
    #[serde(default)]
    agent_name: Option<String>,
}

/// Where an agent's reply opens, from 0: at the owner's last prompt, which is
/// on the first page unless the hub says otherwise.
pub fn opening_page(reply: &Path) -> usize {
    read_details(reply).open_page.map_or(0, |page| page.saturating_sub(1))
}

/// The details the hub wrote beside `pdf`.
fn read_details(pdf: &Path) -> ReplyDetails {
    std::fs::read_to_string(pdf.with_extension(REPLY_DETAILS_EXTENSION)).ok().and_then(|text| serde_json::from_str(&text).ok()).unwrap_or_default()
}

/// The top "Agents" folder.
pub fn is_agents_root(stock_id: Option<&str>) -> bool {
    stock_id == Some(ROOT_ID)
}

/// The key of the agent whose latest reply `id` is, if that agent is still
/// working: the first folder of the reply's path inside `dir`.
pub fn working_agent(library: &Library, id: &str, dir: &Path) -> Option<String> {
    let document = library.document(id)?;
    let in_root = document.parent.as_ref().and_then(|parent| library.folder(parent)).is_some_and(|folder| is_agents_root(folder.stock_id.as_deref()));
    let reply = document.kind.book_file().filter(|_| in_root)?.strip_prefix(dir).ok()?;
    Some(reply.components().next()?.as_os_str().to_string_lossy().into_owned())
}

/// Deletes the tablet's copy of a reply (the computer keeps its own). Without
/// this the next sync would list the reply again.
pub fn delete_reply(document: &DocumentMeta) {
    if let DocumentKind::AgentReply { file } = &document.kind {
        for path in [file.clone(), file.with_extension(REPLY_DETAILS_EXTENSION)] {
            if let Err(error) = std::fs::remove_file(&path) {
                eprintln!("marginalia: could not delete {}: {error}", path.display());
            }
        }
    }
}

/// The "Files" folder: listed agent by agent, each reply's files in the order it named them.
pub fn is_files_folder(stock_id: Option<&str>) -> bool {
    stock_id == Some(FILES_ID)
}

/// Whether a folder belongs to the Agents mirror (its replies list newest first).
pub fn is_agent_folder(stock_id: Option<&str>) -> bool {
    stock_id.is_some_and(|id| [ROOT_ID, ARCHIVE_ID, FILES_ID].contains(&id) || OLD_FOLDER_PREFIXES.iter().any(|prefix| id.starts_with(prefix)))
}

/// Brings the Agents folder up to date with `dir`. Returns how many things
/// changed (replies arrived, moved to the archive, notes reached their agent,
/// folders made or emptied), so the caller knows to save and redraw.
///
/// Each working agent has one document in Agents, its latest reply; the files
/// that reply changed or mentioned go to "Files". Older replies (and their
/// files) move to Archive, as does everything of an agent that has quit,
/// together with its helpers.
pub fn sync(library: &mut Library, dir: &Path) -> usize {
    let before = layout(library);
    let added = arrange(library, dir);
    added + usize::from(added == 0 && layout(library) != before)
}

/// Where every folder and document sits and what its card says (unread, notes
/// handed to the agent, the agent at work), to tell whether a sync changed anything on screen.
fn layout(library: &Library) -> Vec<(ItemId, String, Option<ItemId>, [bool; 3])> {
    let folders = library.folders.iter().map(|f| (f.id.clone(), f.name.clone(), f.parent.clone(), [false; 3]));
    let documents = library.documents.iter().map(|d| {
        let delivered = d.feedback.is_some_and(|sent| sent.delivered_at.is_some());
        (d.id.clone(), d.name.clone(), d.parent.clone(), [d.unread, delivered, d.agent.as_ref().is_some_and(|agent| agent.working)])
    });
    folders.chain(documents).collect()
}

/// Returns how many replies arrived.
fn arrange(library: &mut Library, dir: &Path) -> usize {
    let agents = read_agents(dir);
    forget_vanished_replies(library, dir);
    if agents.is_empty() {
        return 0;
    }
    let mut folders = Folders::new(library);
    let mut added = 0;
    for agent in agents.values() {
        let agent_dir = dir.join(&agent.key);
        let tag = AgentTag { name: agent_label(&agents, &agent.key), tool: agent.agent.clone(), working: false };
        let replies = documents_in(&agent_dir.join(REPLIES_DIR));
        let latest = replies.last().map(|(file, _)| file_stem(file));
        let live = !is_archived(&agents, &agent.key);
        let latest_tag = AgentTag { working: live && agent.status == WORKING_STATUS, ..tag.clone() };
        for (file, details) in &replies {
            let current = live && latest.as_deref() == Some(file_stem(file).as_str());
            let (id, is_new) = find_or_create(library, file, details, current);
            added += usize::from(is_new);
            note_receipt(library, &id, file);
            let (folder, name) = if current {
                (folders.root(library), tag.name.clone())
            } else {
                (folders.archive(library), name_under_agent(&tag, file, details))
            };
            place(library, &id, folder, &name, if current { &latest_tag } else { &tag }, current);
        }
        for reply_files in subfolders(&agent_dir.join(FILES_DIR)) {
            let current = live && latest.as_deref() == reply_files.file_name().and_then(|name| name.to_str());
            for (file, details) in documents_in(&reply_files) {
                let (id, _) = find_or_create(library, &file, &details, false);
                note_receipt(library, &id, &file);
                let folder = if current { folders.files(library) } else { folders.archive(library) };
                let name = name_under_agent(&tag, &file, &details);
                place(library, &id, folder, &name, &tag, current);
            }
        }
    }
    remove_empty_mirrored_folders(library);
    added
}

/// When the hub last finished copying something into `dir`.
pub fn last_arrival(dir: &Path) -> Option<std::time::SystemTime> {
    std::fs::metadata(dir.join(ARRIVED_FILE)).and_then(|marker| marker.modified()).ok()
}

/// How many unread replies are in `folder` and the folders inside it.
pub fn unread_in(library: &Library, folder: &str) -> usize {
    let here = library.documents.iter().filter(|d| d.unread && d.parent.as_deref() == Some(folder)).count();
    here + library.folders.iter().filter(|f| f.parent.as_deref() == Some(folder)).map(|f| unread_in(library, &f.id)).sum::<usize>()
}

/// Whether any agent reply is waiting to be read.
pub fn any_unread(library: &Library) -> bool {
    library.documents.iter().any(|d| d.unread && matches!(d.kind, DocumentKind::AgentReply { .. }))
}

fn read_agents(dir: &Path) -> HashMap<String, Agent> {
    let Ok(entries) = std::fs::read_dir(dir) else { return HashMap::new() };
    entries
        .flatten()
        .filter_map(|entry| {
            let text = std::fs::read_to_string(entry.path().join(AGENT_FILE)).ok()?;
            let agent: Agent = serde_json::from_str(&text).ok()?;
            Some((agent.key.clone(), agent))
        })
        .collect()
}

/// The typeset PDFs in `dir`, oldest first (names start with when they were
/// written), each with the details the hub wrote beside it.
fn documents_in(dir: &Path) -> Vec<(PathBuf, ReplyDetails)> {
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut documents: Vec<_> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.extension().and_then(|e| e.to_str()) == Some(REPLY_EXTENSION))
        .map(|pdf| {
            let details = read_details(&pdf);
            (pdf, details)
        })
        .collect();
    documents.sort_by(|a, b| a.0.cmp(&b.0));
    documents
}

fn subfolders(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut folders: Vec<_> = entries.flatten().map(|entry| entry.path()).filter(|path| path.is_dir()).collect();
    folders.sort();
    folders
}

/// The library document for `file`, made if it's new (unread when it is an
/// agent's latest reply). Returns its id and whether it was made just now.
fn find_or_create(library: &mut Library, file: &Path, details: &ReplyDetails, unread: bool) -> (ItemId, bool) {
    if let Some(existing) = library.documents.iter().find(|d| d.kind.book_file() == Some(file)) {
        return (existing.id.clone(), false);
    }
    let id = library.create_document(&title_of(file, details), DocumentKind::AgentReply { file: file.to_owned() }, None);
    if let Some(document) = library.document_mut(&id) {
        document.unread = unread;
        if let Some(finished) = details.finished_epoch {
            (document.created, document.modified) = (finished, finished);
        }
    }
    (id, true)
}

/// Notes sent back from `file` that the hub has since handed to the agent.
fn note_receipt(library: &mut Library, id: &str, file: &Path) {
    let Some(document) = library.document_mut(id) else { return };
    let Some(sent) = document.feedback.filter(|sent| sent.delivered_at.is_none()) else { return };
    if let Some(receipt) = crate::feedback::read_receipt_beside(file).filter(|receipt| receipt.sent_at.unwrap_or(0) >= sent.sent_at) {
        document.feedback = Some(super::model::SentFeedback { delivered_at: Some(receipt.delivered_epoch), ..sent });
    }
}

/// What a reply or file is called on its own: its title, else its file name.
fn title_of(file: &Path, details: &ReplyDetails) -> String {
    if details.title.is_empty() { file_stem(file) } else { details.title.clone() }
}

/// "Finish the tasks · Message 1", for folders several agents share.
fn name_under_agent(tag: &AgentTag, file: &Path, details: &ReplyDetails) -> String {
    let title = title_of(file, details);
    match &details.agent_name {
        Some(then) if tag.name.starts_with(HELPER_NAME_PREFIX) => format!("{HELPER_NAME_PREFIX}{then}{NAME_SEPARATOR}{title}"),
        Some(then) => format!("{then}{NAME_SEPARATOR}{title}"),
        None => format!("{}{NAME_SEPARATOR}{title}", tag.name),
    }
}

/// Puts a document in `folder` under `name`; one that goes to the archive no
/// longer counts as unread.
fn place(library: &mut Library, id: &str, folder: ItemId, name: &str, tag: &AgentTag, current: bool) {
    if let Some(document) = library.document_mut(id) {
        document.parent = Some(folder);
        name.clone_into(&mut document.name);
        document.agent = Some(tag.clone());
        document.unread &= current;
    }
}

fn forget_vanished_replies(library: &mut Library, dir: &Path) {
    library.documents.retain(|document| match &document.kind {
        DocumentKind::AgentReply { file } if file.starts_with(dir) => file.is_file(),
        _ => true,
    });
}

/// Mirrored folders left with nothing in them (Files or Archive while empty,
/// and the per-agent folders of earlier layouts), innermost first.
fn remove_empty_mirrored_folders(library: &mut Library) {
    loop {
        let empty: Vec<ItemId> = library
            .folders
            .iter()
            .filter(|folder| folder.stock_id.as_deref().is_some_and(|id| is_agent_folder(Some(id)) && id != ROOT_ID))
            .filter(|folder| {
                let holds = |parent: Option<&ItemId>| parent == Some(&folder.id);
                !library.documents.iter().any(|d| holds(d.parent.as_ref())) && !library.folders.iter().any(|f| holds(f.parent.as_ref()))
            })
            .map(|folder| folder.id.clone())
            .collect();
        if empty.is_empty() {
            return;
        }
        library.folders.retain(|folder| !empty.contains(&folder.id));
    }
}

fn file_stem(path: &Path) -> String {
    path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
}

/// Finds or makes the mirrored folders, by their `stock_id`.
struct Folders {
    by_mirror_id: HashMap<String, ItemId>,
}

impl Folders {
    fn new(library: &Library) -> Self {
        let by_mirror_id = library.folders.iter().filter_map(|f| Some((f.stock_id.clone()?, f.id.clone()))).collect();
        Self { by_mirror_id }
    }

    /// The folder with `mirror_id`, named `name` inside `parent`, made or moved there as needed.
    fn ensure(&mut self, library: &mut Library, mirror_id: &str, name: &str, parent: Option<ItemId>) -> ItemId {
        if let Some(id) = self.by_mirror_id.get(mirror_id) {
            if let Some(folder) = library.folders.iter_mut().find(|f| &f.id == id) {
                folder.name = name.to_owned();
                folder.parent = parent;
                return id.clone();
            }
        }
        let id = library.create_folder(name, parent);
        if let Some(folder) = library.folders.iter_mut().find(|f| f.id == id) {
            folder.stock_id = Some(mirror_id.to_owned());
        }
        self.by_mirror_id.insert(mirror_id.to_owned(), id.clone());
        id
    }

    fn root(&mut self, library: &mut Library) -> ItemId {
        self.ensure(library, ROOT_ID, AGENTS_FOLDER_NAME, None)
    }

    fn archive(&mut self, library: &mut Library) -> ItemId {
        let root = self.root(library);
        self.ensure(library, ARCHIVE_ID, ARCHIVE_FOLDER_NAME, Some(root))
    }

    fn files(&mut self, library: &mut Library) -> ItemId {
        let root = self.root(library);
        self.ensure(library, FILES_ID, FILES_FOLDER_NAME, Some(root))
    }
}

/// The agent's name; a helper's says so ("Helper · jepa-2-0").
fn agent_label(agents: &HashMap<String, Agent>, key: &str) -> String {
    let name = &agents[key].name;
    if parent_of(agents, key).is_some() {
        format!("{HELPER_NAME_PREFIX}{name}")
    } else {
        name.clone()
    }
}

fn parent_of<'a>(agents: &'a HashMap<String, Agent>, key: &str) -> Option<&'a str> {
    agents[key].parent.as_deref().filter(|parent| agents.contains_key(*parent) && *parent != key)
}

/// An agent that has quit, or whose parent (or its parent) has: the whole team goes to the archive.
fn is_archived(agents: &HashMap<String, Agent>, key: &str) -> bool {
    let mut current = Some(key);
    for _ in 0..MAX_TEAM_DEPTH {
        let Some(key) = current else { return false };
        if agents[key].state == ENDED_STATE {
            return true;
        }
        current = parent_of(agents, key);
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_details(pdf: &Path, title: &str) {
        std::fs::create_dir_all(pdf.parent().unwrap()).unwrap();
        std::fs::write(pdf, b"%PDF").unwrap();
        std::fs::write(pdf.with_extension("json"), format!(r#"{{"title":"{title}","finished_epoch":1900000000}}"#)).unwrap();
    }

    fn write_agent(dir: &Path, key: &str, json: &str, replies: &[(&str, &str)]) {
        let agent_dir = dir.join(key);
        std::fs::create_dir_all(&agent_dir).unwrap();
        std::fs::write(agent_dir.join(AGENT_FILE), json).unwrap();
        for (name, title) in replies {
            write_details(&agent_dir.join(REPLIES_DIR).join(format!("{name}.pdf")), title);
        }
    }

    /// The folder path of the document called `title`, like "Agents/paper/Files".
    fn path_of(library: &Library, title: &str) -> String {
        let document = library.documents.iter().find(|d| d.name == title).unwrap_or_else(|| panic!("no {title}"));
        let mut names = Vec::new();
        let mut folder = document.parent.clone();
        while let Some(id) = folder {
            let found = library.folder(&id).unwrap();
            names.push(found.name.clone());
            folder = found.parent.clone();
        }
        names.reverse();
        names.join("/")
    }

    #[test]
    fn only_a_working_agents_latest_reply_can_end_it_and_deleted_replies_stay_deleted() {
        let dir = std::env::temp_dir().join(format!("marginalia-agents-end-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        for reply in ["20260101T000000-a", "20260102T000000-b"] {
            write_details(&dir.join(format!("box-t1-1/replies/{reply}.pdf")), reply);
        }
        std::fs::write(dir.join("box-t1-1/agent.json"), r#"{"key":"box-t1-1","name":"Site","agent":"codex","state":"live"}"#).unwrap();
        let mut library = Library::default();
        sync(&mut library, &dir);
        let id_of = |library: &Library, stem: &str| library.documents.iter().find(|d| d.kind.book_file().is_some_and(|f| file_stem(f).ends_with(stem))).map(|d| d.id.clone());
        let (old, latest) = (id_of(&library, "-a").unwrap(), id_of(&library, "-b").unwrap());
        assert_eq!(working_agent(&library, &latest, &dir).as_deref(), Some("box-t1-1"));
        assert_eq!(working_agent(&library, &old, &dir), None);

        std::fs::write(dir.join("box-t1-1/agent.json"), r#"{"key":"box-t1-1","name":"Site","agent":"codex","state":"live","status":"working"}"#).unwrap();
        assert_eq!(sync(&mut library, &dir), 1, "its card changes when the agent gets to work");
        let working = |library: &Library, id: &str| library.document(id).unwrap().agent.as_ref().unwrap().working;
        assert!(working(&library, &latest) && !working(&library, &old));

        delete_reply(library.document(&old).unwrap());
        sync(&mut library, &dir);
        assert!(id_of(&library, "-a").is_none() && id_of(&library, "-b").is_some());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn replies_open_at_the_last_prompt() {
        let pdf = std::env::temp_dir().join(format!("marginalia-opening-test-{}.pdf", std::process::id()));
        assert_eq!(opening_page(&pdf), 0, "no details: the prompt is at the top");
        std::fs::write(pdf.with_extension("json"), r#"{"title":"Plan","open_page":7}"#).unwrap();
        assert_eq!(opening_page(&pdf), 6);
        std::fs::remove_file(pdf.with_extension("json")).unwrap();
    }

    #[test]
    fn keeps_the_latest_reply_and_archives_the_rest() {
        let dir = std::env::temp_dir().join(format!("marginalia-agents-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        write_agent(&dir, "lead", r#"{"key":"lead","name":"paper","agent":"antigravity","state":"live"}"#, &[("1-a", "First plan"), ("2-b", "Plan ready")]);
        write_details(&dir.join("lead").join(FILES_DIR).join("2-b").join("01-x.pdf"), "x.md");
        write_details(&dir.join("lead").join(FILES_DIR).join("1-a").join("01-y.pdf"), "y.rs");
        write_agent(&dir, "helper", r#"{"key":"helper","name":"fix","agent":"codex","parent":"lead","state":"live"}"#, &[("3-c", "Fixed it")]);
        write_agent(&dir, "gone", r#"{"key":"gone","name":"old","agent":"claude-code","state":"ended"}"#, &[("4-d", "Done")]);
        write_agent(&dir, "orphan", r#"{"key":"orphan","name":"sub","agent":"codex","parent":"gone","state":"live"}"#, &[("5-e", "Sub done")]);

        let earlier = dir.join("lead").join(REPLIES_DIR).join("0-z.pdf");
        write_details(&earlier, "Sketch");
        std::fs::write(earlier.with_extension("json"), r#"{"title":"Sketch","agent_name":"outline"}"#).unwrap();

        let mut library = Library::default();
        assert_eq!(sync(&mut library, &dir), 6, "replies, not their files");
        assert_eq!(sync(&mut library, &dir), 0, "a second sync changes nothing");
        assert_eq!(path_of(&library, "paper"), "Agents", "the latest reply is named after its agent");
        assert_eq!(path_of(&library, "paper · First plan"), "Agents/Archive");
        assert_eq!(path_of(&library, "outline · Sketch"), "Agents/Archive", "archived under the agent's title back then");
        assert_eq!(path_of(&library, "paper · x.md"), "Agents/Files");
        assert_eq!(path_of(&library, "paper · y.rs"), "Agents/Archive");
        assert_eq!(path_of(&library, "Helper · fix"), "Agents", "helpers sit beside their agent");
        assert_eq!(path_of(&library, "old · Done"), "Agents/Archive");
        assert_eq!(path_of(&library, "Helper · sub · Sub done"), "Agents/Archive", "a quit agent's helpers go with it");
        assert_eq!(library.folders.len(), 3, "only Agents, Files and Archive");
        let paper = library.documents.iter().find(|d| d.name == "paper").unwrap();
        assert_eq!(paper.agent, Some(AgentTag { name: "paper".into(), tool: "antigravity".into(), working: false }));

        let root = library.folders.iter().find(|f| f.stock_id.as_deref() == Some(ROOT_ID)).unwrap().id.clone();
        assert_eq!(unread_in(&library, &root), 2, "only working agents' latest replies arrive unread");
        let fixed = library.documents.iter().find(|d| d.name == "Helper · fix").unwrap().id.clone();
        library.touch(&fixed);
        assert_eq!(unread_in(&library, &root), 1, "opening a reply reads it");
        assert_eq!(library.document(&fixed).map(|d| d.created), Some(1_900_000_000), "dated when the agent finished");

        write_agent(&dir, "helper", r#"{"key":"helper","name":"fix","agent":"codex","parent":"lead","state":"ended"}"#, &[]);
        std::fs::remove_file(dir.join("lead").join(REPLIES_DIR).join("1-a.pdf")).unwrap();
        assert!(sync(&mut library, &dir) > 0, "moving to the archive counts as a change");
        assert!(library.documents.iter().all(|d| d.name != "paper · First plan"), "removed on the computer");
        assert_eq!(path_of(&library, "Helper · fix · Fixed it"), "Agents/Archive", "an agent that quit goes to the archive");

        let paper = library.documents.iter().find(|d| d.name == "paper").unwrap().id.clone();
        library.document_mut(&paper).unwrap().feedback = Some(super::super::model::SentFeedback { ink: 1, sent_at: 1_900_000_100, delivered_at: None });
        assert_eq!(sync(&mut library, &dir), 0, "nothing new while the notes are on their way");
        let receipt = dir.join("lead").join(REPLIES_DIR).join(format!("2-b{}", crate::feedback::RECEIPT_SUFFIX));
        std::fs::write(receipt, r#"{"sent_at":1900000100,"delivered_epoch":1900000105}"#).unwrap();
        assert!(sync(&mut library, &dir) > 0, "a receipt alone is a change to show");
        assert_eq!(library.document(&paper).and_then(|d| d.feedback).and_then(|sent| sent.delivered_at), Some(1_900_000_105));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
