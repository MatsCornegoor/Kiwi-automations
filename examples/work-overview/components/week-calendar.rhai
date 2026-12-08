// Week calendar: hours as rows, days as columns; each hour names its busiest project. props: hours [8, …, 19], days [{label, cells: {"9": {name, minutes, total?, tone, more?, tooltip?, unlinked?, meeting?}}}]
fn render(props) {
    let cols = props.days.len() + 1;
    let header = [#{ type: "text", text: "", style: "caption" }];
    for d in props.days {
        header.push(#{ type: "text", text: d.label, style: "caption" });
    }
    let rows = [#{ type: "grid", columns: cols, gap: "xs", children: header }];
    for h in props.hours {
        let hh = if h < 10 { "0" + h.to_string() } else { h.to_string() };
        let cells = [#{ type: "text", text: hh + ":00", style: "caption" }];
        for d in props.days {
            let c = d.cells[h.to_string()];
            if c == () {
                cells.push(#{ type: "cell", value: 0, size: "md" });
                continue;
            }
            let total = c.total ?? c.minutes;
            let label = c.name;
            if c.minutes > 0 { label += " " + c.minutes.to_string() + "m"; }
            if (c.more ?? 0) > 0 { label += "  +" + c.more.to_string(); }
            let cell = #{ type: "cell", value: min(total / 60.0, 1.0), tone: c.tone ?? "accent", label: label, align: "start", size: "md" };
            if c.tooltip != () { cell.tooltip = c.tooltip; }
            if c.unlinked == true { cell.outline = "warn"; } else if c.meeting == true { cell.outline = "info"; }
            cells.push(cell);
        }
        rows.push(#{ type: "grid", columns: cols, gap: "xs", children: cells });
    }
    #{ type: "column", gap: "xs", children: rows }
}
