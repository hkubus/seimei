import Foundation

/// A VoiceOver description for a chart spec: the title and kind, then a sentence per row,
/// mirroring web's hidden data table and Android's Charts.kt content description.
public func chartAccessibilityDescription(_ spec: ChartSpec) -> String {
    var lines: [String] = []
    let heading = [spec.title, kindName(spec.kind)]
        .compactMap { $0 }
        .filter { !$0.isEmpty }
        .joined(separator: ". ")
    if !heading.isEmpty { lines.append(heading) }
    if let unit = spec.unit, !unit.isEmpty { lines.append("Unit: \(unit)") }

    switch spec.kind {
    case "bar", "line":
        for s in spec.series {
            var pts: [String] = []
            for (i, label) in spec.x.enumerated().prefix(8) {
                guard i < s.values.count, let v = s.values[i] else { continue }
                pts.append("\(label) \(chartNum(v))")
            }
            lines.append(seriesLine(s.name, pts, total: min(spec.x.count, s.values.count)))
        }
    case "scatter":
        for s in spec.scatter {
            let pts = s.points.prefix(8).map { p in
                var text = "(\((chartNum(p.x))), \((chartNum(p.y))))"
                if let label = p.label, !label.isEmpty { text += " \(label)" }
                return text
            }
            lines.append(seriesLine(s.name, Array(pts), total: s.points.count))
        }
        let axes = [spec.xName, spec.yName].compactMap { $0 }.filter { !$0.isEmpty }
        if !axes.isEmpty { lines.append(axes.joined(separator: " vs ")) }
    case "meter":
        for m in spec.meters {
            lines.append("\(m.label): \(chartNum(m.value)) of \(chartNum(m.max))\(unitSuffix(spec.unit))")
        }
    case "range":
        for r in spec.ranges {
            var text = "\(r.label): \(chartNum(r.low)) to \(chartNum(r.high))\(unitSuffix(spec.unit))"
            if let mark = r.mark {
                text += ", \(spec.markName ?? "mark") \(chartNum(mark))"
            }
            lines.append(text)
        }
    case "matrix":
        if let m = spec.matrix {
            let cols = m.columns.map { col in col.unit.map { "\(col.name) (\($0))" } ?? col.name }
            for (r, rowName) in m.rows.enumerated() {
                let vals = r < m.values.count ? m.values[r] : []
                let cells = cols.enumerated().map { c, name in
                    let v = c < vals.count ? vals[c] : nil
                    return "\(name) \(v.map(chartNum) ?? "none")"
                }
                lines.append("\(rowName): \(cells.joined(separator: ", "))")
            }
        }
    case "compare":
        if let c = spec.compare {
            for row in c.rows {
                let cells = c.columns.enumerated().map { i, name in
                    let v = i < row.values.count ? row.values[i] : nil
                    return "\(name) \(v ?? "none")"
                }
                lines.append("\(row.label): \(cells.joined(separator: ", "))")
            }
        }
    case "calendar":
        let days = spec.calendar.sorted { $0.date < $1.date }
        if let first = days.first, let last = days.last {
            lines.append("Days from \(first.date) to \(last.date)")
        }
        for d in days.prefix(20) {
            lines.append("\(d.date): \(chartNum(d.value))\(unitSuffix(spec.unit))")
        }
        if days.count > 20 { lines.append("and \(days.count - 20) more days") }
    case "timeline":
        for ev in spec.timeline {
            var text = "\(ev.date): \(ev.label)"
            if !ev.lane.isEmpty { text += " (\(ev.lane))" }
            if let end = ev.end { text += ", until \(end)" }
            lines.append(text)
        }
    case "treemap":
        for item in spec.treemap.sorted(by: { $0.value > $1.value }) {
            lines.append("\(item.label): \(chartNum(item.value))\(unitSuffix(spec.unit))")
        }
    default:
        break
    }
    if lines.isEmpty { return "Chart" }
    return lines.joined(separator: ". ")
}

private func kindName(_ kind: String) -> String {
    switch kind {
    case "bar": return "Bar chart"
    case "line": return "Line chart"
    case "scatter": return "Scatter plot"
    case "meter": return "Meter chart"
    case "range": return "Range chart"
    case "matrix": return "Matrix table"
    case "compare": return "Comparison table"
    case "calendar": return "Calendar"
    case "timeline": return "Timeline"
    case "treemap": return "Treemap"
    default: return "Chart"
    }
}

private func seriesLine(_ name: String, _ points: [String], total: Int? = nil) -> String {
    var text = name.isEmpty ? "Series" : name
    if !points.isEmpty { text += ": " + points.joined(separator: ", ") }
    if let total, total > points.count { text += ", and \(total - points.count) more" }
    return text
}

private func unitSuffix(_ unit: String?) -> String {
    guard let unit, !unit.isEmpty else { return "" }
    return " \(unit)"
}

private func chartNum(_ value: Double) -> String {
    value == floor(value) ? "\(Int(value))" : String(format: "%.1f", value)
}
