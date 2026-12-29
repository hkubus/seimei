import Foundation

/// A calendar chart laid out as Monday-first week columns, matching web/chart.js's calendar().
/// Pure integer date math on YYYY-MM-DD strings in UTC, so it behaves the same on every platform.
public struct CalendarGrid: Equatable, Sendable {
    public struct CalendarCell: Equatable, Sendable {
        public let date: String
        public let value: Double
    }

    /// Week columns, each 7 cells Monday first. A nil cell is a day with no data.
    public let weeks: [[CalendarCell?]]
    /// Month label per week column, empty where no label fits.
    public let monthLabels: [String]
    /// Shading range; minValue is clamped at 0 so a day with nothing reads as empty.
    public let minValue: Double
    public let maxValue: Double

    /// Shading strength 0...1 for a value, matching web's (v - lo) / (hi - lo).
    public func strength(_ value: Double) -> Double {
        maxValue > minValue ? (value - minValue) / (maxValue - minValue) : 1
    }
}

public let calendarMonthNames = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"]

/// Days since 1970-01-01 for a YYYY-MM-DD string, or nil when malformed.
public func calendarDayNumber(_ date: String) -> Int? {
    let parts = date.split(separator: "-", omittingEmptySubsequences: false)
    guard parts.count == 3,
          let y = Int(parts[0]), let m = Int(parts[1]), let d = Int(parts[2]),
          (1...12).contains(m), (1...31).contains(d) else { return nil }
    let yy = m <= 2 ? y - 1 : y
    let era = (yy >= 0 ? yy : yy - 399) / 400
    let yoe = yy - era * 400
    let mp = (m + 9) % 12
    let doy = (153 * mp + 2) / 5 + d - 1
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy
    return era * 146097 + doe - 719468
}

/// The civil (year, month, day) for a day number, the inverse of calendarDayNumber.
public func calendarCivil(_ n: Int) -> (year: Int, month: Int, day: Int) {
    let z = n + 719468
    let era = (z >= 0 ? z : z - 146096) / 146097
    let doe = z - era * 146097
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365
    let y = yoe + era * 400
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100)
    let mp = (5 * doy + 2) / 153
    let d = doy - (153 * mp + 2) / 5 + 1
    let m = mp + (mp < 10 ? 3 : -9)
    return (m <= 2 ? y + 1 : y, m, d)
}

public func calendarDateString(_ n: Int) -> String {
    let c = calendarCivil(n)
    return String(format: "%04d-%02d-%02d", c.year, c.month, c.day)
}

/// Row 0...6, Monday first, for a day number. 1970-01-01 was a Thursday.
public func calendarWeekdayRow(_ n: Int) -> Int {
    let r = (n + 3) % 7
    return r < 0 ? r + 7 : r
}

/// Lays out calendar days as Monday-first week columns: the newest suffix of at most `maxDays`
/// days, sorted ascending, with a month label over each week a month starts in (spaced at least
/// two weeks apart, and always over the first week).
public func calendarGrid(days: [ChartSpec.CalendarDay], maxDays: Int = 371) -> CalendarGrid {
    let sorted = days.sorted { $0.date < $1.date }.suffix(maxDays)
    var byDate: [String: Double] = [:]
    for d in sorted { byDate[d.date] = d.value }
    let values = sorted.map(\.value)
    let lo = min(0, values.min() ?? 0)
    let hi = values.max() ?? 0

    guard let first = sorted.first, let last = sorted.last,
          let firstNum = calendarDayNumber(first.date),
          let lastNum = calendarDayNumber(last.date) else {
        return CalendarGrid(weeks: [], monthLabels: [], minValue: lo, maxValue: hi)
    }
    let start = firstNum - calendarWeekdayRow(firstNum)
    let weekCount = (lastNum - start) / 7 + 1
    var weeks: [[CalendarGrid.CalendarCell?]] = []
    var monthLabels: [String] = []
    var lastLabeled = -2
    for w in 0..<weekCount {
        var column: [CalendarGrid.CalendarCell?] = []
        var monthStart: Int?
        for row in 0..<7 {
            let n = start + w * 7 + row
            let date = calendarDateString(n)
            column.append(byDate[date].map { CalendarGrid.CalendarCell(date: date, value: $0) })
            if monthStart == nil, calendarCivil(n).day == 1 { monthStart = n }
        }
        var label = ""
        if let m = monthStart {
            label = calendarMonthNames[calendarCivil(m).month - 1]
        } else if w == 0 {
            label = calendarMonthNames[calendarCivil(start + 6).month - 1]
        }
        if !label.isEmpty && w - lastLabeled >= 2 {
            monthLabels.append(label)
            lastLabeled = w
        } else {
            monthLabels.append("")
        }
        weeks.append(column)
    }
    return CalendarGrid(weeks: weeks, monthLabels: monthLabels, minValue: lo, maxValue: hi)
}
