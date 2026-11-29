import SwiftUI

/// Exact port of Android's `Tokens.kt` and `web/themes/*.json` so iOS matches Android pixel-for-pixel in color.
struct Tokens {
    let surface: Color
    let surfaceLow: Color
    let surfaceLowest: Color
    let container: Color
    let containerHigh: Color
    let containerHighest: Color
    let primary: Color
    let onPrimary: Color
    let primaryContainer: Color
    let onPrimaryContainer: Color
    let tonal: Color
    let onTonal: Color
    let ok: Color
    let warn: Color
    let error: Color
    let text: Color
    let text2: Color
    let text3: Color
    let outline: Color
    let warnContainer: Color
    let onWarnContainer: Color
    let okContainer: Color
    let onOkContainer: Color
    let errorContainer: Color
    let onErrorContainer: Color
    let onWarn: Color
    let chart1: Color
    let chart2: Color
    let chart3: Color

    var chartPalette: [Color] { [chart1, chart2, chart3] }
}

struct SeimeiTheme: Identifiable {
    let id: String
    let name: String
    let dark: Tokens
    let light: Tokens

    func tokens(for scheme: ColorScheme) -> Tokens {
        scheme == .dark ? dark : light
    }

    static let all: [SeimeiTheme] = [catppuccin, rosePine, gruvbox, nord]

    static func named(_ id: String) -> SeimeiTheme {
        all.first { $0.id == id } ?? catppuccin
    }

    static let catppuccin = SeimeiTheme(
        id: "catppuccin", name: "Catppuccin",
        dark: Tokens(
            surface: Color(hex: 0x1E1E2E), surfaceLow: Color(hex: 0x181825), surfaceLowest: Color(hex: 0x11111B),
            container: Color(hex: 0x26263A), containerHigh: Color(hex: 0x313244), containerHighest: Color(hex: 0x3A3B50),
            primary: Color(hex: 0xCBA6F7), onPrimary: Color(hex: 0x2D1B47),
            primaryContainer: Color(hex: 0x3D3552), onPrimaryContainer: Color(hex: 0xECDCFF),
            tonal: Color(hex: 0x35384D), onTonal: Color(hex: 0xDFE3FF),
            ok: Color(hex: 0xA6E3A1), warn: Color(hex: 0xFAB387), error: Color(hex: 0xF38BA8),
            text: Color(hex: 0xCDD6F4), text2: Color(hex: 0xBAC2DE), text3: Color(hex: 0xA6ADC8),
            outline: Color(hex: 0x6C7086),
            warnContainer: Color(hex: 0x45393E), onWarnContainer: Color(hex: 0xFFDCC4),
            okContainer: Color(hex: 0x364142), onOkContainer: Color(hex: 0xC8F3C3),
            errorContainer: Color(hex: 0x45293A), onErrorContainer: Color(hex: 0xFFD0DC),
            onWarn: Color(hex: 0x3B2313),
            chart1: Color(hex: 0x3987E5), chart2: Color(hex: 0xD95926), chart3: Color(hex: 0x199E70)
        ),
        light: Tokens(
            surface: Color(hex: 0xEFF1F5), surfaceLow: Color(hex: 0xE4E7EE), surfaceLowest: Color(hex: 0xDCE0E8),
            container: Color(hex: 0xF7F8FB), containerHigh: Color(hex: 0xEEF0F6), containerHighest: Color(hex: 0xDCE0E8),
            primary: Color(hex: 0x8839EF), onPrimary: Color(hex: 0xFFFFFF),
            primaryContainer: Color(hex: 0xDFD4F4), onPrimaryContainer: Color(hex: 0x4B1F83),
            tonal: Color(hex: 0xD6DBF1), onTonal: Color(hex: 0x525B91),
            ok: Color(hex: 0x3B9427), warn: Color(hex: 0xB54205), error: Color(hex: 0xBE0D33),
            text: Color(hex: 0x4C4F69), text2: Color(hex: 0x54576D), text3: Color(hex: 0x626579),
            outline: Color(hex: 0x848896),
            warnContainer: Color(hex: 0xF1DDD4), onWarnContainer: Color(hex: 0x7F3206),
            okContainer: Color(hex: 0xD6E6D9), onOkContainer: Color(hex: 0x205016),
            errorContainer: Color(hex: 0xEBD1DB), onErrorContainer: Color(hex: 0x69081C),
            onWarn: Color(hex: 0xFFFFFF),
            chart1: Color(hex: 0x2A78D6), chart2: Color(hex: 0xC85A22), chart3: Color(hex: 0x138A60)
        )
    )

