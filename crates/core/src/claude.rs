//! What Claude Code is doing, for the bubble beside the island.
//!
//! Claude Code posts its hook events as JSON to a listener on this PC (`adacik_net::claude`). This
//! module reads them, keeps the list of sessions and edits Claude's settings file, where the hooks
//! are registered. Pure: no sockets, no files, no clock.

use serde_json::{Map, Value, json};
use crate::{say, sayf};

/// Not a port another program is known for; Claude's settings name it, so it has to stay the same.
pub const PORT: u16 = 8322;
pub const PATH: &str = "/claude";
/// The header with the secret that tells Claude's messages from anybody else's.
pub const HEADER: &str = "X-Adacik";
/// How long Claude waits for an answer from the island, in seconds. Its own question stays open in
/// the Claude app all the while.
pub const ASK_SECS: u64 = 600;
/// The hook events, each with its timeout in seconds. No per-tool events: they would cost a message
/// for every single step.
const HOOKS: [(&str, u64); 6] = [
    ("UserPromptSubmit", 2),
    ("PermissionRequest", ASK_SECS),
    ("Stop", 2),
    ("StopFailure", 2),
    ("Interrupt", 2),
    ("SessionEnd", 1),
];
/// Longer than this is not shown whole, and then it cannot be allowed from the island either.
const TEXT_MAX: usize = 6000;
/// Finished sessions stay until the user has seen them, but no more than this many.
const KEPT: usize = 6;
/// How long a job in the background counts as work after its turn, in milliseconds. Claude starts a
/// new turn when it ends, but nobody says that the user has stopped it, and a server never ends.
const BEHIND_MAX: i64 = 30 * 60 * 1000;

fn url() -> String {
    format!("http://127.0.0.1:{PORT}{PATH}")
}

/// One hook event. `cwd` stands in for a session without a name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Msg {
    pub session: String,
    pub cwd: String,
    pub what: What,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum What {
    Working,
    Ask(Ask),
    /// Claude asks something; without a [`Quiz`] only its own app can answer it.
    Question(Option<Quiz>),
    Done,
    /// The turn is over, but something Claude started in it still runs.
    Behind,
    Failed(&'static str),
    /// Stopped by the user, who does not need to be told.
    Stopped,
    Ended,
}

/// A permission Claude wants.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ask {
    pub title: String,
    /// All of what would be allowed.
    pub text: String,
    /// `text` is cut; what is not seen must not be allowed.
    pub cut: bool,
}

/// Up to four questions, answered together.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Quiz {
    pub items: Vec<Item>,
    /// Goes back to Claude with the answers in it.
    input: Value,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    pub text: String,
    pub multi: bool,
    pub choices: Vec<Choice>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Choice {
    pub label: String,
    pub about: String,
    pub look: Look,
}

/// What Claude shows for a choice.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Look {
    Nothing,
    /// Code, or a sketch made of characters.
    Text(String),
    /// A page or a picture: only the Claude app can draw it.
    Drawing,
}

/// The answer to one [`Item`]: the choices taken, and the user's own words.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Pick {
    pub chosen: Vec<usize>,
    pub own: String,
}

impl Quiz {
    fn read(input: &Value) -> Option<Quiz> {
        let one = |s: &Value, max: usize| -> Option<String> {
            let (text, cut) = plain(s.as_str()?.trim(), max);
            // What is not seen whole cannot be answered here.
            (!cut).then_some(text)
        };
        let items: Vec<Item> = input["questions"]
            .as_array()?
            .iter()
            .map(|q| {
                let choices = q["options"].as_array()?.iter().map(|o| {
                    Some(Choice {
                        label: one(&o["label"], 200).filter(|l| !l.is_empty())?,
                        about: if o["description"].is_null() { String::new() } else { one(&o["description"], 600)? },
                        look: look(o["preview"].as_str().unwrap_or("")),
                    })
                });
                Some(Item {
                    text: one(&q["question"], 1200).filter(|t| !t.is_empty())?,
                    multi: q["multiSelect"].as_bool() == Some(true),
                    choices: choices.collect::<Option<_>>()?,
                })
            })
            .collect::<Option<_>>()?;
        // The answers go by the text of the question.
        let same = |i: &usize| (0..*i).any(|j| input["questions"][j]["question"] == input["questions"][*i]["question"]);
        let odd = items.is_empty() || (0..items.len()).any(|i| same(&i)) || items.iter().any(|i| i.choices.len() > 12);
        (!odd).then(|| Quiz { items, input: input.clone() })
    }

