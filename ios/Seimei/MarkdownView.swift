import Charts
import SeimeiKit
import SwiftUI
import UIKit

/// Renders seimei's reply Markdown using Android's exact `Tokens` surfaces and spacing, plus native Swift Charts.
struct MarkdownView: View {
    let text: String
    var live = false
    @Environment(\.tokens) private var t

    var body: some View {
        let blocks = MarkdownParser.parse(text, live: live)
        VStack(alignment: .leading, spacing: 10) {
            ForEach(Array(blocks.enumerated()), id: \.offset) { _, block in
                blockView(block)
            }
        }
        .foregroundStyle(t.text)
    }

    @ViewBuilder
    private func blockView(_ block: MarkdownBlock) -> some View {
        switch block {
        case .heading(let level, let text):
            inlineText(text)
                .font(headingFont(level))
                .fontWeight(.semibold)
                .foregroundStyle(t.text)
                .padding(.top, 4)

        case .paragraph(let text):
            inlineText(text)
                .font(.system(size: 16))
                .lineSpacing(4)
                .foregroundStyle(t.text)
                .textSelection(.enabled)

        case .code(let lang, let code):
            codeBlock(lang: lang, code: code)

        case .math(let expr):
            ScrollView(.horizontal, showsIndicators: false) {
                Text(expr)
                    .font(.system(size: 17, design: .serif))
                    .italic()
                    .foregroundStyle(t.text)
                    .textSelection(.enabled)
                    .padding(.vertical, 6)
                    .padding(.horizontal, 10)
            }
            .frame(maxWidth: .infinity, alignment: .center)

        case .quote(let text):
            HStack(alignment: .top, spacing: 12) {
                Rectangle()
                    .fill(t.outline)
                    .frame(width: 2)
                inlineText(text)
                    .font(.system(size: 15))
                    .foregroundStyle(t.text2)
            }
            .padding(.leading, 2)

        case .list(let ordered, let items):
            listBlock(ordered: ordered, items: items)

        case .table(let headers, let rows):
            tableBlock(headers: headers, rows: rows)

        case .rule:
            Rectangle()
                .fill(t.containerHigh)
                .frame(height: 1)
                .padding(.vertical, 4)

        case .pendingChart:
            RoundedRectangle(cornerRadius: 16)
                .fill(t.container)
                .frame(height: 180)
                .overlay {
                    ProgressView().tint(t.primary)
                }

        case .chart(let spec):
            NativeChartView(spec: spec)
        }
    }

    private func codeBlock(lang: String, code: String) -> some View {
        VStack(alignment: .leading, spacing: 6) {
            HStack {
                if !lang.isEmpty {
                    Text(lang)
                        .font(.caption2.monospaced())
                        .foregroundStyle(t.text3)
                }
                Spacer()
                Button {
                    UIPasteboard.general.string = code
                } label: {
                    Image(systemName: "doc.on.doc")
                        .font(.caption)
                        .foregroundStyle(t.text3)
                }
                .buttonStyle(.plain)
            }
            ScrollView(.horizontal, showsIndicators: false) {
                Text(code)
                    .font(.system(size: 13, design: .monospaced))
                    .foregroundStyle(t.text)
                    .textSelection(.enabled)
            }
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 10)
        .background(t.surfaceLowest, in: RoundedRectangle(cornerRadius: 12))
    }

    private func listBlock(ordered: Bool, items: [String]) -> some View {
        VStack(alignment: .leading, spacing: 4) {
            ForEach(Array(items.enumerated()), id: \.offset) { idx, item in
                HStack(alignment: .top, spacing: 6) {
                    Text(ordered ? "\(idx + 1)." : "\u{2022}")
                        .font(.system(size: 16))
                        .foregroundStyle(t.text2)
                        .frame(minWidth: 20, alignment: .trailing)
                    inlineText(item)
                        .font(.system(size: 16))
                        .lineSpacing(3)
                        .foregroundStyle(t.text)
                }
            }
        }
    }

    private func tableBlock(headers: [String], rows: [[String]]) -> some View {
        ScrollView(.horizontal, showsIndicators: false) {
            VStack(alignment: .leading, spacing: 0) {
                tableRow(headers, isHeader: true)
                ForEach(Array(rows.enumerated()), id: \.offset) { _, row in
                    Rectangle().fill(t.containerHighest).frame(height: 1)
                    tableRow(row, isHeader: false)
                }
            }
        }
        .background(t.container, in: RoundedRectangle(cornerRadius: 16))
    }

