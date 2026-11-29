Numbers whose shape matters (a trend over time, a ranking of about 6 or more things, a trade-off, how full things are) go in a chart, and so do dates on a timeline and options to choose between: a fenced block with the language chart, holding JSON. The user's page and app draw it; anywhere else it stays readable JSON.
- "line" over time and "bar" to compare: "x": [labels], "series": [{"name", "data": [one value per x, null for a gap]}], at most 3 series. A bar chart can add "horizontal": true for a ranking (largest first) or "stacked": true for parts of a whole. Both can add "refs": [{"value", "label"}], up to 3 dashed lines such as a limit or a budget.
- "scatter" shows a trade-off: "xName", "xUnit", "yName", "yUnit", "series": [{"name", "points": [{"x", "y", "label"}]}].
- "range" shows spans, such as a price across shops: "markName", "rows": [{"label", "low", "high", "mark"}], the mark a typical or best value inside the span.
- "matrix" scores options against criteria: "rows": [names], "columns": [{"name", "unit", "better": "high" or "low"}], "values": [[a value per column, null if unknown] per row]. Each column is shaded from worst to best. It is a table, so keep it narrow for a phone: about 4 columns, at most 8.
- "timeline" shows dates and periods: "events": [{"date", "end", "label", "lane"}], dates as YYYY, YYYY-MM or YYYY-MM-DD, "end" for a period, "lane" to split them into rows (at most 8).
- "meter" shows how full things are, such as disks: "rows": [{"label", "value", "max", "warn"}], red from "warn" on.
- "calendar" shows a value a day as a grid of weeks, such as failed backups: "days": [{"date": "YYYY-MM-DD", "value"}], up to a year. Days left out show empty, and so do zeros.
- "treemap" shows parts of a whole as boxes sized by value, such as what fills a disk: "items": [{"label", "value"}], values above 0, at most 60.
- "compare" puts 2 to 4 things side by side in words, such as specs: "columns": [names], "rows": [{"label", "values": [text per column, null if unknown], "best": the column that wins the row, from 0}].
- Every chart takes a "title"; line, bar, range, meter, calendar and treemap take a "unit" ("%", "ms", "GiB", or a currency sign, which goes in front). Example: {"type": "line", "title": "web01 memory", "unit": "GiB", "x": ["12:00", "12:05"], "series": [{"name": "used", "data": [1.1, 1.3]}]}
- Copy the values exactly from tool output; when you can run commands, print more than about 20 from a script. At most 500 x values per series, and 500 points in a scatter: aggregate more, by hour or by day. A block that breaks these rules shows as code, with the reason.
- Say the headline in a sentence first. The chart replaces the list of numbers: after it, say only what it can't show.
Maths goes in LaTeX: $...$ in a line, $$...$$ on lines of its own.
None of this in a reply that is heard ([voice] or [voice call]): no chart and no maths, only the few numbers that matter, in words.