    static let rosePine = SeimeiTheme(
        id: "rose-pine", name: "Ros\u{00E9} Pine",
        dark: Tokens(
            surface: Color(hex: 0x191724), surfaceLow: Color(hex: 0x16141F), surfaceLowest: Color(hex: 0x121019),
            container: Color(hex: 0x1F1D2E), containerHigh: Color(hex: 0x26233A), containerHighest: Color(hex: 0x2F2C45),
            primary: Color(hex: 0xC4A7E7), onPrimary: Color(hex: 0x322B3E),
            primaryContainer: Color(hex: 0x342E43), onPrimaryContainer: Color(hex: 0xE9DEF6),
            tonal: Color(hex: 0x322C42), onTonal: Color(hex: 0xF7E4E3),
            ok: Color(hex: 0x9CCFD8), warn: Color(hex: 0xF6C177), error: Color(hex: 0xEB6F92),
            text: Color(hex: 0xE0DEF4), text2: Color(hex: 0xC5C2DC), text3: Color(hex: 0x908CAA),
            outline: Color(hex: 0x6E6A86),
            warnContainer: Color(hex: 0x413633), onWarnContainer: Color(hex: 0xFBE2C0),
            okContainer: Color(hex: 0x313844), onOkContainer: Color(hex: 0xD1E9ED),
            errorContainer: Color(hex: 0x3F2738), onErrorContainer: Color(hex: 0xF6BDCD),
            onWarn: Color(hex: 0x362A1A),
            chart1: Color(hex: 0x3987E5), chart2: Color(hex: 0xD95926), chart3: Color(hex: 0x199E70)
        ),
        light: Tokens(
            surface: Color(hex: 0xFAF4ED), surfaceLow: Color(hex: 0xF4EDE8), surfaceLowest: Color(hex: 0xEFE6DF),
            container: Color(hex: 0xFFFAF3), containerHigh: Color(hex: 0xFAF3EB), containerHighest: Color(hex: 0xE8DFD8),
            primary: Color(hex: 0x7F6C96), onPrimary: Color(hex: 0xFFFFFF),
            primaryContainer: Color(hex: 0xE9E0E2), onPrimaryContainer: Color(hex: 0x4F435D),
            tonal: Color(hex: 0xF9E9E3), onTonal: Color(hex: 0x7F5F76),
            ok: Color(hex: 0x286983), warn: Color(hex: 0x8F5B1A), error: Color(hex: 0xA34B64),
            text: Color(hex: 0x575279), text2: Color(hex: 0x635D7F), text3: Color(hex: 0x6B6882),
            outline: Color(hex: 0x8C8798),
            warnContainer: Color(hex: 0xF8E8D3), onWarnContainer: Color(hex: 0x754E1A),
            okContainer: Color(hex: 0xDDE1DE), onOkContainer: Color(hex: 0x143442),
            errorContainer: Color(hex: 0xF0E0DD), onErrorContainer: Color(hex: 0x5A323D),
            onWarn: Color(hex: 0xFFFFFF),
            chart1: Color(hex: 0x2A78D6), chart2: Color(hex: 0xC85A22), chart3: Color(hex: 0x138A60)
        )
    )

    static let gruvbox = SeimeiTheme(
        id: "gruvbox", name: "Gruvbox",
        dark: Tokens(
            surface: Color(hex: 0x282828), surfaceLow: Color(hex: 0x1D2021), surfaceLowest: Color(hex: 0x141617),
            container: Color(hex: 0x32302F), containerHigh: Color(hex: 0x3C3836), containerHighest: Color(hex: 0x504945),
            primary: Color(hex: 0xFABD2F), onPrimary: Color(hex: 0x3D341B),
            primaryContainer: Color(hex: 0x4A4029), onPrimaryContainer: Color(hex: 0xFDE6B0),
            tonal: Color(hex: 0x403F3C), onTonal: Color(hex: 0xCDDBD6),
            ok: Color(hex: 0xB8BB26), warn: Color(hex: 0xFE8019), error: Color(hex: 0xFB4934),
            text: Color(hex: 0xEBDBB2), text2: Color(hex: 0xD5C4A1), text3: Color(hex: 0xBDAE93),
            outline: Color(hex: 0x7C6F64),
            warnContainer: Color(hex: 0x4F3825), onWarnContainer: Color(hex: 0xFFC595),
            okContainer: Color(hex: 0x424228), onOkContainer: Color(hex: 0xDEE09B),
            errorContainer: Color(hex: 0x4E2E2A), onErrorContainer: Color(hex: 0xFDABA2),
            onWarn: Color(hex: 0x381C06),
            chart1: Color(hex: 0x3987E5), chart2: Color(hex: 0xD95926), chart3: Color(hex: 0x199E70)
        ),
        light: Tokens(
            surface: Color(hex: 0xFBF1C7), surfaceLow: Color(hex: 0xF2E5BC), surfaceLowest: Color(hex: 0xEBDBB2),
            container: Color(hex: 0xF9F5D7), containerHigh: Color(hex: 0xF5ECCB), containerHighest: Color(hex: 0xEBDBB2),
            primary: Color(hex: 0xA06811), onPrimary: Color(hex: 0xFFFFFF),
            primaryContainer: Color(hex: 0xF0DDAA), onPrimaryContainer: Color(hex: 0x64410B),
            tonal: Color(hex: 0xD7E1CA), onTonal: Color(hex: 0x29484D),
            ok: Color(hex: 0x79740E), warn: Color(hex: 0xAF3A03), error: Color(hex: 0x9D0006),
            text: Color(hex: 0x3C3836), text2: Color(hex: 0x504945), text3: Color(hex: 0x665C54),
            outline: Color(hex: 0x958775),
            warnContainer: Color(hex: 0xF0D7AC), onWarnContainer: Color(hex: 0x581D02),
            okContainer: Color(hex: 0xE9E0AD), onOkContainer: Color(hex: 0x3C3A07),
            errorContainer: Color(hex: 0xEECFBC), onErrorContainer: Color(hex: 0x4E0003),
            onWarn: Color(hex: 0xFFFFFF),
            chart1: Color(hex: 0x2A78D6), chart2: Color(hex: 0xC85A22), chart3: Color(hex: 0x138A60)
        )
    )

