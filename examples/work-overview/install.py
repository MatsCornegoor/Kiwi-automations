#!/usr/bin/env python3
"""Install the weekly work overview into a Kiwi config folder.

    python3 install.py [--config-dir ~/.config/kiwi] [--force]

Copies the two automations (disabled), the `work-collect` script, the
`week-calendar` and `week-heatmap` components and the Kiwi copy of the work-overview skill. The
skill's collect.py is copied from ~/.claude/skills/work-overview, which stays
the interactive version. teamleader-map.json becomes the `teamleader-links`
lookup table (rows already in the table are kept); repos in its `skip` list
become rows with `"skip": true`. After that the table is the only copy: the
interactive skill reads and writes it too.
"""

import argparse
import json
import os
import shutil
import stat

HERE = os.path.dirname(os.path.realpath(__file__))
SOURCE_SKILL = os.path.expanduser("~/.claude/skills/work-overview")


def copy(src, dest, force):
    if os.path.exists(dest) and not force:
        print(f"keep     {dest} (exists; --force to replace)")
        return
    os.makedirs(os.path.dirname(dest), exist_ok=True)
    shutil.copy2(src, dest)
    print(f"wrote    {dest}")


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--config-dir", default=os.environ.get("KIWI_CONFIG_DIR", "~/.config/kiwi"))
    ap.add_argument("--force", action="store_true")
    a = ap.parse_args()
    cfg = os.path.expanduser(a.config_dir)

    for name in ("work-overview.md", "work-overview-write.md"):
        copy(os.path.join(HERE, "automations", name), os.path.join(cfg, "automations", name), a.force)
    script = os.path.join(cfg, "scripts", "work-collect.py")
    copy(os.path.join(HERE, "scripts", "work-collect.py"), script, a.force)
    os.chmod(script, os.stat(script).st_mode | stat.S_IXUSR)
    for comp in ("week-calendar.rhai", "week-heatmap.rhai"):
        copy(os.path.join(HERE, "components", comp), os.path.join(cfg, "components", comp), a.force)

    skill = os.path.join(cfg, "skills", "work-overview")
    copy(os.path.join(HERE, "skills", "work-overview", "SKILL.md"), os.path.join(skill, "SKILL.md"), a.force)
    # Always refresh collect.py: the interactive skill is its source.
    copy(os.path.join(SOURCE_SKILL, "scripts", "collect.py"), os.path.join(skill, "scripts", "collect.py"), True)

    map_file = os.path.join(SOURCE_SKILL, "teamleader-map.json")
    table_file = os.path.join(cfg, "lookups", "teamleader-links.json")
    if os.path.exists(map_file):
        with open(map_file) as f:
            links = json.load(f)
        table = {"description": "repo or calendar key → Teamleader project and task (from teamleader-map.json)", "rows": {}}
        if os.path.exists(table_file):
            with open(table_file) as f:
                table = json.load(f)
        added = 0
        for key in links.get("skip", []):
            if key not in table["rows"]:
                table["rows"][key] = {"skip": True, "label": "skipped: never written to Teamleader"}
        for key, v in links.items():
            if not isinstance(v, dict) or key in table["rows"]:
                continue
            row = dict(v)
            row["label"] = f"{v.get('project_name', '?')} › {v.get('task_name', '?')}"
            table["rows"][key] = row
            added += 1
        os.makedirs(os.path.dirname(table_file), exist_ok=True)
        with open(table_file, "w") as f:
            json.dump(table, f, indent=2, ensure_ascii=False)
        print(f"lookup   {table_file}: {added} rows added, {len(table['rows'])} in total")
    print("\nBoth automations are disabled. Run `kiwi automations run work-overview` to try it, then enable it.")


if __name__ == "__main__":
    main()