    /// The answer to `PermissionRequest`: one pick for each item.
    pub fn answer(&self, picks: &[Pick]) -> String {
        let mut answers = Map::new();
        for (q, p) in self.input["questions"].as_array().into_iter().flatten().zip(picks) {
            // Claude's own words, not the ones made harmless for the screen.
            let labels = p.chosen.iter().filter_map(|i| q["options"][i]["label"].as_str());
            let all: Vec<&str> = labels.chain(Some(p.own.trim()).filter(|o| !o.is_empty())).collect();
            answers.insert(q["question"].as_str().unwrap_or("").to_string(), all.join(", ").into());
        }
        let mut input = self.input.clone();
        input["answers"] = answers.into();
        decision(json!({"behavior": "allow", "updatedInput": input}))
    }
}

fn look(preview: &str) -> Look {
    let text = preview.trim_matches(['\n', '\r']).trim_end();
    let first = text.trim_start();
    let page = first.starts_with("<") && first[1..].starts_with(|c: char| c.is_ascii_alphabetic() || c == '!');
    if first.is_empty() {
        Look::Nothing
    } else if page || first.starts_with("![") {
        Look::Drawing
    } else {
        // Without the marks around a block of code.
        let lines: Vec<&str> = text.lines().filter(|l| !l.trim_start().starts_with("```")).collect();
        let (text, cut) = plain(&lines.join("\n"), TEXT_MAX);
        Look::Text(if cut { text + "…" } else { text })
    }
}

/// `None` for an event that is not ours or makes no sense.
pub fn message(body: &[u8]) -> Option<Msg> {
    let v: Value = serde_json::from_slice(body).ok()?;
    let s = |k: &str| v[k].as_str().unwrap_or("");
    let session = Some(s("session_id")).filter(|s| !s.is_empty())?.to_string();
    let what = match s("hook_event_name") {
        "UserPromptSubmit" => What::Working,
        "PermissionRequest" => match s("tool_name") {
            // These need the answer itself, not a yes.
            "AskUserQuestion" => What::Question(Quiz::read(&v["tool_input"])),
            "ExitPlanMode" => What::Question(None),
            tool => What::Ask(ask(tool, &v["tool_input"])),
        },
        "Stop" => {
            let runs = |t: &Value| matches!(t["status"].as_str(), Some("running" | "pending"));
            if v["background_tasks"].as_array().is_some_and(|t| t.iter().any(runs)) { What::Behind } else { What::Done }
        }
        "StopFailure" => What::Failed(match s("error") {
            "rate_limit" => say!("limit doldu", "limit reached"),
            "authentication_failed" | "oauth_org_not_allowed" => say!("giriş gerekiyor", "sign-in needed"),
            _ => say!("hata verdi", "failed"),
        }),
        "Interrupt" => What::Stopped,
        "SessionEnd" => What::Ended,
        _ => return None,
    };
    Some(Msg { session, cwd: s("cwd").to_string(), what })
}

fn ask(tool: &str, input: &Value) -> Ask {
    let s = |k: &str| input[k].as_str().unwrap_or("");
    let (title, text) = match tool {
        "Bash" | "PowerShell" | "Monitor" if !s("command").is_empty() => (say!("Komut çalıştırmak istiyor", "Wants to run a command").into(), s("command").to_string()),
        "Write" => (say!("Dosya yazmak istiyor", "Wants to write a file").into(), format!("{}\n\n{}", s("file_path"), s("content"))),
        "Edit" => {
            let all = if input["replace_all"].as_bool() == Some(true) { " (hepsi)" } else { "" };
            (say!("Dosya değiştirmek istiyor", "Wants to change a file").into(), format!("{}{all}\n\n− {}\n\n+ {}", s("file_path"), s("old_string"), s("new_string")))
        }
        "Read" => (say!("Dosya okumak istiyor", "Wants to read a file").into(), s("file_path").to_string()),
        "WebFetch" => (say!("Web sayfası açmak istiyor", "Wants to open a web page").into(), s("url").to_string()),
        "WebSearch" => (say!("Web’de aramak istiyor", "Wants to search the web").into(), s("query").to_string()),
        _ => (sayf!("{} kullanmak istiyor", "Wants to use {}", plain(tool.rsplit("__").next().unwrap_or(tool), 40).0), String::new()),
    };
    // A tool with fields this does not know, or without the one it should have: everything it gets.
    let known: &[&str] = match tool {
        "Bash" | "PowerShell" | "Monitor" => &["command", "description", "timeout", "run_in_background"],
        "Write" => &["file_path", "content"],
        "Edit" => &["file_path", "old_string", "new_string", "replace_all"],
        "Read" => &["file_path", "offset", "limit", "pages"],
        "WebFetch" => &["url", "prompt"],
        "WebSearch" => &["query"],
        _ => &[],
    };
    let rest: Map<String, Value> =
        input.as_object().into_iter().flatten().filter(|(k, _)| !known.contains(&k.as_str())).map(|(k, v)| (k.clone(), v.clone())).collect();
    let mut all = text;
    if !rest.is_empty() {
        if !all.is_empty() {
            all.push_str("\n\n");
        }
        all.push_str(&serde_json::to_string_pretty(&rest).unwrap_or_default());
    }
    let (text, cut) = plain(all.trim_end(), TEXT_MAX);
    Ask { title, text, cut }
}