    private func tableRow(_ cells: [String], isHeader: Bool) -> some View {
        HStack(spacing: 0) {
            ForEach(Array(cells.enumerated()), id: \.offset) { _, cell in
                inlineText(cell)
                    .font(.system(size: 14, weight: isHeader ? .semibold : .regular))
                    .foregroundStyle(isHeader ? t.text2 : t.text)
                    .frame(width: 140, alignment: .leading)
                    .padding(.horizontal, 12)
                    .padding(.vertical, 10)
            }
        }
    }

    private func inlineText(_ raw: String) -> Text {
        if let attr = try? AttributedString(
            markdown: raw,
            options: AttributedString.MarkdownParsingOptions(interpretedSyntax: .inlineOnlyPreservingWhitespace)
        ) {
            return Text(attr)
        }
        return Text(raw)
    }

    private func headingFont(_ level: Int) -> Font {
        switch level {
        case 1: return .system(size: 22)
        case 2: return .system(size: 19)
        case 3: return .system(size: 17)
        default: return .system(size: 15)
        }
    }
}

/// Renders parsed `ChartSpec` blocks natively with Swift Charts on Android's `t.container` card.
struct NativeChartView: View {
    let spec: ChartSpec
    @Environment(\.tokens) private var t

    private struct ChartPoint: Identifiable {
        let id: Int
        let x: String
        let series: String
        let value: Double
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            if let title = spec.title, !title.isEmpty {
                Text(title)
                    .font(.system(size: 14, weight: .semibold))
                    .foregroundStyle(t.text)
            }
            chartContent
        }
        .padding(14)
        .background(t.container, in: RoundedRectangle(cornerRadius: 16))
    }

    @ViewBuilder
    private var chartContent: some View {
        if spec.kind == "meter" && !spec.meters.isEmpty {
            meterChart
        } else if spec.kind == "bar" && !spec.x.isEmpty && !spec.series.isEmpty {
            barChart(chartPoints)
        } else if spec.kind == "line" && !spec.x.isEmpty && !spec.series.isEmpty {
            lineChart(chartPoints)
        } else {
            rawFallback
        }
    }

    private var meterChart: some View {
        VStack(alignment: .leading, spacing: 8) {
            ForEach(Array(spec.meters.enumerated()), id: \.offset) { _, row in
                meterRow(row)
            }
        }
    }

    private func meterRow(_ row: ChartSpec.MeterItem) -> some View {
        let unitSuffix = spec.unit.map { " \($0)" } ?? ""
        let label = "\(formatNum(row.value)) / \(formatNum(row.max))\(unitSuffix)"
        return VStack(alignment: .leading, spacing: 4) {
            HStack {
                Text(row.label)
                    .font(.caption)
                    .foregroundStyle(t.text2)
                Spacer()
                Text(label)
                    .font(.caption.monospacedDigit())
                    .foregroundStyle(row.over ? t.error : t.text3)
            }
            ProgressView(value: min(row.value, row.max), total: row.max)
                .tint(row.over ? t.error : t.chart1)
        }
    }

    private var chartPoints: [ChartPoint] {
        var result: [ChartPoint] = []
        var nextID = 0
        for s in spec.series {
            for (xLabel, val) in zip(spec.x, s.values) {
                guard let val else { continue }
                result.append(ChartPoint(id: nextID, x: xLabel, series: s.name, value: val))
                nextID += 1
            }
        }
        return result
    }

    private func barChart(_ points: [ChartPoint]) -> some View {
        Chart(points) { (point: ChartPoint) in
            BarMark(
                x: .value("X", point.x),
                y: .value(point.series, point.value)
            )
            .foregroundStyle(by: .value("Series", point.series))
        }
        .chartForegroundStyleScale(range: t.chartPalette)
        .frame(height: 180)
    }

    private func lineChart(_ points: [ChartPoint]) -> some View {
        Chart(points) { (point: ChartPoint) in
            LineMark(
                x: .value("X", point.x),
                y: .value(point.series, point.value)
            )
            .foregroundStyle(by: .value("Series", point.series))
            .interpolationMethod(.catmullRom)
        }
        .chartForegroundStyleScale(range: t.chartPalette)
        .frame(height: 180)
    }

    private var rawFallback: some View {
        Text(spec.rawJSON)
            .font(.caption.monospaced())
            .foregroundStyle(t.text3)
            .lineLimit(12)
    }

    private func formatNum(_ v: Double) -> String {
        v == v.rounded() ? String(format: "%.0f", v) : String(format: "%.1f", v)
    }
}
