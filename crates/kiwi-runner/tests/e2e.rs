//! Full run against a fake `claude` that commits a file and prints stream-json.

use kiwi_core::automation::Automation;
use kiwi_core::db::RunStatus;
use kiwi_runner::trigger::{collect, CollectOpts};
use kiwi_runner::Env;
use std::path::Path;
use std::process::Command;

fn sh(dir: &Path, args: &[&str]) {
    let out = Command::new("git").arg("-C").arg(dir).args(args).output().unwrap();
    assert!(out.status.success(), "{:?}: {}", args, String::from_utf8_lossy(&out.stderr));
}

const FAKE_CLAUDE: &str = r#"#!/bin/sh
# Record the args and env for assertions, then "do work".
printf '%s\n' "$@" > "$PWD/../../../args.txt"
env > "$PWD/../../../env.txt"
echo "change" > CHANGED.md
git add CHANGED.md
git -c user.name=Fake -c user.email=fake@example.com commit -q -m "fake change"
echo '{"type":"system","subtype":"init","session_id":"11111111-2222-4333-8444-555555555555"}'
echo '{"type":"result","subtype":"success","is_error":false,"total_cost_usd":0.01,"num_turns":2,"result":"Did the thing.","session_id":"11111111-2222-4333-8444-555555555555"}'
"#;

fn setup(cleanup: &str, extra_meta: &str) -> (tempfile::TempDir, Env, Automation) {
    let dir = tempfile::tempdir().unwrap();
    let base = std::fs::canonicalize(dir.path()).unwrap();
    // upstream repo
    let up = base.join("upstream");
    std::fs::create_dir_all(&up).unwrap();
    sh(&up, &["init", "-q", "-b", "main"]);
    std::fs::write(up.join("README.md"), "hi\n").unwrap();
    sh(&up, &["add", "."]);
    sh(&up, &["-c", "user.name=T", "-c", "user.email=t@e", "commit", "-q", "-m", "init"]);

    // fake claude
    let bin = base.join("claude");
    std::fs::write(&bin, FAKE_CLAUDE).unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();

    let config_dir = base.join("config");
    std::fs::create_dir_all(config_dir.join("automations")).unwrap();
    std::fs::write(
        config_dir.join("kiwi.toml"),
        format!(
            "root = \"{root}\"\nnotify = false\nclaude_bin = \"{bin}\"\n[projects.demo]\npath = \"{up}\"\nsetup = \"echo setup-ran > .setup-marker\"\n",
            root = base.join("root").display(),
            bin = bin.display(),
            up = up.display()
        ),
    )
    .unwrap();
    let auto_text = format!(
        "---\nname: demo\nprojects: [demo]\ncleanup: {cleanup}\npush: true\n{extra_meta}---\nDo {{{{ project.name }}}} work.\n"
    );
    let auto_path = config_dir.join("automations/demo.md");
    std::fs::write(&auto_path, &auto_text).unwrap();
    let env = Env::load(config_dir).unwrap();
    let a = Automation::load(&auto_path).unwrap();
    (dir, env, a)
}