    static let nord = SeimeiTheme(
        id: "nord", name: "Nord",
        dark: Tokens(
            surface: Color(hex: 0x2E3440), surfaceLow: Color(hex: 0x292E39), surfaceLowest: Color(hex: 0x242933),
            container: Color(hex: 0x3B4252), containerHigh: Color(hex: 0x434C5E), containerHighest: Color(hex: 0x4C566A),
            primary: Color(hex: 0x88C0D0), onPrimary: Color(hex: 0x36444F),
            primaryContainer: Color(hex: 0x3C4A57), onPrimaryContainer: Color(hex: 0xD2E7ED),
            tonal: Color(hex: 0x475164), onTonal: Color(hex: 0xCDD9E6),
            ok: Color(hex: 0xA3BE8C), warn: Color(hex: 0xD08770), error: Color(hex: 0xBF616A),
            text: Color(hex: 0xECEFF4), text2: Color(hex: 0xE5E9F0), text3: Color(hex: 0xD8DEE9),
            outline: Color(hex: 0x737F96),
            warnContainer: Color(hex: 0x4B4349), onWarnContainer: Color(hex: 0xE9C8BD),
            okContainer: Color(hex: 0x434D4E), onOkContainer: Color(hex: 0xD5E1CA),
            errorContainer: Color(hex: 0x483C48), onErrorContainer: Color(hex: 0xE2B6BA),
            onWarn: Color(hex: 0x2E1E19),
            chart1: Color(hex: 0x3987E5), chart2: Color(hex: 0xD95926), chart3: Color(hex: 0x199E70)
        ),
        light: Tokens(
            surface: Color(hex: 0xECEFF4), surfaceLow: Color(hex: 0xE1E6EE), surfaceLowest: Color(hex: 0xD8DEE9),
            container: Color(hex: 0xF5F7FA), containerHigh: Color(hex: 0xEBEEF4), containerHighest: Color(hex: 0xD8DEE9),
            primary: Color(hex: 0x56779E), onPrimary: Color(hex: 0xFFFFFF),
            primaryContainer: Color(hex: 0xD5DDE8), onPrimaryContainer: Color(hex: 0x34475F),
            tonal: Color(hex: 0xE5EDEF), onTonal: Color(hex: 0x50646B),
            ok: Color(hex: 0x5E8A4A), warn: Color(hex: 0x9A4E2C), error: Color(hex: 0xA8414B),
            text: Color(hex: 0x2E3440), text2: Color(hex: 0x3B4252), text3: Color(hex: 0x4C566A),
            outline: Color(hex: 0x7E8696),
            warnContainer: Color(hex: 0xE4DBDB), onWarnContainer: Color(hex: 0x5A3220),
            okContainer: Color(hex: 0xD8E1DC), onOkContainer: Color(hex: 0x2F4525),
            errorContainer: Color(hex: 0xE6DBE1), onErrorContainer: Color(hex: 0x603035),
            onWarn: Color(hex: 0xFFFFFF),
            chart1: Color(hex: 0x2A78D6), chart2: Color(hex: 0xC85A22), chart3: Color(hex: 0x138A60)
        )
    )
}

private struct TokensKey: EnvironmentKey {
    static let defaultValue = SeimeiTheme.catppuccin.dark
}

extension EnvironmentValues {
    var tokens: Tokens {
        get { self[TokensKey.self] }
        set { self[TokensKey.self] = newValue }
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
