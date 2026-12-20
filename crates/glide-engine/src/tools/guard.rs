//! Deletions are asked about by rule, not left to the model. Before an `act` batch presses a
//! shortcut that deletes (Move to Trash, Empty Trash, Delete Immediately) or types a command
//! that destroys work (`rm`, `git reset --hard`, `DROP TABLE`, killing a process…), Glide asks
//! the user itself, unless they approved a confirmation moments ago.

use glide_core::Risk;
use glide_desktop::Action;

/// An approval this recent covers the next guarded action (the model asked, then acts).
pub const APPROVAL_COVERS_MS: u64 = 60_000;

/// What the batch would delete, as the question to ask, and how risky it is.
pub fn deletion(actions: &[Action]) -> Option<(String, Risk)> {
    actions.iter().find_map(|a| match a {
        Action::Key { combo } => deleting_shortcut(combo).map(|(what, risk)| (what.to_string(), risk)),
        Action::Type { text } | Action::SetValue { text, .. } => destructive_command(text),
        _ => None,
    })
}

/// A typed command line (or SQL) that destroys work, as the question to ask. Words count only
/// where a command runs (a line's start, after `;`, `&&`, `||`, `|`, `do`, `then`, `sudo`,
/// `xargs`, `env`, `VAR=…`), never inside quotes (a commit message, a string in code), and
/// SQL only when it reads as a statement, so prose and code that mention them pass. Not a
/// shell parser: what an agent plausibly types in Terminal or a SQL console.
fn destructive_command(text: &str) -> Option<(String, Risk)> {
    for line in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
        if let Some((effect, risk)) = commands(line).iter().find_map(|c| destroys(c)) {
            let shown: String = line.chars().take(80).collect();
            return Some((format!("Run `{shown}` ({effect})"), risk));
        }
    }
    None
}

/// A word of a command, and whether it was quoted (then it's an argument, never a command).
type Word = (String, bool);

/// The commands on a line, split at `;`, `|`, `&`, `(`, `)` outside quotes, each as its words
/// (one ended by `;` keeps it as a last, unquoted word).
fn commands(line: &str) -> Vec<Vec<Word>> {
    let (mut all, mut words, mut word) = (Vec::new(), Vec::new(), String::new());
    let (mut quote, mut quoted, mut escaped) = (None::<char>, false, false);
    let end_word = |words: &mut Vec<Word>, word: &mut String, quoted: &mut bool| {
        if !word.is_empty() || *quoted {
            words.push((std::mem::take(word), std::mem::take(quoted)));
        }
    };
    for c in line.chars() {
        // `it\'s`, `"say \"hi\""`: an escaped character is just a character (not in '…').
        if escaped {
            word.push(c);
            escaped = false;
            continue;
        }
        match (quote, c) {
            (None | Some('"'), '\\') => {
                word.push(c);
                escaped = true;
            }
            (Some(q), c) if c == q => quote = None,
            (Some(_), c) => word.push(c),
            (None, '"' | '\'' | '`') => {
                quote = Some(c);
                quoted = true;
            }
            (None, ';' | '|' | '&' | '(' | ')') => {
                end_word(&mut words, &mut word, &mut quoted);
                // A statement's end, for SQL (`DELETE FROM x;`).
                if c == ';' && !words.is_empty() {
                    words.push((";".into(), false));
                }
                if !words.is_empty() {
                    all.push(std::mem::take(&mut words));
                }
            }
            (None, c) if c.is_whitespace() => end_word(&mut words, &mut word, &mut quoted),
            (None, c) => word.push(c),
        }
    }
    end_word(&mut words, &mut word, &mut quoted);
    if !words.is_empty() {
        all.push(words);
    }
    all
}

/// `DROP TABLE x`, `TRUNCATE TABLE x`, `DELETE FROM x WHERE …`: written as a statement (upper
/// case, a `;`, a clause), not a sentence that starts the same way (“Delete from Dropbox”).
fn sql_destroys(statement: &str) -> Option<(&'static str, Risk)> {
    sql(statement, false)
}