#[test]
fn full_run_commits_pushes_and_records() {
    let (dir, env, a) = setup("keep-if-changed", "");
    let db = env.db().unwrap();
    let reqs = collect(&env, &db, &a, &CollectOpts { trigger: "manual".into(), ..Default::default() }).unwrap();
    assert_eq!(reqs.len(), 1);
    let run = kiwi_runner::prepare(&env, &reqs[0]).unwrap();
    let run = kiwi_runner::execute(&env, &reqs[0], run).unwrap();

    assert_eq!(run.status, RunStatus::Succeeded, "reason: {:?}", run.reason);
    assert!(run.changed);
    assert!(run.pushed);
    assert_eq!(run.cost_usd, Some(0.01));
    assert_eq!(run.result.as_deref(), Some("Did the thing."));
    let wt = Path::new(run.worktree.as_deref().unwrap());
    assert!(wt.join("CHANGED.md").exists(), "kept because changed");
    assert!(wt.join(".setup-marker").exists(), "setup ran");

    // Branch was pushed back to the upstream.
    let branch = run.branch.clone().unwrap();
    sh(&dir.path().join("upstream"), &["rev-parse", "--verify", &branch]);

    // Isolation flags and a cleared environment.
    let base = std::fs::canonicalize(dir.path()).unwrap();
    let args = std::fs::read_to_string(base.join("root/args.txt")).unwrap();
    assert!(args.contains("--setting-sources\nproject,local"), "{args}");
    assert!(args.contains("--permission-mode\ndontAsk"));
    assert!(args.contains("Do demo work."));
    let env_txt = std::fs::read_to_string(base.join("root/env.txt")).unwrap();
    assert!(env_txt.contains("KIWI_RUN=1"));
    assert!(!env_txt.contains("KIWI_E2E_SECRET"), "secrets must not leak into the claude env");

    // Settings were generated and are private to the runner.
    let settings = std::fs::read_to_string(env.paths.run_dir(&run.id).join("settings.json")).unwrap();
    assert!(settings.contains("\"dontAsk\""));

    let stored = db.get_run(&run.id).unwrap().unwrap();
    assert_eq!(stored.status, RunStatus::Succeeded);
}

#[test]
fn precheck_failure_skips_and_delete_cleanup_removes() {
    let (_dir, env, a) = setup("delete", "precheck: \"exit 3\"\n");
    let db = env.db().unwrap();
    let reqs = collect(&env, &db, &a, &CollectOpts::default()).unwrap();
    let run = kiwi_runner::prepare(&env, &reqs[0]).unwrap();
    let run = kiwi_runner::execute(&env, &reqs[0], run).unwrap();
    assert_eq!(run.status, RunStatus::Skipped);
    assert!(run.reason.unwrap().contains("precheck"));
    assert!(run.worktree.is_none());

    let (_dir2, env2, a2) = setup("delete", "");
    let reqs = collect(&env2, &env2.db().unwrap(), &a2, &CollectOpts::default()).unwrap();
    let run = kiwi_runner::prepare(&env2, &reqs[0]).unwrap();
    let run = kiwi_runner::execute(&env2, &reqs[0], run).unwrap();
    assert_eq!(run.status, RunStatus::Succeeded);
    assert!(!Path::new(run.worktree.as_deref().unwrap()).exists(), "deleted");
}

#[test]
fn session_reuse_resumes_in_the_same_worktree() {
    let (dir, env, a) = setup("keep", "session: reuse\n");
    let db = env.db().unwrap();
    let mut runs = vec![];
    for _ in 0..2 {
        let reqs = collect(&env, &db, &a, &CollectOpts::default()).unwrap();
        let run = kiwi_runner::prepare(&env, &reqs[0]).unwrap();
        runs.push(kiwi_runner::execute(&env, &reqs[0], run).unwrap());
    }
    assert_eq!(runs[0].status, RunStatus::Succeeded);
    assert_eq!(runs[1].status, RunStatus::Succeeded);
    assert_eq!(runs[0].worktree, runs[1].worktree, "second run reuses the worktree");
    assert_eq!(runs[0].branch, runs[1].branch);
    let base = std::fs::canonicalize(dir.path()).unwrap();
    let args = std::fs::read_to_string(base.join("root/args.txt")).unwrap();
    assert!(args.contains("--resume\n11111111-2222-4333-8444-555555555555"), "{args}");
}

const FAKE_CLAUDE_PR: &str = r#"#!/bin/sh
printf '%s\n' "$@" > "$PWD/../../../args.txt"
echo "fixed" > FIX.md
git add FIX.md
git -c user.name=Fake -c user.email=fake@example.com commit -q -m "fix it"
mkdir -p .kiwi
printf '# Fix the thing\n\n## Summary\nFixed it.\n' > .kiwi/pr.md
echo '{"type":"result","subtype":"success","is_error":false,"total_cost_usd":0.01,"num_turns":2,"result":"Done.","session_id":"11111111-2222-4333-8444-555555555555"}'
"#;

