import Charts
import SeimeiKit
import SwiftUI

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

        case .table(let headers, let rows):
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

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            if let title = spec.title, !title.isEmpty {
                Text(title)
                    .font(.system(size: 14, weight: .semibold))
                    .foregroundStyle(t.text)
            }
            if spec.kind == "meter" && !spec.meters.isEmpty {
                VStack(alignment: .leading, spacing: 8) {
                    ForEach(Array(spec.meters.enumerated()), id: \.offset) { _, row in
                        VStack(alignment: .leading, spacing: 4) {
                            HStack {
                                Text(row.label).font(.caption).foregroundStyle(t.text2)
                                Spacer()
                                Text("\(formatNum(row.value)) / \(formatNum(row.max))\(spec.unit.map { " \($0)" } ?? "")")
                                    .font(.caption.monospacedDigit())
                                    .foregroundStyle(row.over ? t.error : t.text3)
                            }
                            ProgressView(value: min(row.value, row.max), total: row.max)
                                .tint(row.over ? t.error : t.chart1)
                        }
                    }
                }
            } else if (spec.kind == "line" || spec.kind == "bar") && !spec.x.isEmpty && !spec.series.isEmpty {
                Chart {
                    ForEach(Array(spec.series.enumerated()), id: \.offset) { _, s in
                        ForEach(Array(zip(spec.x, s.values).enumerated()), id: \.offset) { _, pair in
                            if let val = pair.1 {
                                if spec.kind == "bar" {
                                    BarMark(x: .value("X", pair.0), y: .value(s.name, val))
                                        .foregroundStyle(by: .value("Series", s.name))
                                } else {
                                    LineMark(x: .value("X", pair.0), y: .value(s.name, val))
                                        .foregroundStyle(by: .value("Series", s.name))
                                        .interpolationMethod(.catmullRom)
                                }
                            }
                        }
                    }
                }
                .chartForegroundStyleScale(range: t.chartPalette)
                .frame(height: 180)
            } else {
                Text(spec.rawJSON)
                    .font(.caption.monospaced())
                    .foregroundStyle(t.text3)
                    .lineLimit(12)
            }
        }
        .padding(14)
        .background(t.container, in: RoundedRectangle(cornerRadius: 16))
    }

    private func formatNum(_ v: Double) -> String {
        v == v.rounded() ? String(format: "%.0f", v) : String(format: "%.1f", v)
    }
}