/// `known`: it's SQL whatever it looks like (given to `sqlite3`, `psql`…).
fn sql(statement: &str, known: bool) -> Option<(&'static str, Risk)> {
    let statement = statement.trim();
    let lower = statement.to_lowercase();
    let words: Vec<&str> = lower.trim_end_matches(';').split_whitespace().collect();
    let shaped = known || statement.ends_with(';') || statement.split_whitespace().take(2).all(|w| w.chars().all(|c| !c.is_lowercase()));
    let data = Some(("deletes data in the database; this can't be undone", Risk::High));
    match words.as_slice() {
        ["drop", "table" | "database" | "schema", _, ..] => data,
        ["truncate", "table", _] => data,
        ["truncate", _] if shaped => data,
        ["delete", "from", _, next, ..] if matches!(*next, "where" | "using" | "returning") => data,
        ["delete", "from", _] if shaped => data,
        _ => None,
    }
}

/// Words before the command that run it (`sudo -u admin rm`), with the flags of theirs that
/// take a value.
fn runner(word: &str) -> Option<&'static [&'static str]> {
    match word {
        "sudo" => Some(&["-u", "-g", "-C", "-h", "-p"]),
        "xargs" => Some(&["-n", "-I", "-J", "-L", "-P", "-R", "-S", "-s", "-E", "-d"]),
        "env" => Some(&["-u", "-P", "-S"]),
        "nice" => Some(&["-n"]),
        "time" | "nohup" | "command" | "exec" | "builtin" | "npx" | "pnpx" | "bunx" | "do" | "then" | "else" | "!" | "{" => Some(&[]),
        _ => None,
    }
}

fn destroys(command: &[Word]) -> Option<(&'static str, Risk)> {
    // Typed as is into a SQL console.
    if !command[0].1 {
        let line: Vec<&str> = command.iter().map(|(w, _)| w.as_str()).collect();
        if let Some(found) = sql_destroys(&line.join(" ")) {
            return Some(found);
        }
    }
    let command = match command.split_last() {
        Some(((end, false), rest)) if end == ";" && !rest.is_empty() => rest,
        _ => command,
    };
    let words: Vec<&str> = command.iter().map(|(w, _)| w.as_str()).collect();
    // Down to the command itself.
    let mut i = 0;
    while let Some(w) = words.get(i) {
        if *w == "command" && words.get(i + 1).is_some_and(|f| matches!(*f, "-v" | "-V")) {
            return None; // Only looks the name up.
        }
        if let Some(valued) = runner(w) {
            i += 1;
            while let Some(f) = words.get(i).filter(|f| f.starts_with('-')) {
                i += if valued.contains(f) { 2 } else { 1 };
            }
        } else if w.contains('=') && !w.starts_with('-') {
            i += 1;
        } else {
            break;
        }
    }
    let quoted_first = command.get(i).is_some_and(|(_, q)| *q);
    let words = &words[i.min(words.len())..];
    let first = words.first()?;
    if quoted_first {
        return None;
    }
    let name = program(first);
    let args = &words[1..];
    let has = |w: &str| args.contains(&w);
    let gone = Some(("deletes files for good; this can't be undone", Risk::High));
    let discards = Some(("throws away uncommitted changes; this can't be undone", Risk::High));
    match name {
        "rm" | "unlink" | "shred" | "rimraf" => gone,
        "sqlite3" | "psql" | "mysql" | "duckdb" => args.iter().flat_map(|a| a.split(';')).find_map(|a| sql(a, true)),
        "find" => {
            let exec = args.iter().position(|a| matches!(*a, "-exec" | "-execdir" | "-ok" | "-okdir"));
            let runs = exec.and_then(|e| args.get(e + 1)).map(|c| program(c));
            (has("-delete") || matches!(runs, Some("rm" | "unlink" | "shred"))).then_some(("deletes files for good; this can't be undone", Risk::High))
        }
        "kill" | "pkill" | "killall" => Some(("stops a running program", Risk::Normal)),
        "git" => git_destroys(args, discards),
        "docker" => {
            let volumes = has("-v") || has("--volumes");
            (has("prune") || (has("volume") && has("rm")) || (has("down") && volumes)).then_some(("deletes Docker data; this can't be undone", Risk::High))
        }
        "diskutil" => args.iter().any(|w| w.to_lowercase().starts_with("erase")).then_some(("erases a disk; this can't be undone", Risk::High)),
        _ => None,
    }
}

