import SwiftUI

/// Color tokens matching seimei's themes (`web/themes/*.json`).
struct SeimeiTheme {
    let id: String
    let name: String
    let accent: Color
    let chart1: Color
    let chart2: Color
    let chart3: Color

    static let all: [SeimeiTheme] = [
        SeimeiTheme(
            id: "material-you", name: "Default",
            accent: Color(hex: 0x3987E5), chart1: Color(hex: 0x3987E5),
            chart2: Color(hex: 0xD95926), chart3: Color(hex: 0x199E70)),
        SeimeiTheme(
            id: "catppuccin", name: "Catppuccin",
            accent: Color(hex: 0x89B4FA), chart1: Color(hex: 0x3987E5),
            chart2: Color(hex: 0xD95926), chart3: Color(hex: 0x199E70)),
        SeimeiTheme(
            id: "gruvbox", name: "Gruvbox",
            accent: Color(hex: 0xD79921), chart1: Color(hex: 0x3987E5),
            chart2: Color(hex: 0xD95926), chart3: Color(hex: 0x199E70)),
        SeimeiTheme(
            id: "nord", name: "Nord",
            accent: Color(hex: 0x88C0D0), chart1: Color(hex: 0x3987E5),
            chart2: Color(hex: 0xD95926), chart3: Color(hex: 0x199E70)),
        SeimeiTheme(
            id: "rose-pine", name: "Rose Pine",
            accent: Color(hex: 0xEBBCBA), chart1: Color(hex: 0x3987E5),
            chart2: Color(hex: 0xD95926), chart3: Color(hex: 0x199E70)),
    ]

    static func named(_ id: String) -> SeimeiTheme {
        all.first { $0.id == id } ?? all[0]
    }
}

extension Color {
    init(hex: UInt32, alpha: Double = 1.0) {
        self.init(
            red: Double((hex >> 16) & 0xFF) / 255.0,
            green: Double((hex >> 8) & 0xFF) / 255.0,
            blue: Double(hex & 0xFF) / 255.0,
            opacity: alpha
        )
    }
}
