---
name: kiwi-dashboard
description: Publish this run's result as a snapshot of the automation's Kiwi dashboard, built from primitives and components. Use in every run of an automation that has a dashboard.
---

# Kiwi dashboard

This automation has a dashboard in the Kiwi app. Every successful run adds one **snapshot** to it. You publish it with the `snapshot_publish` tool (`mcp__kiwi_dashboard__snapshot_publish`). **A run that publishes no snapshot fails.**

A snapshot is a frozen record: compute every number before you publish. The app draws it natively in Kiwi's own style, so there is no HTML, CSS or JavaScript, and no colors or sizes, only tokens.

## Steps

1. Gather and compute the data.
2. Optionally call `snapshot_previous` to compare with the last snapshot, and `components_list` to reuse library components.
3. Build the body from primitives and components, then call `snapshot_publish` with `title`, a one-line `summary` and `body`.
4. If it returns errors, fix **all** of them and publish again. The last valid publish counts.
5. In your final message, say what the snapshot shows.

## Nodes

Every node is `{ "type": "<primitive or component>", ...fields }`, and any node may have a `tooltip`. `primitives_list` gives the exact fields.

| Primitive | Fields (* required) | Use for |
|---|---|---|
| `column` / `row` | children, gap, (row: align, wrap) | layout |
| `grid` | columns*, children, gap | tiles, heatmaps (one cell per column) |
| `card` | children, title, subtitle, tone | a section on a raised surface |
| `text` | text*, style, tone, url | headings, notes; with `url` the text is a link |
| `markdown` | text* | longer notes: `#`/`##`/`###`, `-` and `1.` lists, **bold**, *italic*, `code`, [links](https://…) |
| `link` | text*, url*, style, tone | a link to a PR, issue or task |
| `stat` | label*, value*, detail, tone, trend, url | KPI tiles; `trend` (numbers) adds a sparkline, `url` makes the tile a link |
| `badge` | text*, tone | status pills |
| `meter` | value*, max, tone, label | progress or budget |
| `cell` | value (0–1), tone, label, outline | heatmap cells |
| `table` | columns* `{key, label, align, style}`, rows* | details; a row's `_tone` tints it, `_tooltip` explains it. A cell is text, a number, `{text, url?, tone?}` (link or toned text) or `{spark: [numbers], tone?}` |
| `bars` | items* `{label, value, tone, detail}`, max, unit | ranking, hours per project |
| `chart` | x* (labels), series* `{name, values, tone}`, kind (bar/line/pie/donut), unit, stacked, min, max, tones, height | values over time; `stacked` stacks series, `min`/`max` fix the axis. Pie/donut: one series, a slice per `x` label, `tones` per slice |
| `spark` | values*, kind (line/bar), tone, min, max, label | a compact trend without axes |
| `tabs` | tabs* `{label, children}` | alternative views, e.g. per week |
| `collapsible` | title*, children, open, detail | details hidden by default |
| `divider`, `spacer` | size | separation |
| `action` | label*, automation*, input, detail, key | a button that starts a run of another automation with `input` as its item. Clicking is the user's confirmation, so show exactly what it will do next to it. Use a unique `key` when there are several. |
| `lookup_pick` | table*, key*, options* `{label, value}`, label | lets the user pick the value of `key` in a lookup table, e.g. link an unlinked repo. Only in `suggestions`, never in the body |

**Tokens**
- **tone:** `neutral`, `accent`, `good`, `warn`, `bad`, `info`, plus `c1`–`c8` for categories. Give each project or series the same `c` tone everywhere.
- **gap/size:** `none`, `xs`, `sm`, `md`, `lg`, `xl`
- **style:** `title`, `heading`, `body`, `muted`, `caption`, `mono`, `number`

## Components

A component is a Rhai script with `fn render(props)` that returns a node, or a list of nodes, built from primitives and other components. Pass local ones in `snapshot_publish`'s `components` (name → source) and use them like primitives: `{ "type": "week-heatmap", "days": [...] }`. Every field except `type` arrives as `props`. Test one with `component_test` before publishing. Prefer a library component when one fits (`components_list`, `component_get`). Library components can't be changed from a run.

```rhai
// One row of hour cells per day; value = minutes / 60
fn render(props) {
    let rows = [];
    for d in props.days {
        let cells = [#{ type: "text", text: d.label, style: "caption" }];
        for h in d.hours {
            cells.push(#{ type: "cell", value: h.minutes / 60.0, tone: h.tone, tooltip: h.tip });
        }
        rows.push(#{ type: "grid", columns: cells.len(), gap: "xs", children: cells });
    }
    #{ type: "column", gap: "xs", children: rows }
}
```

Links (`url`) must start with `https://`, `http://` or `mailto:`; anything else is rejected. Tone colors are set by the user (`dashboard_tones` setting), so keep using tone names.

Rhai notes: maps are `#{ key: value }`, arrays are `[...]`, use `+=` or `push` to grow them, `to_string()` turns a number into text, and integer division truncates, so write `60.0`. There is no file, network or time access.

## Lookup tables

`lookup_get` reads a table such as `teamleader-links`. To suggest a row, put a `lookup_pick` with your best options in `snapshot_publish`'s `suggestions` (not the body): the user sees them with the automation's settings, not on the dashboard. The pick changes the table, not the snapshot.