/// The program a command word runs: `\rm` and `/bin/rm` are `rm`; a URL or `host/path` isn't a
/// path to a program.
fn program(word: &str) -> &str {
    let word = word.trim_start_matches('\\');
    if word.starts_with('/') || word.starts_with("./") || word.starts_with("~/") {
        word.rsplit('/').next().unwrap_or(word)
    } else {
        word
    }
}

fn git_destroys(args: &[&str], discards: Option<(&'static str, Risk)>) -> Option<(&'static str, Risk)> {
    // Past git's own options (`git -C app reset --hard`).
    let mut i = 0;
    while let Some(a) = args.get(i).filter(|a| a.starts_with('-')) {
        i += if matches!(*a, "-C" | "-c" | "--git-dir" | "--work-tree" | "--namespace") { 2 } else { 1 };
    }
    let (sub, rest) = (args.get(i)?, &args[(i + 1).min(args.len())..]);
    let has = |w: &str| rest.contains(&w);
    let short = |c: char| rest.iter().any(|a| a.starts_with('-') && !a.starts_with("--") && a.contains(c));
    let plain: Vec<&&str> = rest.iter().filter(|a| !a.starts_with('-')).collect();
    match *sub {
        "reset" if has("--hard") => discards,
        "clean" if short('f') || has("--force") => Some(("deletes untracked files; this can't be undone", Risk::High)),
        "checkout" => {
            let branching = has("-b") || has("-B") || has("--orphan") || has("-t") || has("--track") || has("--detach");
            (has("--") || has(".") || has("-f") || has("--force") || (!branching && plain.len() >= 2)).then_some(discards).flatten()
        }
        "restore" => {
            let staged = has("--staged") || short('S');
            let worktree = has("--worktree") || short('W');
            (!staged || worktree).then_some(discards).flatten()
        }
        "push" => {
            let forced = rest.iter().any(|a| a.starts_with("--force") || *a == "--delete") || short('f') || short('d');
            let refspec = plain.iter().any(|a| a.starts_with('+') || a.starts_with(':'));
            (forced || refspec).then_some(("rewrites or deletes history on the remote", Risk::High))
        }
        "stash" if has("drop") || has("clear") => Some(("deletes stashed work; this can't be undone", Risk::High)),
        "branch" if has("-D") => Some(("deletes a branch", Risk::Normal)),
        _ => None,
    }
}

/// Does an approval (when, how risky the confirmed action was) cover a guarded action of `risk`
/// now? Only a recent one, and a "normal" approval (which goes ahead by itself when the
/// countdown runs out, with no click from the user) never covers an action that can't be undone.
pub fn covered(approved: Option<(u64, Risk)>, now_ms: u64, risk: Risk) -> bool {
    approved.is_some_and(|(at, approved_risk)| {
        now_ms.saturating_sub(at) < APPROVAL_COVERS_MS && (approved_risk == Risk::High || risk == Risk::Normal)
    })
}

fn deleting_shortcut(combo: &str) -> Option<(&'static str, Risk)> {
    let mut keys: Vec<&str> = combo
        .split(['+', '-', ' '])
        .filter(|k| !k.is_empty())
        .map(|k| match k.to_ascii_lowercase().as_str() {
            "cmd" | "command" | "⌘" | "meta" | "super" => "cmd",
            "alt" | "opt" | "option" | "⌥" => "alt",
            "shift" | "⇧" => "shift",
            "backspace" | "delete" | "del" | "⌫" => "delete",
            _ => "other",
        })
        .collect();
    keys.sort_unstable();
    keys.dedup();
    match keys.as_slice() {
        ["cmd", "delete"] => Some(("Move the selected items to the Trash", Risk::Normal)),
        ["cmd", "delete", "shift"] => Some(("Empty the Trash (this can't be undone)", Risk::High)),
        ["alt", "cmd", "delete"] => Some(("Delete the selected items immediately (this can't be undone)", Risk::High)),
        ["alt", "cmd", "delete", "shift"] => Some(("Empty the Trash without asking (this can't be undone)", Risk::High)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(c: &str) -> Vec<Action> {
        vec![Action::Key { combo: c.into() }]
    }

    #[test]
    fn delete_shortcuts_are_caught_however_they_are_written() {
        assert_eq!(deletion(&key("cmd+backspace")).map(|d| d.1), Some(Risk::Normal));
        assert_eq!(deletion(&key("Command+Delete")).map(|d| d.1), Some(Risk::Normal));
        assert_eq!(deletion(&key("shift+cmd+backspace")).map(|d| d.1), Some(Risk::High));
        assert_eq!(deletion(&key("cmd+alt+delete")).map(|d| d.1), Some(Risk::High));
    }

    #[test]
    fn ordinary_editing_keys_pass() {
        for c in ["backspace", "cmd+z", "cmd+a", "alt+backspace", "shift+delete", "cmd+n"] {
            assert_eq!(deletion(&key(c)), None, "{c}");
        }
        assert_eq!(deletion(&[Action::Type { text: "cmd+backspace".into() }]), None);
    }

    fn typed(t: &str) -> Option<Risk> {
        deletion(&[Action::Type { text: t.into() }]).map(|d| d.1)
    }

    #[test]
    fn destructive_commands_typed_into_a_terminal_are_asked_about() {
        // The vovy.ai chores run in Terminal: a typed command deletes as surely as ⌘⌫.
        let w = wrong(&["rm -rf node_modules", "rm notes.md", "sudo rm -r /tmp/x", "cd app && rm -rf dist", "git reset --hard HEAD~2", "git clean -fd", "git checkout -- src/config.js", "git restore .", "git push --force origin main", "git push -f", "git stash drop", "DROP TABLE users;", "delete from orders;", "git commit -m 'wip'; rm -rf dist", "DELETE FROM orders", "truncate table logs", "docker system prune -a", "diskutil eraseDisk APFS X disk4"], Some(Risk::High));
        assert!(w.is_empty(), "{w:#?}");
        for t in ["kill 4242", "kill -9 4242", "lsof -ti :3000 | xargs kill", "pkill -f vite", "killall node", "git branch -D old"] {
            assert_eq!(typed(t), Some(Risk::Normal), "{t}");
        }
        let d = deletion(&[Action::Type { text: "rm -rf dist\n".into() }]).unwrap();
        assert!(d.0.contains("rm -rf dist"), "the question names the command: {}", d.0);
    }

    #[test]
    fn ordinary_commands_and_prose_pass() {
        let w = wrong(&["git status", "git reset --soft HEAD~1", "git restore --staged app.js", "npm install", "lsof -i :3000", "git push origin main", "git branch rescue abc123", "echo firm commitment", "The term rm is short for remove", "Please delete the draft later", "select * from orders", "git checkout -b feature", "git switch main", "Delete from Dropbox", "Truncate titles", "delete from orders", "git checkout main;", "git add . ; git commit -m \"Drop table styles; rm cruft\""], None);
        assert!(w.is_empty(), "{w:#?}");
    }

    // Review findings (failing until fixed). Each lists every case it gets wrong.
    fn wrong(cases: &[&str], want: Option<Risk>) -> Vec<String> {
        cases.iter().filter(|t| typed(t) != want).map(|t| format!("{t} -> {:?}", typed(t))).collect()
    }

    #[test]
    fn find_delete_and_exec_rm_are_asked_about() {
        let w = wrong(&["find . -name '*.log' -delete", "find dist -type f -exec rm {} \\;", "find . -name node_modules -prune -exec rm -rf {} +"], Some(Risk::High));
        assert!(w.is_empty(), "{w:#?}");
    }

    #[test]
    fn rm_inside_shell_loops_and_conditionals_is_asked_about() {
        let w = wrong(&["for f in *.log; do rm \"$f\"; done", "if [ -d dist ]; then rm -rf dist; fi", "ls *.tmp | xargs -n 1 rm", "[ -d dist ] && rm -rf dist || true"], Some(Risk::High));
        assert!(w.is_empty(), "{w:#?}");
    }

    #[test]
    fn rm_by_path_or_with_alias_bypass_is_asked_about() {
        let w = wrong(&["/bin/rm -rf dist", "\\rm -rf dist", "env CI=1 rm -rf dist", "NODE_ENV=test rm -rf dist", "sudo -u admin rm -rf /srv/app", "time rm -rf node_modules"], Some(Risk::High));
        assert!(w.is_empty(), "{w:#?}");
    }

    #[test]
    fn git_variants_that_discard_work_are_asked_about() {
        let w = wrong(&["git -C app reset --hard", "git checkout HEAD src/config.js", "git push origin +main", "git push -fu origin main", "git push origin --delete release"], Some(Risk::High));
        assert!(w.is_empty(), "{w:#?}");
    }

    #[test]
    fn sql_run_through_a_cli_is_asked_about() {
        let w = wrong(&["sqlite3 app.db \"DELETE FROM users;\"", "psql -d shop -c 'DROP TABLE orders'"], Some(Risk::High));
        assert!(w.is_empty(), "{w:#?}");
    }

    #[test]
    fn js_and_docker_cleanup_commands_are_asked_about() {
        let w = wrong(&["npx rimraf dist", "docker compose down -v"], Some(Risk::High));
        assert!(w.is_empty(), "{w:#?}");
    }

    #[test]
    fn prose_and_staged_restore_pass() {
        // `-S` is `--staged`: it only unstages. Prose that starts with "Truncated"/"Delete from" isn't SQL.
        let w = wrong(&["git restore -S app.js", "Truncated the log at 2 MB, see attached.", "Delete from my list anything older than May"], None);
        assert!(w.is_empty(), "{w:#?}");
    }

    // Re-review: false positives the rewrite added (failing until fixed).

    #[test]
    fn quoted_text_in_commands_and_code_is_not_sql() {
        let w = wrong(&[
            "git commit -m \"Truncate titles\"",
            "git commit -m \"Delete from cart\"",
            "    cur.execute(\"DELETE FROM sessions WHERE user_id = ?\", (uid,))",
            "Run `DELETE FROM sessions` to clear old logins.",
        ], None);
        assert!(w.is_empty(), "{w:#?}");
    }

    #[test]
    fn commit_messages_with_punctuation_pass() {
        let w = wrong(&["git commit -m \"Cleanup; rm unused helpers\"", "git commit -m \"Fix cache (rm stale entries)\"", "git commit -m \"Docs & kill switch\""], None);
        assert!(w.is_empty(), "{w:#?}");
    }

    #[test]
    fn urls_lookups_and_non_rm_exec_pass() {
        let w = wrong(&["https://github.com/isaacs/rimraf", "www.npmjs.com/package/rimraf", "command -v rimraf", "find src -name '*.js' -exec grep -l rm {} +"], None);
        assert!(w.is_empty(), "{w:#?}");
    }

    // Final pass (failing until fixed).

    #[test]
    fn lowercase_sql_given_to_a_cli_is_asked_about() {
        // An argument of sqlite3/psql is SQL whatever its case; the `;` is lost to split(';').
        let w = wrong(&["sqlite3 app.db \"delete from users;\"", "sqlite3 app.db 'delete from users'", "psql -d shop -c \"truncate orders\""], Some(Risk::High));
        assert!(w.is_empty(), "{w:#?}");
    }

    #[test]
    fn escaped_quote_does_not_hide_the_next_command() {
        let w = wrong(&["git commit -m \"Say \\\"hi\\\"\" && rm -rf dist", "echo it\\'s done; rm -rf dist"], Some(Risk::High));
        assert!(w.is_empty(), "{w:#?}");
    }

    #[test]
    fn odd_input_does_not_panic() {
        for t in ["\"", "'", ";;", "; ;", "&&", "|", "()", "\"\"", "''; rm", "rm \"", "🙂 rm -rf x", "find . -exec", "git", "git -C", "sudo", "env X=1", "command -v", "sqlite3"] {
            let _ = typed(t);
        }
    }

    #[test]
    fn set_value_with_a_destructive_command_is_asked_about() {
        let id = 1;
        assert!(deletion(&[Action::SetValue { id, text: "DROP TABLE users;".into() }]).is_some());
    }

    #[test]
    fn a_countdown_approval_never_covers_what_cant_be_undone() {
        let now = 100_000;
        assert!(covered(Some((now - 5_000, Risk::Normal)), now, Risk::Normal));
        assert!(!covered(Some((now - 5_000, Risk::Normal)), now, Risk::High), "nobody clicked yes");
        assert!(covered(Some((now - 5_000, Risk::High)), now, Risk::High));
        assert!(!covered(Some((now - APPROVAL_COVERS_MS, Risk::High)), now, Risk::High), "too long ago");
        assert!(!covered(None, now, Risk::Normal));
    }
}