/// Text that looks like what it is: characters that are invisible or turn the reading direction
/// around could make a command look like another one. Also says whether it was cut.
fn plain(s: &str, max: usize) -> (String, bool) {
    let mut out = String::new();
    for (i, c) in s.replace("\r\n", "\n").chars().enumerate() {
        if i == max {
            return (out, true);
        }
        let hidden = matches!(c, '\u{ad}' | '\u{61c}' | '\u{180e}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}'
            | '\u{2060}'..='\u{206f}' | '\u{3164}' | '\u{feff}' | '\u{fff9}'..='\u{fffb}' | '\u{e0000}'..='\u{e007f}');
        out.push(if hidden || c.is_control() && c != '\n' && c != '\t' { '\u{fffd}' } else { c });
    }
    (out, false)
}

/// The listener's news for the UI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum News {
    /// `id` names the permission or the question, `app` the session in the Claude app.
    Event { id: u32, name: String, app: String, msg: Msg },
    /// It was answered in the Claude app, or Claude waits no more.
    Settled(u32),
    /// The program of this session is gone without a word.
    Gone(String),
    /// The port is taken.
    Down,
}

/// The answer to `PermissionRequest`.
pub fn answer(allow: bool) -> String {
    decision(if allow { json!({"behavior": "allow"}) } else { json!({"behavior": "deny", "message": say!("Kullanıcı reddetti", "The user said no")}) })
}

fn decision(decision: Value) -> String {
    json!({"hookSpecificOutput": {"hookEventName": "PermissionRequest", "decision": decision}}).to_string()
}

/// What one of the files in Claude's `sessions` folder says.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SessionFile {
    pub name: String,
    /// It waits for the user.
    pub waits: bool,
    pub pid: u32,
    /// The Claude app's own name for it; empty for one in a terminal.
    pub app: String,
}

/// `None` if the file is not the one of `session`.
pub fn session_file(text: &str, session: &str) -> Option<SessionFile> {
    let v: Value = serde_json::from_str(text).ok()?;
    let s = |k: &str| v[k].as_str().unwrap_or("").to_string();
    (v["sessionId"].as_str() == Some(session)).then(|| SessionFile {
        name: s("name"),
        waits: v["status"].as_str() == Some("waiting"),
        pid: v["pid"].as_u64().and_then(|p| u32::try_from(p).ok()).unwrap_or(0),
        app: s("hostSessionId"),
    })
}

/// Opens session `app` in the Claude app (the link of its own jump list). Windows runs what comes out
/// of here, so nothing but a session's name gets in.
pub fn link(app: &str) -> Option<String> {
    let id = app.strip_prefix("local_")?;
    let ok = (1..=64).contains(&id.len()) && id.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-');
    ok.then(|| format!("claude://code/continue?session={app}"))
}

