import XCTest
@testable import SeimeiKit

final class CalendarGridTests: XCTestCase {
    private func day(_ date: String, _ value: Double) -> ChartSpec.CalendarDay {
        ChartSpec.CalendarDay(date: date, value: value)
    }

    func testDayNumberRoundTrip() {
        // 1970-01-01 is day 0 and a Thursday (row 3, Monday first).
        XCTAssertEqual(calendarDayNumber("1970-01-01"), 0)
        XCTAssertEqual(calendarWeekdayRow(0), 3)
        XCTAssertEqual(calendarDateString(0), "1970-01-01")
        for date in ["2024-02-29", "2025-12-31", "2026-01-01", "2000-03-01", "1999-12-31"] {
            guard let n = calendarDayNumber(date) else { return XCTFail("bad date \(date)") }
            XCTAssertEqual(calendarDateString(n), date)
        }
        XCTAssertNil(calendarDayNumber("2024-13-01"))
        XCTAssertNil(calendarDayNumber("nope"))
    }

    func testMondayAlignment() {
        // 2026-01-01 is a Thursday; the grid starts on Monday 2025-12-29.
        let grid = calendarGrid(days: [day("2026-01-01", 1)])
        XCTAssertEqual(grid.weeks.count, 1)
        let week = grid.weeks[0]
        XCTAssertEqual(week.count, 7)
        XCTAssertNil(week[0])
        XCTAssertEqual(week[3]?.date, "2026-01-01")
        XCTAssertEqual(week[3]?.value, 1)
        XCTAssertNil(week[6])
        // Weekday rows: Monday first.
        XCTAssertEqual(calendarWeekdayRow(calendarDayNumber("2025-12-29")!), 0)
        XCTAssertEqual(calendarWeekdayRow(calendarDayNumber("2026-01-04")!), 6)
    }

    func testNewestSuffixAndAscending() {
        // 400 days input: only the newest 371 are kept, oldest dropped.
        var days: [ChartSpec.CalendarDay] = []
        var n = calendarDayNumber("2025-01-01")!
        for _ in 0..<400 {
            days.append(day(calendarDateString(n), 1))
            n += 1
        }
        let grid = calendarGrid(days: days)
        let first = grid.weeks.first?.compactMap { $0 }.first?.date
        let last = grid.weeks.last?.compactMap { $0 }.last?.date
        XCTAssertEqual(first, calendarDateString(calendarDayNumber("2025-01-01")! + 29))
        XCTAssertEqual(last, calendarDateString(calendarDayNumber("2025-01-01")! + 399))
        // Unsorted input still lands ascending in week order.
        let shuffled = calendarGrid(days: [day("2026-03-10", 2), day("2026-03-02", 1), day("2026-03-16", 3)])
        let dates = shuffled.weeks.flatMap { $0 }.compactMap { $0?.date }
        XCTAssertEqual(dates, dates.sorted())
    }

    func testMonthLabels() {
        // A month start inside a week labels that week; the first week always labels.
        let grid = calendarGrid(days: [day("2026-01-15", 1), day("2026-02-02", 1), day("2026-03-02", 1)])
        XCTAssertEqual(grid.monthLabels.count, grid.weeks.count)
        XCTAssertFalse(grid.monthLabels[0].isEmpty)
        XCTAssertTrue(grid.monthLabels.contains("Feb"))
        XCTAssertTrue(grid.monthLabels.contains("Mar"))
        // Labels stay at least two weeks apart.
        var lastLabeled = -2
        for (w, label) in grid.monthLabels.enumerated() where !label.isEmpty {
            XCTAssertTrue(w - lastLabeled >= 2)
            lastLabeled = w
        }
    }

    func testStrengthRange() {
        let grid = calendarGrid(days: [day("2026-01-05", 0), day("2026-01-06", 5), day("2026-01-07", 10)])
        XCTAssertEqual(grid.minValue, 0)
        XCTAssertEqual(grid.maxValue, 10)
        XCTAssertEqual(grid.strength(0), 0)
        XCTAssertEqual(grid.strength(5), 0.5)
        XCTAssertEqual(grid.strength(10), 1)
        // All-zero input: hi == lo, strength falls back to 1 like web.
        let zeros = calendarGrid(days: [day("2026-01-05", 0)])
        XCTAssertEqual(zeros.strength(0), 1)
        XCTAssertTrue(calendarGrid(days: []).weeks.isEmpty)
    }
}

final class ChartDescriptionTests: XCTestCase {
    func testBarDescription() {
        let spec = ChartSpec.parse("""
        {"kind": "bar", "title": "Runs", "unit": "ms", "x": ["a", "b"], "series": [{"name": "s1", "data": [1, 2]}]}
        """)!
        let text = chartAccessibilityDescription(spec)
        XCTAssertTrue(text.contains("Runs"))
        XCTAssertTrue(text.contains("Bar chart"))
        XCTAssertTrue(text.contains("Unit: ms"))
        XCTAssertTrue(text.contains("s1: a 1, b 2"))
    }

    func testMeterAndCalendarDescriptions() {
        let meter = ChartSpec.parse("""
        {"kind": "meter", "rows": [{"label": "disk", "value": 3, "max": 10}]}
        """)!
        XCTAssertTrue(chartAccessibilityDescription(meter).contains("disk: 3 of 10"))

        let calendar = ChartSpec.parse("""
        {"kind": "calendar", "days": [{"date": "2026-01-01", "value": 2}, {"date": "2026-01-02", "value": 0}]}
        """)!
        let text = chartAccessibilityDescription(calendar)
        XCTAssertTrue(text.contains("Calendar"))
        XCTAssertTrue(text.contains("2026-01-01: 2"))
    }

    func testUntitledChartKeepsUnit() {
        let spec = ChartSpec.parse("""
        {"kind": "line", "unit": "s", "x": ["t"], "series": [{"name": "s", "data": [4]}]}
        """)!
        XCTAssertTrue(chartAccessibilityDescription(spec).contains("Unit: s"))
    }
}
