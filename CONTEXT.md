# Kiwi

Kiwi runs Claude Code automations locally: connectors and schedules start sandboxed Claude sessions, and their results can be shown in the Kiwi app.

## Language

### Data sources

**Connector**:
A Kiwi plugin (manifest + executable) that provides sources, actions, skills or an MCP server to automations.
_Avoid_: integration, plugin

**Claude.ai connector**:
An MCP integration attached to the user's claude.ai account (Google Calendar, Gmail, …), opted into per automation tool by tool.
_Avoid_: calling it just "connector"

**Lookup table**:
A named key → values table owned by Kiwi, edited in the app or through Kiwi's MCP, and read by runs (e.g. `teamleader-links`: repo → Teamleader project and task).
_Avoid_: map file, config file

### Automations

**Project**:
A git repo registered with Kiwi that runs can work in.

**Automation**:
A markdown file with a trigger and a prompt that starts runs, in zero or more projects.

**Project-less automation**:
An automation with no project attached; each of its runs works in an empty folder without git or pull requests.
_Avoid_: scratch project, dummy repo

**Run**:
One Claude session started by an automation, for one item in one project, or in no project for a project-less automation.

### Dashboards

**Dashboard**:
A named view owned by one automation, drawn natively by the Kiwi app, showing its latest snapshot with access to earlier ones.
_Avoid_: report page, webview, embedded HTML

**Snapshot**:
The finished data and components one successful run produced for its automation's dashboard.
_Avoid_: version, report

**Publish**:
A run handing its snapshot to Kiwi, which validates it immediately; the last valid publish of a run becomes its snapshot.

**Dashboard action**:
A button in a snapshot that starts a run of a named automation with data from that snapshot; clicking it is the user's confirmation.
_Avoid_: dashboard code that performs side effects

**Component**:
A reusable building block of a dashboard that turns data into a tree of primitives.
_Avoid_: widget (reserved for the app's own UI code)

**Component library**:
The shared set of components every dashboard can use; changed only deliberately (by you or an interactive Claude session), never by an automated run.

**Local component**:
A component defined inside one dashboard by the run that produced it; it can be promoted into the component library.

**Re-render**:
Expanding a stored snapshot again from the nodes its run published, with today's component library; the data is not recomputed.
_Avoid_: refresh, rerun (a rerun is a new run)

**Promote**:
Copying a local component into the component library so other dashboards can use it.

**Primitive**:
One of the fixed drawing elements built into Kiwi (row, grid, text, cell, bar, …) that components are made of.

**Style token**:
A named design value (spacing, color role, radius, font) and the only way a component may express style.
_Avoid_: raw colors, pixel values

## Relationships

- An **Automation** targets zero or more **Projects**; with zero it is a **Project-less automation**
- An **Automation** owns at most one **Dashboard**
- Each successful **Run** adds one **Snapshot** to its automation's **Dashboard**; a failed run adds none
- A **Run** of an automation with a **Dashboard** that produces no **Snapshot** has failed
- A **Snapshot** is made of one or more **Components**
- A **Dashboard action** starts one **Run** of another **Automation** per click; once that run succeeds the action is disabled for that **Snapshot**
- A **Snapshot** may suggest rows for a **Lookup table** (its suggestions, shown with the automation's settings rather than on the **Dashboard**); picking one changes the table, not the frozen **Snapshot**
- A **Dashboard action** reads **Lookup tables** as they are when clicked, not as they were when the snapshot was made
- A **Component** is either in the **Component library** or a **Local component** of one **Snapshot**
- A **Snapshot** keeps a copy of every **Component** it uses, so it always looks as it did when produced, until it is **Re-rendered**
- A **Snapshot** can be deleted; its **Run** stays
- **Style tokens** keep their names in a **Snapshot**; the colors behind tone tokens come from the user's settings when it is drawn
- A **Component** is a tree of **Primitives** styled only with **Style tokens**

## Flagged ambiguities

- "connector" — means both a Kiwi **Connector** and a **Claude.ai connector**; resolved: two distinct terms, a run uses a claude.ai connector only when its automation names the allowed tools.
- "embed HTML + JS in the app" — Kiwi is a native egui app, not Electron; resolved: dashboards are drawn natively from a spec, not as embedded web pages.
- "logic code" — resolved into three kinds: computing data (in the run), interaction while viewing (the app's built-in interactive primitives: tabs, collapsibles, tooltips, links, actions and lookup picks; components run once, at publish, and can't respond to the user), side effects (Kiwi actions/scripts, never dashboard code).
