import Charts
import SeimeiKit
import SwiftUI

/// Renders seimei's reply Markdown natively in SwiftUI, including code blocks, tables, math, and Swift Charts.
struct MarkdownView: View {
    let text: String
    var live = false
    let theme: SeimeiTheme

    var body: some View {
        let blocks = MarkdownParser.parse(text, live: live)
        VStack(alignment: .leading, spacing: 8) {
            ForEach(Array(blocks.enumerated()), id: \.offset) { _, block in
                blockView(block)
            }
        }
    }

    @ViewBuilder
    private func blockView(_ block: MarkdownBlock) -> some View {
        switch block {
        case .heading(let level, let text):
            inlineText(text)
                .font(headingFont(level))
                .fontWeight(.semibold)
                .padding(.top, 4)

        case .paragraph(let text):
            inlineText(text)
                .textSelection(.enabled)

        case .code(let lang, let code):
            VStack(alignment: .leading, spacing: 4) {
                HStack {
                    if !lang.isEmpty {
                        Text(lang)
                            .font(.caption2.monospaced())
                            .foregroundStyle(.secondary)
                    }
                    Spacer()
                    Button {
                        UIPasteboard.general.string = code
                    } label: {
                        Label("Copy", systemImage: "doc.on.doc")
                            .labelStyle(.iconOnly)
                            .font(.caption)
                    }
                    .buttonStyle(.plain)
                    .foregroundStyle(.secondary)
                }
                ScrollView(.horizontal, showsIndicators: false) {
                    Text(code)
                        .font(.system(.footnote, design: .monospaced))
                        .textSelection(.enabled)
                }
            }
            .padding(10)
            .background(Color(.secondarySystemBackground))
            .clipShape(RoundedRectangle(cornerRadius: 10))

        case .math(let expr):
            ScrollView(.horizontal, showsIndicators: false) {
                Text(expr)
                    .font(.system(.body, design: .serif))
                    .italic()
                    .textSelection(.enabled)
                    .padding(.vertical, 6)
                    .padding(.horizontal, 10)
            }
            .frame(maxWidth: .infinity, alignment: .center)
            .background(Color(.secondarySystemBackground).opacity(0.6))
            .clipShape(RoundedRectangle(cornerRadius: 8))

        case .quote(let text):
            HStack(spacing: 10) {
                RoundedRectangle(cornerRadius: 2)
                    .fill(theme.accent.opacity(0.6))
                    .frame(width: 3)
                inlineText(text)
                    .foregroundStyle(.secondary)
            }
            .padding(.vertical, 2)

        case .list(let ordered, let items):
            VStack(alignment: .leading, spacing: 4) {
                ForEach(Array(items.enumerated()), id: \.offset) { idx, item in
                    HStack(alignment: .top, spacing: 6) {
                        Text(ordered ? "\(idx + 1)." : "\u{2022}")
                            .foregroundStyle(.secondary)
                            .frame(minWidth: 16, alignment: .trailing)
                        inlineText(item)
                    }
                }
            }

        case .table(let headers, let rows):
            ScrollView(.horizontal, showsIndicators: false) {
                Grid(alignment: .leading, horizontalSpacing: 14, verticalSpacing: 6) {
                    GridRow {
                        ForEach(Array(headers.enumerated()), id: \.offset) { _, h in
                            inlineText(h).font(.footnote.weight(.semibold))
                        }
                    }
                    Divider()
                    ForEach(Array(rows.enumerated()), id: \.offset) { _, row in
                        GridRow {
                            ForEach(Array(row.enumerated()), id: \.offset) { _, cell in
                                inlineText(cell).font(.footnote)
                            }
                        }
                    }
                }
                .padding(10)
            }
            .background(Color(.secondarySystemBackground))
            .clipShape(RoundedRectangle(cornerRadius: 10))

        case .rule:
            Divider().padding(.vertical, 4)

        case .pendingChart:
            HStack(spacing: 8) {
                ProgressView()
                Text("Drawing chart...")
                    .font(.footnote)
                    .foregroundStyle(.secondary)
            }
            .frame(maxWidth: .infinity, minHeight: 80)
            .background(Color(.secondarySystemBackground))
            .clipShape(RoundedRectangle(cornerRadius: 12))

        case .chart(let spec):
            NativeChartView(spec: spec, theme: theme)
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
        case 1: return .title2
        case 2: return .title3
        case 3: return .headline
        default: return .subheadline
        }
    }
}

/// Renders parsed `ChartSpec` blocks natively with Swift Charts.
struct NativeChartView: View {
    let spec: ChartSpec
    let theme: SeimeiTheme

    private var palette: [Color] { [theme.chart1, theme.chart2, theme.chart3] }

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            if let title = spec.title, !title.isEmpty {
                Text(title)
                    .font(.subheadline.weight(.semibold))
            }
            if spec.kind == "meter" && !spec.meters.isEmpty {
                VStack(alignment: .leading, spacing: 8) {
                    ForEach(Array(spec.meters.enumerated()), id: \.offset) { _, row in
                        VStack(alignment: .leading, spacing: 3) {
                            HStack {
                                Text(row.label).font(.caption)
                                Spacer()
                                Text("\(formatNum(row.value)) / \(formatNum(row.max))\(spec.unit.map { " \($0)" } ?? "")")
                                    .font(.caption.monospacedDigit())
                                    .foregroundStyle(row.over ? .red : .secondary)
                            }
                            ProgressView(value: min(row.value, row.max), total: row.max)
                                .tint(row.over ? .red : theme.chart1)
                        }
                    }
                }
            } else if (spec.kind == "line" || spec.kind == "bar") && !spec.x.isEmpty && !spec.series.isEmpty {
                Chart {
                    ForEach(Array(spec.series.enumerated()), id: \.offset) { sIdx, s in
                        ForEach(Array(zip(spec.x, s.values).enumerated()), id: \.offset) { _, pair in
                            if let val = pair.1 {
                                if spec.kind == "bar" {
                                    BarMark(
                                        x: .value("X", pair.0),
                                        y: .value(s.name, val)
                                    )
                                    .foregroundStyle(by: .value("Series", s.name))
                                } else {
                                    LineMark(
                                        x: .value("X", pair.0),
                                        y: .value(s.name, val)
                                    )
                                    .foregroundStyle(by: .value("Series", s.name))
                                    .interpolationMethod(.catmullRom)
                                }
                            }
                        }
                    }
                }
                .chartForegroundStyleScale(range: palette)
                .frame(height: 180)
            } else {
                Text(spec.rawJSON)
                    .font(.caption.monospaced())
                    .foregroundStyle(.secondary)
                    .lineLimit(12)
            }
        }
        .padding(12)
        .background(Color(.secondarySystemBackground))
        .clipShape(RoundedRectangle(cornerRadius: 12))
    }

    private func formatNum(_ v: Double) -> String {
        v == v.rounded() ? String(format: "%.0f", v) : String(format: "%.1f", v)
    }
}