// ---------- the list of sessions ----------

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Phase {
    Working,
    Ask(u32, Ask),
    Question(u32, Option<Quiz>),
    Done,
    Failed(&'static str),
}

impl Phase {
    /// A question that only the Claude app can answer.
    fn elsewhere(&self) -> bool {
        matches!(self, Phase::Question(_, None))
    }

    /// The permission or question the session waits for.
    fn waits(&self) -> Option<u32> {
        match self {
            Phase::Ask(i, _) | Phase::Question(i, _) => Some(*i),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Session {
    pub id: String,
    pub name: String,
    /// See [`SessionFile::app`].
    pub app: String,
    pub phase: Phase,
    /// When it began to work, or when it ended.
    pub since: i64,
    /// Only a job in the background is left of its work; until then it counts.
    until: Option<i64>,
    /// What else it waits for (it can want several things at once).
    more: Vec<Phase>,
}

#[derive(Debug, Default)]
pub struct Sessions(Vec<Session>);

/// What the bubble says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Face {
    Hidden,
    Working(usize),
    Ask,
    Question,
    /// Nothing but finished ones.
    Over,
}

impl Sessions {
    /// Takes the news in. Returns the session that just finished or failed, to be told once.
    pub fn take(&mut self, news: News, now: i64) -> Option<Session> {
        let (id, name, app, msg) = match news {
            News::Event { id, name, app, msg } => (id, name, app, msg),
            News::Settled(id) => {
                self.settle(id);
                return None;
            }
            News::Gone(session) => {
                self.0.retain(|s| s.id != session || s.over());
                return None;
            }
            News::Down => return None,
        };
        let at = self.0.iter().position(|s| s.id == msg.session);
        let name = if name.trim().is_empty() {
            msg.cwd.rsplit(['/', '\\']).find(|p| !p.is_empty()).unwrap_or("Claude").to_string()
        } else {
            name
        };
        let name = plain(name.trim(), 60).0;
        match msg.what {
            What::Stopped => {
                at.map(|i| self.0.remove(i));
                return None;
            }
            // One that ended while it worked did not finish.
            What::Ended => {
                self.0.retain(|s| s.id != msg.session || s.over());
                return None;
            }
            _ => {}
        }
        let old = at.map(|i| self.0.remove(i));
        // It worked on while it asked: the time goes on from where it was.
        let began = old.as_ref().filter(|s| !s.over()).map_or(now, |s| s.since);
        // A program that has just ended has no file any more.
        let app = if app.is_empty() { old.as_ref().map_or(app, |s| s.app.clone()) } else { app };
        let until = matches!(msg.what, What::Behind).then_some(now + BEHIND_MAX);
        let (mut phase, since) = match msg.what {
            What::Working => (Phase::Working, now),
            What::Behind => (Phase::Working, began),
            What::Question(q) => (Phase::Question(id, q), began),
            What::Ask(a) => (Phase::Ask(id, a), began),
            What::Failed(why) => (Phase::Failed(why), now),
            What::Done | What::Stopped | What::Ended => (Phase::Done, now),
        };
        let mut more = Vec::new();
        if let Some(old) = old.filter(|o| phase.waits().is_some() && o.phase.waits().is_some()) {
            more = old.more;
            // What can be answered here goes before what cannot.
            let back = if old.phase.elsewhere() { old.phase } else { std::mem::replace(&mut phase, old.phase) };
            more.push(back);
        }
        let s = Session { id: msg.session, name, app, phase, since, until, more };
        let told = s.over().then(|| s.clone());
        self.0.push(s);
        // The one that finished first is the first in the list.
        if self.over().count() > KEPT
            && let Some(i) = self.0.iter().position(Session::over)
        {
            self.0.remove(i);
        }
        told
    }

    /// Lets go of jobs in the background that nothing was heard of for too long. Returns how long
    /// until the next one, in milliseconds.
    pub fn rest(&mut self, now: i64) -> Option<i64> {
        for s in &mut self.0 {
            if let Some(until) = s.until.filter(|u| *u <= now) {
                (s.phase, s.since, s.until) = (Phase::Done, until, None);
            }
        }
        self.0.iter().filter_map(|s| s.until).min().map(|u| u - now)
    }

    /// The finished ones, in the order they finished.
    pub fn over(&self) -> impl Iterator<Item = &Session> {
        self.0.iter().filter(|s| s.over())
    }

    pub fn get(&self, id: &str) -> Option<&Session> {
        self.0.iter().find(|s| s.id == id)
    }

    /// The user has seen that it is finished.
    pub fn seen(&mut self, id: &str) {
        self.0.retain(|s| s.id != id || !s.over());
    }

    /// Permission or question `id` is answered.
    pub fn settle(&mut self, id: u32) {
        for s in &mut self.0 {
            s.more.retain(|m| m.waits() != Some(id));
            if s.phase.waits() == Some(id) {
                s.phase = if s.more.is_empty() { Phase::Working } else { s.more.remove(0) };
            }
        }
    }

    /// What waits for the user: the permission or question that has waited longest, one that can be
    /// answered here before any other.
    pub fn front(&self) -> Option<(u32, &Session)> {
        self.0.iter().filter_map(|s| Some((s.phase.waits()?, s))).min_by_key(|a| (a.1.phase.elsewhere(), a.0))
    }

    pub fn face(&self) -> Face {
        match self.front().map(|f| &f.1.phase) {
            Some(Phase::Ask(..)) => Face::Ask,
            Some(_) => Face::Question,
            None => match self.0.iter().filter(|s| s.phase == Phase::Working).count() {
                0 if self.0.is_empty() => Face::Hidden,
                0 => Face::Over,
                n => Face::Working(n),
            },
        }
    }

    /// The list, what needs the user first, then what works, then the latest finished.
    pub fn list(&self) -> Vec<&Session> {
        let mut v: Vec<_> = self.0.iter().collect();
        v.sort_by_key(|s| match s.phase {
            Phase::Ask(..) | Phase::Question(..) => (0, s.since),
            Phase::Working => (1, s.since),
            Phase::Done | Phase::Failed(_) => (2, -s.since),
        });
        v
    }

    pub fn clear(&mut self) {
        self.0.clear();
    }
}

impl Session {
    /// It finished, or failed.
    pub fn over(&self) -> bool {
        matches!(self.phase, Phase::Done | Phase::Failed(_))
    }

    /// Its turn is over, a job in the background is not.
    pub fn behind(&self) -> bool {
        self.until.is_some()
    }

    /// "2:14" while it works, "5 dk önce" once it is over.
    pub fn time(&self, now: i64) -> String {
        let s = (now - self.since).max(0) / 1000;
        match self.phase {
            Phase::Done | Phase::Failed(_) if s < 60 => say!("az önce", "just now").into(),
            Phase::Done | Phase::Failed(_) if s < 3600 => sayf!("{} dk önce", "{} min ago", s / 60),
            Phase::Done | Phase::Failed(_) => sayf!("{} sa önce", "{} h ago", s / 3600),
            _ if s < 3600 => format!("{}:{:02}", s / 60, s % 60),
            _ => format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60),
        }
    }
}

// ---------- Claude's settings file ----------

fn ours(hook: &Value) -> bool {
    hook["url"].as_str() == Some(url().as_str())
}

/// The secret of our hooks when all of them are in the file.
pub fn key(settings: &str) -> Option<String> {
    let v: Value = serde_json::from_str(settings).ok()?;
    let mut key = None;
    for (event, _) in HOOKS {
        let hook = v["hooks"][event].as_array()?.iter().filter_map(|g| g["hooks"].as_array()).flatten().find(|h| ours(h))?;
        key = Some(hook["headers"][HEADER].as_str()?.to_string());
    }
    key.filter(|k| !k.is_empty())
}

/// The file with our hooks in it (once), or without them. Everything else stays as it was. `None`
/// when the file is not what it should be: it is the user's, so it is left alone then.
pub fn edit(settings: &str, key: Option<&str>) -> Option<String> {
    let mut v: Value = if settings.trim().is_empty() { json!({}) } else { serde_json::from_str(settings).ok()? };
    let root = v.as_object_mut()?;
    if let Some(hooks) = root.get_mut("hooks") {
        for (_, groups) in hooks.as_object_mut()?.iter_mut() {
            let Some(groups) = groups.as_array_mut() else { continue };
            groups.retain_mut(|g| {
                let Some(list) = g["hooks"].as_array_mut() else { return true };
                let n = list.len();
                list.retain(|h| !ours(h));
                // A group that only held ours goes with it.
                n == list.len() || !list.is_empty()
            });
        }
    }
    if let Some(key) = key {
        let hooks = root.entry("hooks").or_insert_with(|| json!({})).as_object_mut()?;
        for (event, secs) in HOOKS {
            let hook = json!({"type": "http", "url": url(), "timeout": secs, "headers": {HEADER: key}});
            hooks.entry(event).or_insert_with(|| json!([])).as_array_mut()?.push(json!({"hooks": [hook]}));
        }
    } else if let Some(hooks) = root.get_mut("hooks").and_then(Value::as_object_mut) {
        hooks.retain(|k, g| !(HOOKS.iter().any(|h| h.0 == k) && g.as_array().is_some_and(Vec::is_empty)));
        if hooks.is_empty() {
            // (keeps the order of the others)
            root.shift_remove("hooks");
        }
    }
    let end = if settings.ends_with('\n') { "\n" } else { "" };
    Some(serde_json::to_string_pretty(&v).ok()? + end)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn msg(event: &str, more: Value) -> Msg {
        let mut v = json!({"session_id": "s1", "cwd": "C:\\is\\web", "hook_event_name": event});
        v.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        message(v.to_string().as_bytes()).unwrap()
    }
    fn news(id: u32, session: &str, what: What) -> News {
        News::Event { id, name: String::new(), app: format!("local_{session}"), msg: Msg { session: session.into(), cwd: "C:\\is\\web".into(), what } }
    }
    fn permission(text: &str) -> What {
        What::Ask(Ask { title: "t".into(), text: text.into(), cut: false })
    }
    fn bash(command: &str) -> Ask {
        match msg("PermissionRequest", json!({"tool_name": "Bash", "tool_input": {"command": command, "description": "x"}})).what {
            What::Ask(a) => a,
            w => panic!("{w:?}"),
        }
    }

    #[test]
    fn reads_events() {
        assert_eq!(msg("UserPromptSubmit", json!({"prompt": "x"})).what, What::Working);
        assert_eq!(msg("Stop", json!({})).what, What::Done);
        assert_eq!(msg("StopFailure", json!({"error": "rate_limit"})).what, What::Failed("limit doldu"));
        assert_eq!(msg("StopFailure", json!({})).what, What::Failed("hata verdi"));
        assert_eq!(msg("PermissionRequest", json!({"tool_name": "AskUserQuestion"})).what, What::Question(None));
        assert_eq!(msg("PermissionRequest", json!({"tool_name": "ExitPlanMode", "tool_input": {"plan": "x"}})).what, What::Question(None));
        for bad in ["", "[]", "{}", r#"{"session_id":"a"}"#, r#"{"session_id":"a","hook_event_name":"PreToolUse"}"#, r#"{"session_id":3,"hook_event_name":"Stop"}"#] {
            assert_eq!(message(bad.as_bytes()), None, "{bad}");
        }
    }

    #[test]
    fn a_permission_shows_all_of_it() {
        assert_eq!(bash("npm i\nrm x"), Ask { title: "Komut çalıştırmak istiyor".into(), text: "npm i\nrm x".into(), cut: false });
        // direction marks and control characters cannot hide anything
        assert_eq!(bash("a\u{202e}b\u{1b}[8mc\u{200b}").text, "a\u{fffd}b\u{fffd}[8mc\u{fffd}");
        let long = bash(&"x".repeat(TEXT_MAX + 1));
        assert!(long.cut && long.text.len() == TEXT_MAX);
        assert!(!bash(&"x".repeat(TEXT_MAX)).cut);
        // a field this does not know is shown, too
        let a = ask("Bash", &json!({"command": "ls", "dangerouslyDisableSandbox": true}));
        assert!(a.text.starts_with("ls\n\n") && a.text.contains("dangerouslyDisableSandbox"));
        let a = ask("mcp__mail__send", &json!({"to": "a"}));
        assert!(a.title == "send kullanmak istiyor" && a.text.contains("\"to\": \"a\""));
        let a = ask("Edit", &json!({"file_path": "a.rs", "old_string": "1", "new_string": "2"}));
        assert_eq!(a.text, "a.rs\n\n− 1\n\n+ 2");
        assert!(ask("Bash", &json!({"commandx": "rm"})).text.contains("commandx"));
    }

    #[test]
    fn follows_a_session() {
        let mut s = Sessions::default();
        assert_eq!(s.face(), Face::Hidden);
        assert_eq!(s.take(news(1, "a", What::Working), 1000), None);
        s.take(news(2, "b", What::Working), 2000);
        assert_eq!(s.face(), Face::Working(2));
        s.take(news(3, "b", permission("p")), 5000);
        assert_eq!(s.face(), Face::Ask);
        assert_eq!(s.front().map(|a| (a.0, a.1.name.as_str())), Some((3, "web")));
        s.take(News::Settled(3), 6000);
        assert_eq!((s.face(), s.list()[1].since), (Face::Working(2), 2000), "works on since it began");
        assert_eq!(s.take(news(4, "a", What::Done), 65_000).map(|s| s.id), Some("a".into()));
        assert_eq!(s.face(), Face::Working(1));
        assert_eq!(s.list().iter().map(|x| x.time(185_000)).collect::<Vec<_>>(), ["3:03", "2 dk önce"]);
        s.take(News::Gone("b".into()), 66_000);
        s.take(news(5, "a", What::Ended), 66_000);
        assert_eq!((s.face(), s.list().len()), (Face::Over, 1), "a finished one stays");
        assert_eq!(s.list()[0].time(65_000 + 2 * 3_600_000), "2 sa önce");
        s.seen("a");
        assert_eq!(s.face(), Face::Hidden);
    }

    #[test]
    fn finished_ones_stay_until_they_are_seen() {
        let mut s = Sessions::default();
        s.take(news(1, "a", What::Done), 0);
        s.take(news(2, "b", What::Failed("hata verdi")), 1);
        s.take(news(3, "c", What::Working), 2);
        let over = |s: &Sessions| s.over().map(|s| s.id.clone()).collect::<Vec<_>>();
        assert_eq!((over(&s), s.face()), (vec!["a".into(), "b".into()], Face::Working(1)));
        s.seen("c");
        assert_eq!(s.list().len(), 3, "what works is not over");
        // New work in it: the tick has done its duty.
        s.take(news(4, "a", What::Working), 3);
        assert_eq!(over(&s), ["b"]);
        // The end of the program leaves it, with the way to its session.
        let mut end = news(5, "b", What::Ended);
        if let News::Event { app, .. } = &mut end {
            app.clear();
        }
        s.take(end, 4);
        assert_eq!(s.get("b").map(|s| s.app.as_str()), Some("local_b"));
        for i in 0..KEPT as i64 {
            s.take(news(9, &format!("n{i}"), What::Done), 10 + i);
        }
        assert_eq!((over(&s).len(), s.get("b")), (KEPT, None), "the oldest gives way");
    }

    #[test]
    fn a_job_in_the_background_is_still_work() {
        let stop = |status: &str| msg("Stop", json!({"stop_hook_active": false, "background_tasks": [{"id": "b", "type": "shell", "status": status}]})).what;
        assert_eq!((stop("running"), stop("completed")), (What::Behind, What::Done));
        assert_eq!(msg("Stop", json!({"background_tasks": []})).what, What::Done);
        let mut s = Sessions::default();
        s.take(news(1, "a", What::Done), 0);
        s.take(news(2, "a", What::Working), 1000);
        assert_eq!(s.take(news(3, "a", What::Behind), 5000), None, "nothing to tell yet");
        assert_eq!((s.face(), s.list()[0].time(9000), s.list()[0].behind()), (Face::Working(1), "0:08".into(), true));
        assert_eq!(s.rest(5000), Some(BEHIND_MAX));
        // It ended: Claude goes on by itself, and that turn ends for good.
        s.take(news(4, "a", What::Working), 6000);
        assert_eq!((s.rest(6000), s.list()[0].behind()), (None, false));
        assert!(s.take(news(5, "a", What::Done), 7000).is_some());
        // Never heard of again: finished when it was given up.
        s.take(news(6, "a", What::Behind), 10_000);
        assert_eq!(s.rest(10_000 + BEHIND_MAX), None);
        assert_eq!((s.face(), s.list()[0].time(70_000 + BEHIND_MAX)), (Face::Over, "1 dk önce".into()));
    }

    #[test]
    fn links_only_to_sessions() {
        assert_eq!(link("local_e0b9-11").as_deref(), Some("claude://code/continue?session=local_e0b9-11"));
        for bad in ["", "local_", "e0b9", "local_a&x=1", "local_a b", "local_../x", &format!("local_{}", "a".repeat(65))] {
            assert_eq!(link(bad), None, "{bad}");
        }
    }

    #[test]
    fn several_permissions_come_one_after_the_other() {
        let mut s = Sessions::default();
        s.take(news(7, "a", permission("one")), 0);
        s.take(news(8, "a", permission("two")), 0);
        s.take(news(9, "b", permission("three")), 0);
        let text = |s: &Sessions| match &s.front()?.1.phase {
            Phase::Ask(_, a) => Some(a.text.clone()),
            _ => None,
        };
        assert_eq!(text(&s).as_deref(), Some("one"));
        s.settle(7);
        assert_eq!(text(&s).as_deref(), Some("two"));
        // the one behind it is answered in the app first
        s.take(news(10, "a", permission("four")), 0);
        s.settle(10);
        s.settle(8);
        assert_eq!(text(&s).as_deref(), Some("three"));
        // a new prompt or the end of the turn means nobody waits any more
        s.take(news(11, "b", What::Done), 0);
        assert_eq!(s.front(), None);
        s.take(news(12, "a", What::Stopped), 0);
        assert_eq!(s.face(), Face::Over);
    }

    fn quiz(questions: Value) -> Option<Quiz> {
        match msg("PermissionRequest", json!({"tool_name": "AskUserQuestion", "tool_input": {"questions": questions, "x": 1}})).what {
            What::Question(q) => q,
            w => panic!("{w:?}"),
        }
    }

    #[test]
    fn answers_questions() {
        let q = quiz(json!([
            {"question": "Hangi\u{200b} renk?", "header": "h", "multiSelect": false, "options": [
                {"label": "Mavi", "description": "sakin", "preview": "```\n+--+\n|  |\n+--+\n```"}, {"label": "Sarı", "preview": "<div>a</div>"}]},
            {"question": "Neler?", "multiSelect": true, "options": [{"label": "A", "description": ""}, {"label": "B"}, {"label": "C"}]},
        ]))
        .unwrap();
        assert_eq!(q.items[0].choices[0], Choice { label: "Mavi".into(), about: "sakin".into(), look: Look::Text("+--+\n|  |\n+--+".into()) });
        assert_eq!((&q.items[0].choices[1].look, q.items[0].multi, q.items[1].multi), (&Look::Drawing, false, true));
        assert_eq!(q.items[1].choices[0].look, Look::Nothing);
        let own = |own: &str, chosen: &[usize]| Pick { chosen: chosen.to_vec(), own: own.into() };
        let v: Value = serde_json::from_str(&q.answer(&[own(" mor \"x\" ", &[]), own("", &[0, 2])])).unwrap();
        let d = &v["hookSpecificOutput"]["decision"];
        assert_eq!(d["behavior"], "allow");
        // by the question as Claude wrote it, next to everything it sent
        assert_eq!(d["updatedInput"]["answers"], json!({"Hangi\u{200b} renk?": "mor \"x\"", "Neler?": "A, C"}));
        assert_eq!((&d["updatedInput"]["x"], d["updatedInput"]["questions"].as_array().unwrap().len()), (&json!(1), 2));
    }

    #[test]
    fn questions_that_cannot_be_shown_are_only_told() {
        let one = |q: &str, l: &str| json!({"question": q, "options": [{"label": l, "description": "d"}]});
        assert!(quiz(json!([one("a", "b")])).is_some());
        for bad in [json!([]), json!(3), json!([{"question": "a"}]), json!([one("", "b")]), json!([one("a", "")]), json!([one("a", "b"), one("a", "c")]), json!([one(&"x".repeat(1201), "b")])] {
            assert_eq!(quiz(bad.clone()), None, "{bad}");
        }
    }

    #[test]
    fn a_question_waits_its_turn_like_a_permission() {
        let mut s = Sessions::default();
        s.take(news(1, "a", permission("p")), 0);
        s.take(news(2, "a", What::Question(None)), 0);
        s.take(news(3, "b", What::Question(None)), 0);
        assert_eq!((s.front().map(|f| f.0), s.face()), (Some(1), Face::Ask));
        s.settle(1);
        assert_eq!((s.front().map(|f| f.0), s.face()), (Some(2), Face::Question));
        s.take(news(4, "b", permission("q")), 0);
        assert_eq!(s.front().map(|f| f.0), Some(4), "one for the Claude app does not hold up the others");
        s.settle(4);
        s.settle(3);
        s.settle(2);
        assert_eq!(s.face(), Face::Working(2));
    }

    #[test]
    fn hooks_go_in_and_out_of_the_file() {
        let before = "{\n  \"statusLine\": {\n    \"type\": \"command\"\n  },\n  \"model\": \"x\"\n}\n";
        assert_eq!(key(before), None);
        let with = edit(before, Some("k1")).unwrap();
        assert!(with.starts_with("{\n  \"statusLine\"") && with.ends_with("}\n"));
        assert_eq!(key(&with).as_deref(), Some("k1"));
        // twice does not double them
        let again = edit(&with, Some("k2")).unwrap();
        assert_eq!((again.matches("127.0.0.1").count(), key(&again).as_deref()), (HOOKS.len(), Some("k2")));
        assert_eq!(edit(&again, None).unwrap(), before);
        assert_eq!(key(&edit("", Some("k")).unwrap()).as_deref(), Some("k"));
    }

    #[test]
    fn other_hooks_and_broken_files_are_left_alone() {
        let own = json!({"hooks": {"Stop": [{"matcher": "", "hooks": [{"type": "command", "command": "x"}]}], "PreToolUse": []}, "a": 1});
        let text = serde_json::to_string_pretty(&own).unwrap();
        let with = edit(&text, Some("k")).unwrap();
        assert!(with.contains("\"command\": \"x\""));
        assert_eq!(edit(&with, None).unwrap(), text);
        // one of ours taken out by hand: the switch is off
        let mut v: Value = serde_json::from_str(&with).unwrap();
        v["hooks"].as_object_mut().unwrap().remove("Stop");
        assert_eq!(key(&v.to_string()), None);
        for bad in ["{", "[]", r#"{"hooks": []}"#, r#"{"hooks": {"Stop": 1}}"#] {
            assert_eq!(edit(bad, Some("k")), None, "{bad}");
        }
    }

    #[test]
    fn reads_a_session_file() {
        let f = r#"{"pid":12,"sessionId":"a","name":"Rust","status":"waiting","waitingFor":"permission prompt"}"#;
        let want = SessionFile { name: "Rust".into(), waits: true, pid: 12, app: String::new() };
        assert_eq!(session_file(f, "a"), Some(want.clone()));
        let f2 = f.replace("{\"pid\"", "{\"hostSessionId\":\"local_x\",\"pid\"");
        assert_eq!(session_file(&f2, "a"), Some(SessionFile { app: "local_x".into(), ..want }));
        assert_eq!(session_file(f, "b"), None);
        assert_eq!(session_file("{", "a"), None);
    }
}
