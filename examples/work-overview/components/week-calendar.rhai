// Week calendar: hours as rows, days as columns; each hour names its busiest project in that project's full color (the minutes are in the label). props: hours [8, …, 19], days [{label, cells: {"9": {name, minutes, tone, more?, tl?, tooltip?, unlinked?, meeting?}}}]; `tl` (the Teamleader project) shows as a second line
fn render(props) {
    let cols = props.days.len() + 1;
    // Taller cells when any of them has a second line.
    let size = "md";
    for d in props.days {
        for c in d.cells.values() {
            if c.tl != () && c.tl != "" { size = "lg"; }
        }
    }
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
                cells.push(#{ type: "cell", value: 0, size: size });
                continue;
            }
            let label = c.name;
            if c.minutes > 0 { label += " " + c.minutes.to_string() + "m"; }
            if (c.more ?? 0) > 0 { label += "  +" + c.more.to_string(); }
            if c.tl != () && c.tl != "" { label += "\n" + c.tl; }
            let cell = #{ type: "cell", value: 1.0, tone: c.tone ?? "accent", label: label, align: "start", size: size };
            if c.tooltip != () { cell.tooltip = c.tooltip; }
            if c.unlinked == true { cell.outline = "warn"; } else if c.meeting == true { cell.outline = "info"; }
            cells.push(cell);
        }
        rows.push(#{ type: "grid", columns: cols, gap: "xs", children: cells });
    }
    #{ type: "column", gap: "xs", children: rows }
}
