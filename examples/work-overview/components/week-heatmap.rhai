// Hours × weekdays heatmap. props: hours [8, 9, …], days [{label, cells: [{value 0–1, tone, label?, tooltip?, outline?}]}] (one cell per hour)
fn render(props) {
    let cols = props.hours.len() + 1;
    let header = [#{ type: "text", text: "", style: "caption" }];
    for h in props.hours {
        header.push(#{ type: "text", text: h.to_string() + ":00", style: "caption" });
    }
    let rows = [#{ type: "grid", columns: cols, gap: "xs", children: header }];
    for d in props.days {
        let cells = [#{ type: "text", text: d.label, style: "caption" }];
        for c in d.cells {
            let cell = #{ type: "cell", value: c.value, tone: c.tone ?? "accent" };
            if c.label != () { cell.label = c.label; }
            if c.tooltip != () { cell.tooltip = c.tooltip; }
            if c.outline != () { cell.outline = c.outline; }
            cells.push(cell);
        }
        rows.push(#{ type: "grid", columns: cols, gap: "xs", children: cells });
    }
    #{ type: "column", gap: "xs", children: rows }
}
