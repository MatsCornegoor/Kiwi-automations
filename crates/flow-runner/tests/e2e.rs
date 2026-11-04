//! Full run against a fake `claude` that commits a file and prints stream-json.

use flow_core::automation::Automation;
use flow_core::db::RunStatus;
use flow_runner::trigger::{collect, CollectOpts};
use flow_runner::Env;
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
        config_dir.join("flow.toml"),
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
    let run = flow_runner::prepare(&env, &reqs[0]).unwrap();
    let run = flow_runner::execute(&env, &reqs[0], run).unwrap();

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
    assert!(env_txt.contains("FLOW_RUN=1"));
    assert!(!env_txt.contains("FLOW_E2E_SECRET"), "secrets must not leak into the claude env");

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
    let run = flow_runner::prepare(&env, &reqs[0]).unwrap();
    let run = flow_runner::execute(&env, &reqs[0], run).unwrap();
    assert_eq!(run.status, RunStatus::Skipped);
    assert!(run.reason.unwrap().contains("precheck"));
    assert!(run.worktree.is_none());

    let (_dir2, env2, a2) = setup("delete", "");
    let reqs = collect(&env2, &env2.db().unwrap(), &a2, &CollectOpts::default()).unwrap();
    let run = flow_runner::prepare(&env2, &reqs[0]).unwrap();
    let run = flow_runner::execute(&env2, &reqs[0], run).unwrap();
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
        let run = flow_runner::prepare(&env, &reqs[0]).unwrap();
        runs.push(flow_runner::execute(&env, &reqs[0], run).unwrap());
    }
    assert_eq!(runs[0].status, RunStatus::Succeeded);
    assert_eq!(runs[1].status, RunStatus::Succeeded);
    assert_eq!(runs[0].worktree, runs[1].worktree, "second run reuses the worktree");
    assert_eq!(runs[0].branch, runs[1].branch);
    let base = std::fs::canonicalize(dir.path()).unwrap();
    let args = std::fs::read_to_string(base.join("root/args.txt")).unwrap();
    assert!(args.contains("--resume\n11111111-2222-4333-8444-555555555555"), "{args}");
}
