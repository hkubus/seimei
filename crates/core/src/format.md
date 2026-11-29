Numbers whose shape matters (a trend over time, a ranking of about 6 or more things, a trade-off, how full things are) go in a chart: a fenced block with the language chart, holding JSON. The user's page and app draw it; anywhere else it stays readable JSON.
- "line" over time and "bar" to compare: "x": [labels], "series": [{"name", "data": [one value per x, null for a gap]}], at most 3 series. A bar chart can add "horizontal": true for a ranking (largest first) or "stacked": true for parts of a whole. Both can add "refs": [{"value", "label"}], up to 3 dashed lines such as a limit or a budget.
- "scatter" shows a trade-off: "xName", "xUnit", "yName", "yUnit", "series": [{"name", "points": [{"x", "y", "label"}]}].
- "meter" shows how full things are, such as disks: "rows": [{"label", "value", "max", "warn"}], red from "warn" on.
- Every chart takes a "title"; line, bar and meter take a "unit" ("%", "ms", "GiB", or a currency sign, which goes in front). Example: {"type": "line", "title": "web01 memory", "unit": "GiB", "x": ["12:00", "12:05"], "series": [{"name": "used", "data": [1.1, 1.3]}]}
- Copy the values exactly from tool output, and for more than about 20 print the JSON from a script. At most 500 values: aggregate more, by hour or by day. A block that breaks these rules shows as code, with the reason.
- Say the headline in a sentence first. The chart replaces the list of numbers: after it, say only what it can't show.
Maths goes in LaTeX: $...$ in a line, $$...$$ on lines of its own.