const FAKE_GH: &str = r#"#!/bin/sh
printf '%s\n' "$@" > "$KIWI_GH_LOG"
echo "https://github.com/me/demo/pull/7"
"#;

#[test]
fn pull_request_via_kiwi_pr_skill() {
    let (dir, env, _) = setup("keep", "pull_request: { draft: true }\n");
    let base = std::fs::canonicalize(dir.path()).unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::write(base.join("claude"), FAKE_CLAUDE_PR).unwrap();
    // A GitHub-like remote for the local project: a bare repo set as its origin.
    let gh_remote = base.join("github.git");
    sh(&base, &["init", "-q", "--bare", gh_remote.to_str().unwrap()]);
    sh(&base.join("upstream"), &["remote", "add", "origin", gh_remote.to_str().unwrap()]);
    let gh = base.join("gh");
    std::fs::write(&gh, FAKE_GH).unwrap();
    std::fs::set_permissions(&gh, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::env::set_var("KIWI_GH", &gh);
    std::env::set_var("KIWI_GH_LOG", base.join("gh.txt"));
    let toml = base.join("config/kiwi.toml");
    let text = std::fs::read_to_string(&toml).unwrap().replace("[projects.demo]\n", "[projects.demo]\nrepo = \"me/demo\"\n");
    std::fs::write(&toml, text).unwrap();
    let env = Env::load(env.paths.config_dir.clone()).unwrap();
    let a = Automation::load(&env.paths.automations_dir().join("demo.md")).unwrap();

    // The bundled kiwi-pr skill loads automatically, no install step.
    let reqs = collect(&env, &env.db().unwrap(), &a, &CollectOpts::default()).unwrap();
    let run = kiwi_runner::execute(&env, &reqs[0], kiwi_runner::prepare(&env, &reqs[0]).unwrap()).unwrap();
    assert_eq!(run.status, RunStatus::Succeeded, "{:?}", run.reason);
    assert_eq!(run.pr_url.as_deref(), Some("https://github.com/me/demo/pull/7"));
    let branch = run.branch.clone().unwrap();
    sh(&gh_remote, &["rev-parse", "--verify", &branch]);
    let gh_args = std::fs::read_to_string(base.join("gh.txt")).unwrap();
    assert!(gh_args.contains("--repo\nme/demo") && gh_args.contains("--draft") && gh_args.contains("Fix the thing"), "{gh_args}");
    let args = std::fs::read_to_string(base.join("root/args.txt")).unwrap();
    assert!(args.contains("kiwi-pr"), "prompt asks for the skill");
    let wt = Path::new(run.worktree.as_deref().unwrap());
    assert!(wt.join(".claude/skills/kiwi-pr/SKILL.md").exists());
    // .kiwi/ is never committed.
    let tracked = std::process::Command::new("git").arg("-C").arg(wt).args(["ls-files"]).output().unwrap();
    assert!(!String::from_utf8_lossy(&tracked.stdout).contains(".kiwi"));
}

const FAKE_CLAUDE_NOOP: &str = r#"#!/bin/sh
echo '{"type":"system","subtype":"init","session_id":"11111111-2222-4333-8444-555555555555"}'
echo '{"type":"assistant","message":{"content":[{"type":"text","text":"Nothing to do here."}]}}'
echo '{"type":"result","subtype":"success","is_error":false,"total_cost_usd":0.01,"num_turns":1,"result":"Nothing to do.","session_id":"11111111-2222-4333-8444-555555555555"}'
"#;

const FAKE_CLAUDE_ERROR: &str = r#"#!/bin/sh
echo '{"type":"system","subtype":"init","session_id":"11111111-2222-4333-8444-555555555555"}'
echo '{"type":"result","subtype":"error_during_execution","is_error":true,"total_cost_usd":0.01,"num_turns":1,"session_id":"11111111-2222-4333-8444-555555555555"}'
"#;

fn with_claude(dir: &tempfile::TempDir, script: &str) {
    let base = std::fs::canonicalize(dir.path()).unwrap();
    std::fs::write(base.join("claude"), script).unwrap();
}

fn run_once(env: &Env, a: &Automation) -> kiwi_core::db::Run {
    let reqs = collect(env, &env.db().unwrap(), a, &CollectOpts { ignore_dedupe: true, ..Default::default() }).unwrap();
    kiwi_runner::execute(env, &reqs[0], kiwi_runner::prepare(env, &reqs[0]).unwrap()).unwrap()
}

#[test]
fn never_pushes_to_a_protected_branch() {
    let (_dir, env, a) = setup("keep", "");
    // Protect kiwi's own branches to force the case.
    let cfg_file = env.paths.config_file();
    let text = std::fs::read_to_string(&cfg_file).unwrap();
    std::fs::write(&cfg_file, format!("protected_branches = [\"kiwi/*\"]\n{text}")).unwrap();
    let env = Env::load(env.paths.config_dir.clone()).unwrap();
    let run = run_once(&env, &a);
    assert_eq!(run.status, RunStatus::Failed);
    assert!(!run.pushed);
    assert!(run.reason.as_deref().unwrap().contains("protected branch"), "{:?}", run.reason);
    // Nothing reached the upstream.
    let up = std::fs::canonicalize(_dir.path()).unwrap().join("upstream");
    let out = std::process::Command::new("git").arg("-C").arg(&up).args(["branch", "--list", "kiwi/*"]).output().unwrap();
    assert!(String::from_utf8_lossy(&out.stdout).trim().is_empty());
}

#[test]
fn on_start_outputs_and_changes_reach_actions() {
    let extra = "on_start:\n  - rec.start: \"go\"\non_success:\n  - rec.done: \"start said {{ actions.rec.start.n }}; files {{ run.changed_files | join(',') }}\"\n";
    let (dir, env, _) = setup("keep", extra);
    // A connector that records each act request and answers start with {"n": 7}.
    let conn = env.paths.connectors_dir().join("rec");
    std::fs::create_dir_all(&conn).unwrap();
    std::fs::write(conn.join("connector.toml"), "id = \"rec\"\ncommand = \"run.sh\"\n[provides]\nactions = [\"start\", \"done\"]\n").unwrap();
    std::fs::write(
        conn.join("run.sh"),
        "#!/bin/sh\nread line\necho \"$line\" >> acts.log\ncase \"$line\" in\n  *'\"action\":\"start\"'*) echo '{\"ok\":true,\"result\":{\"n\":7}}' ;;\n  *) echo '{\"ok\":true,\"result\":null}' ;;\nesac\n",
    )
    .unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(conn.join("run.sh"), std::fs::Permissions::from_mode(0o755)).unwrap();
    // The prompt can use on_start results too.
    let auto = env.paths.automations_dir().join("demo.md");
    let text = std::fs::read_to_string(&auto).unwrap().replace("Do {{ project.name }} work.", "Do work (start: {{ actions.rec.start.n }}).");
    std::fs::write(&auto, text).unwrap();
    let env = Env::load(env.paths.config_dir.clone()).unwrap();
    let a = Automation::load(&auto).unwrap();

    let run = run_once(&env, &a);
    assert_eq!(run.status, RunStatus::Succeeded, "{:?}", run.reason);
    let prompt = std::fs::read_to_string(env.paths.run_dir(&run.id).join("prompt.md")).unwrap();
    assert!(prompt.contains("Do work (start: 7)"), "{prompt}");
    let acts: Vec<serde_json::Value> =
        std::fs::read_to_string(conn.join("acts.log")).unwrap().lines().map(|l| serde_json::from_str(l).unwrap()).collect();
    assert_eq!(acts.len(), 2);
    assert_eq!(acts[0]["action"], "start");
    let done = &acts[1];
    assert_eq!(done["args"], "start said 7; files CHANGED.md");
    assert_eq!(done["run"]["changed_files"][0], "CHANGED.md");
    assert_eq!(done["run"]["commits"][0]["subject"], "fake change");
    assert!(done["run"]["diff"].as_str().unwrap().contains("CHANGED.md"));
    drop(dir);
}

#[test]
fn no_changes_policy() {
    let (dir, env, a) = setup("keep", "");
    with_claude(&dir, FAKE_CLAUDE_NOOP);
    let run = run_once(&env, &a);
    assert_eq!(run.status, RunStatus::Succeeded, "default: no changes still succeeds");
    assert!(!run.changed);

    let (dir, env, a) = setup("keep", "no_changes: skip\n");
    with_claude(&dir, FAKE_CLAUDE_NOOP);
    let run = run_once(&env, &a);
    assert_eq!(run.status, RunStatus::Skipped);
    assert!(run.reason.as_deref().unwrap().starts_with("no changes"));

    let (dir, env, a) = setup("keep", "no_changes: fail\nretry: { max: 1, delay: 1m }\n");
    with_claude(&dir, FAKE_CLAUDE_NOOP);
    let run = run_once(&env, &a);
    assert_eq!(run.status, RunStatus::Failed);
    assert!(run.retry_at.is_some(), "a no-change failure is retried");

    // The normal fake claude commits, so it passes the check.
    let (_dir, env, a) = setup("keep", "no_changes: fail\n");
    assert_eq!(run_once(&env, &a).status, RunStatus::Succeeded);
}

#[test]
fn failed_run_schedules_a_retry_and_holds_on_failure_actions() {
    let (dir, env, a) = setup("delete", "retry: { max: 2, delay: 1m }\non_failure:\n  - nope.comment: x\n");
    with_claude(&dir, FAKE_CLAUDE_ERROR);
    let run = run_once(&env, &a);
    assert_eq!(run.status, RunStatus::Failed);
    let at = run.retry_at.expect("retry scheduled");
    let wait = (at - chrono::Local::now()).num_seconds();
    assert!((50..=70).contains(&wait), "{wait}s");
    // The bogus action would add "action errors" if it had run.
    assert!(!run.reason.as_deref().unwrap_or("").contains("action errors"), "{:?}", run.reason);
    let stored = env.db().unwrap().get_run(&run.id).unwrap().unwrap();
    assert_eq!(stored.retry_at.map(|t| t.timestamp()), Some(at.timestamp()));

    // The last attempt does not retry and runs on_failure.
    let req = kiwi_runner::run::rerun_request(&env, &stored).unwrap();
    let mut prev = stored.clone();
    prev.attempt = 2;
    let last = kiwi_runner::run::prepare_retry(&env, &req, &prev).unwrap();
    assert_eq!((last.attempt, last.retry_of.as_deref()), (3, Some(prev.id.as_str())));
    let last = kiwi_runner::execute(&env, &req, last).unwrap();
    assert_eq!(last.status, RunStatus::Failed);
    assert!(last.retry_at.is_none());
    assert!(last.reason.as_deref().unwrap().contains("action errors"), "{:?}", last.reason);
}

#[test]
fn writes_a_readable_transcript() {
    let (dir, env, a) = setup("keep", "");
    with_claude(&dir, FAKE_CLAUDE_NOOP);
    let run = run_once(&env, &a);
    let md = std::fs::read_to_string(env.paths.transcript_file(&run.id)).unwrap();
    assert!(md.contains("Do demo work.") && md.contains("Nothing to do here.") && md.contains("## Result: success"), "{md}");
}

const FAKE_CLAUDE_NO_PROJECT: &str = r#"#!/bin/sh
printf '%s\n' "$@" > "$PWD/../../args.txt"
pwd > "$PWD/../../pwd.txt"
echo "notes" > notes.md
echo '{"type":"system","subtype":"init","session_id":"11111111-2222-4333-8444-555555555555"}'
echo '{"type":"result","subtype":"success","is_error":false,"total_cost_usd":0.01,"num_turns":1,"result":"Summarised.","session_id":"11111111-2222-4333-8444-555555555555"}'
"#;

#[test]
fn project_less_run_works_in_an_empty_folder() {
    let (dir, env, _) = setup("keep", "");
    with_claude(&dir, FAKE_CLAUDE_NO_PROJECT);
    let path = env.paths.automations_dir().join("weekly.md");
    std::fs::write(&path, "---\nname: weekly\nprojects: none\n---\nProject: {{ project.name }}.\n").unwrap();
    let a = Automation::load(&path).unwrap();
    let run = run_once(&env, &a);

    assert_eq!(run.status, RunStatus::Succeeded, "reason: {:?}", run.reason);
    assert_eq!(run.project, kiwi_core::automation::NO_PROJECT);
    assert!(run.branch.is_none());
    assert!(!run.changed);
    let root = std::fs::canonicalize(dir.path()).unwrap().join("root");
    let pwd = std::fs::read_to_string(root.join("pwd.txt")).unwrap();
    assert!(pwd.trim().ends_with(&format!("work/{}", run.id)), "{pwd}");
    assert!(!Path::new(pwd.trim()).exists(), "the folder is removed after the run");
    let args = std::fs::read_to_string(root.join("args.txt")).unwrap();
    assert!(args.contains("empty working folder"), "{args}");
    assert!(args.contains("Project: ."), "no project name in the prompt: {args}");
    // No mirror was made.
    assert!(!root.join("repos/-.git").exists());
}

const FAKE_CLAUDE_MCP: &str = r#"#!/bin/sh
# Save the MCP config (it is removed after the run).
prev=""
for a in "$@"; do
  if [ "$prev" = "--mcp-config" ]; then cp "$a" "$PWD/../../mcp-copy.json"; fi
  prev="$a"
done
printf '%s\n' "$@" > "$PWD/../../args.txt"
echo '{"type":"system","subtype":"init","session_id":"11111111-2222-4333-8444-555555555555"}'
echo '{"type":"result","subtype":"success","is_error":false,"total_cost_usd":0.01,"num_turns":1,"result":"Forgot to publish.","session_id":"11111111-2222-4333-8444-555555555555"}'
"#;

#[test]
fn dashboard_run_without_a_snapshot_fails() {
    let (dir, env, _) = setup("keep", "");
    with_claude(&dir, FAKE_CLAUDE_MCP);
    let path = env.paths.automations_dir().join("weekly.md");
    std::fs::write(&path, "---\nname: weekly\nprojects: none\ndashboard:\n  title: Weekly\nclaude_ai_connectors:\n  Google Calendar: [list_events]\n---\nGo.\n").unwrap();
    let a = Automation::load(&path).unwrap();
    let run = run_once(&env, &a);

    assert_eq!(run.status, RunStatus::Failed);
    assert!(run.reason.as_deref().unwrap().contains("no dashboard snapshot"), "{:?}", run.reason);
    let root = std::fs::canonicalize(dir.path()).unwrap().join("root");
    let mcp: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(root.join("mcp-copy.json")).unwrap()).unwrap();
    let server = &mcp["mcpServers"]["kiwi_dashboard"];
    let args: Vec<String> = serde_json::from_value(server["args"].clone()).unwrap();
    assert!(args.windows(2).any(|w| w == ["--run", run.id.as_str()]), "{args:?}");
    assert!(args.windows(2).any(|w| w[0] == "--automation" && w[1] == "weekly"), "{args:?}");
    let cli = std::fs::read_to_string(root.join("args.txt")).unwrap();
    assert!(cli.contains("Weekly"), "the prompt names the dashboard");
    assert!(!cli.contains("--strict-mcp-config"), "claude.ai connectors need the account's servers");
    assert!(kiwi_core::dashboard::snapshot_ids(&env.paths, "weekly").is_empty());
}
