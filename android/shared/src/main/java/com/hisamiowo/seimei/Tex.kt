package com.hisamiowo.seimei

import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.BaselineShift
import androidx.compose.ui.unit.em
import androidx.compose.ui.text.withStyle

// ---------- maths in replies: LaTeX as text with symbols, super- and subscripts, where the page has KaTeX ----------

private val SYMBOLS = mapOf(
    "alpha" to "\u03b1", "beta" to "\u03b2", "gamma" to "\u03b3", "delta" to "\u03b4", "epsilon" to "\u03f5", "varepsilon" to "\u03b5",
    "zeta" to "\u03b6", "eta" to "\u03b7", "theta" to "\u03b8", "vartheta" to "\u03d1", "iota" to "\u03b9", "kappa" to "\u03ba",
    "lambda" to "\u03bb", "mu" to "\u03bc", "nu" to "\u03bd", "xi" to "\u03be", "pi" to "\u03c0", "varpi" to "\u03d6", "rho" to "\u03c1",
    "varrho" to "\u03f1", "sigma" to "\u03c3", "varsigma" to "\u03c2", "tau" to "\u03c4", "upsilon" to "\u03c5", "phi" to "\u03d5",
    "varphi" to "\u03c6", "chi" to "\u03c7", "psi" to "\u03c8", "omega" to "\u03c9",
    "Gamma" to "\u0393", "Delta" to "\u0394", "Theta" to "\u0398", "Lambda" to "\u039b", "Xi" to "\u039e", "Pi" to "\u03a0",
    "Sigma" to "\u03a3", "Upsilon" to "\u03a5", "Phi" to "\u03a6", "Psi" to "\u03a8", "Omega" to "\u03a9",
    "sum" to "\u2211", "prod" to "\u220f", "int" to "\u222b", "iint" to "\u222c", "oint" to "\u222e", "partial" to "\u2202",
    "nabla" to "\u2207", "infty" to "\u221e", "pm" to "\u00b1", "mp" to "\u2213", "times" to "\u00d7", "div" to "\u00f7",
    "cdot" to "\u00b7", "ast" to "\u2217", "star" to "\u22c6", "circ" to "\u2218", "bullet" to "\u2022", "oplus" to "\u2295",
    "otimes" to "\u2297", "cup" to "\u222a", "cap" to "\u2229", "setminus" to "\u2216", "wedge" to "\u2227", "land" to "\u2227",
    "vee" to "\u2228", "lor" to "\u2228", "neg" to "\u00ac", "lnot" to "\u00ac", "forall" to "\u2200", "exists" to "\u2203",
    "nexists" to "\u2204", "emptyset" to "\u2205", "varnothing" to "\u2205", "in" to "\u2208", "notin" to "\u2209", "ni" to "\u220b",
    "subset" to "\u2282", "supset" to "\u2283", "subseteq" to "\u2286", "supseteq" to "\u2287", "le" to "\u2264", "leq" to "\u2264",
    "ge" to "\u2265", "geq" to "\u2265", "ne" to "\u2260", "neq" to "\u2260", "ll" to "\u226a", "gg" to "\u226b",
    "approx" to "\u2248", "sim" to "\u223c", "simeq" to "\u2243", "cong" to "\u2245", "equiv" to "\u2261", "propto" to "\u221d",
    "mid" to "|", "parallel" to "\u2225", "perp" to "\u22a5", "to" to "\u2192", "rightarrow" to "\u2192", "leftarrow" to "\u2190",
    "gets" to "\u2190", "leftrightarrow" to "\u2194", "Rightarrow" to "\u21d2", "Leftarrow" to "\u21d0", "Leftrightarrow" to "\u21d4",
    "implies" to "\u21d2", "iff" to "\u21d4", "mapsto" to "\u21a6", "uparrow" to "\u2191", "downarrow" to "\u2193",
    "ldots" to "\u2026", "dots" to "\u2026", "cdots" to "\u22ef", "vdots" to "\u22ee", "ddots" to "\u22f1", "prime" to "\u2032",
    "angle" to "\u2220", "triangle" to "\u25b3", "degree" to "\u00b0", "hbar" to "\u210f", "ell" to "\u2113", "Re" to "\u211c",
    "Im" to "\u2111", "aleph" to "\u2135", "langle" to "\u27e8", "rangle" to "\u27e9", "lceil" to "\u2308", "rceil" to "\u2309",
    "lfloor" to "\u230a", "rfloor" to "\u230b", "lvert" to "|", "rvert" to "|", "vert" to "|", "lVert" to "\u2016", "rVert" to "\u2016",
    "Vert" to "\u2016", "|" to "\u2016", "{" to "{", "}" to "}", "%" to "%", "$" to "$", "#" to "#", "&" to "&", "_" to "_",
    "backslash" to "\\", "checkmark" to "\u2713",
    // Spaces.
    "," to "\u2009", ":" to "\u2005", ";" to "\u2004", " " to " ", "quad" to "\u2003", "qquad" to "\u2003\u2003", "!" to "",
)
// Upright names: sin x, not italic sin.
private val NAMES = setOf(
    "sin", "cos", "tan", "cot", "sec", "csc", "arcsin", "arccos", "arctan", "sinh", "cosh", "tanh", "log", "ln", "lg", "exp",
    "max", "min", "sup", "inf", "lim", "limsup", "liminf", "det", "dim", "ker", "deg", "gcd", "arg", "Pr", "mod", "bmod",
)
private val ACCENTS = mapOf(
    "hat" to '\u0302', "widehat" to '\u0302', "bar" to '\u0304', "overline" to '\u0305', "vec" to '\u20d7', "tilde" to '\u0303',
    "widetilde" to '\u0303', "dot" to '\u0307', "ddot" to '\u0308', "underline" to '\u0332',
)
private val BLACKBOARD = mapOf('N' to "\u2115", 'Z' to "\u2124", 'Q' to "\u211a", 'R' to "\u211d", 'C' to "\u2102", 'P' to "\u2119")
// Spaced around, as KaTeX spaces relations.
private val RELATIONS = setOf("=", "<", ">", "\u2264", "\u2265", "\u2260", "\u2248", "\u2261", "\u223c", "\u2243", "\u2245", "\u221d",
    "\u2192", "\u2190", "\u2194", "\u21d2", "\u21d0", "\u21d4", "\u21a6", "\u2208", "\u2209", "\u2282", "\u2283", "\u2286", "\u2287",
    "\u226a", "\u226b")
// Commands that only size or pick a font for what follows: the text stays.
private val SKIP = setOf("left", "right", "big", "Big", "bigg", "Bigg", "bigl", "bigr", "Bigl", "Bigr", "displaystyle", "textstyle",
    "limits", "nolimits", "mathcal", "mathscr", "mathit", "boldsymbol", "mathsf", "mathtt", "scriptstyle", "middle")
private val MATRICES = mapOf("pmatrix" to ("(" to ")"), "bmatrix" to ("[" to "]"), "Bmatrix" to ("{" to "}"), "vmatrix" to ("|" to "|"),
    "Vmatrix" to ("\u2016" to "\u2016"), "matrix" to ("" to ""), "smallmatrix" to ("" to ""))

// Groups, scripts and fractions nest at most this deep; what is deeper stays as written, so no formula overflows the stack.
private const val MAX_NESTING = 20

private val SUP = SpanStyle(baselineShift = BaselineShift.Superscript, fontSize = 0.72.em)
private val SUB = SpanStyle(baselineShift = BaselineShift.Subscript, fontSize = 0.72.em)
private val ITALIC = SpanStyle(fontStyle = FontStyle.Italic)

/** [src] as text; [display] is a block of its own, where \\ breaks the line. Unknown commands stay as written. */
fun AnnotatedString.Builder.appendTex(src: String, display: Boolean = false) = TexWriter(this, display).write(src)

fun tex(src: String, display: Boolean = false): AnnotatedString = AnnotatedString.Builder().apply { appendTex(src, display) }.toAnnotatedString()

class TexWriter(private val out: AnnotatedString.Builder, private val display: Boolean) {
    private var upright = false
    // What was written last, for the spaces around a relation and after a name.
    private var last = ' '
    // Inside a super- or subscript, where relations go unspaced.
    private var script = 0
    private var depth = 0

    fun write(s: String) {
        if (depth >= MAX_NESTING) return put(s)
        depth++
        var i = 0
        while (i < s.length) i = atom(s, i)
        depth--
    }

    private fun put(t: String) {
        if (t.isEmpty()) return
        out.append(t)
        last = t.last()
    }

    private fun op(t: String) {
        val spaced = script == 0 && (t in RELATIONS || ((t == "+" || t == "\u2212" || t == "\u00b1" || t == "\u00d7" || t == "\u00b7") && operand()))
        if (!spaced) return put(t)
        if (last != ' ') put(" ")
        put(t)
        put(" ")
    }

    // An accent's combining mark counts as the letter under it.
    private fun operand() = last.isLetterOrDigit() || last in ")]}|\u2016\u27e9\u2032" ||
        Character.getType(last) == Character.NON_SPACING_MARK.toInt()

    // The argument at i: a {group}, a command, or one character; returns its source and where it ends.
    private fun arg(s: String, start: Int): Pair<String, Int> {
        var i = start
        while (i < s.length && s[i] == ' ') i++
        if (i >= s.length) return "" to i
        if (s[i] == '{') {
            var depth = 0
            for (j in i until s.length) {
                if (s[j] == '\\') continue
                if (s[j] == '{' && (j == 0 || s[j - 1] != '\\')) depth++
                if (s[j] == '}' && s[j - 1] != '\\' && --depth == 0) return s.substring(i + 1, j) to j + 1
            }
            return s.substring(i + 1) to s.length
        }
        if (s[i] == '\\' && i + 1 < s.length) {
            var j = i + 1
            if (s[j].isLetter()) {
                while (j < s.length && s[j].isLetter()) j++
            } else {
                j++
            }
            return s.substring(i, j) to j
        }
        return s.substring(i, i + 1) to i + 1
    }

    // One unit is a single character or command: x, 2, \pi. More needs parentheses in a/b.
    private fun single(a: String) = a.length == 1 || (a.startsWith("\\") && a.drop(1).all { it.isLetter() })

    private fun styled(style: SpanStyle, src: String) {
        script++
        out.withStyle(style) { write(src) }
        script--
    }

    private fun atom(s: String, i: Int): Int {
        val c = s[i]
        when {
            c == '\\' -> return command(s, i)
            c == '^' || c == '_' -> {
                val (a, end) = arg(s, i + 1)
                val prime = a.all { it == '\'' }
                styled(if (c == '^') SUP else SUB, if (prime) "\u2032".repeat(a.length) else a)
                return end
            }
            c == '{' || c == '}' -> {
                if (c == '{') {
                    val (a, end) = arg(s, i)
                    write(a)
                    return end
                }
                return i + 1
            }
            c == '\'' -> put("\u2032")
            c == '~' -> put(" ")
            c == '&' -> put(if (display) "  " else " ")
            c == '-' -> op("\u2212")
            c == ' ' || c == '\n' || c == '\t' -> {}
            c.isLetter() && !upright -> {
                var j = i
                while (j < s.length && s[j].isLetter() && s[j].code < 128) j++
                if (j == i) j = i + 1
                out.withStyle(ITALIC) { append(s.substring(i, j)) }
                last = s[j - 1]
                return j
            }
            else -> op(c.toString())
        }
        return i + 1
    }

    private fun command(s: String, i: Int): Int {
        val (cmd, end) = arg(s, i)
        val name = cmd.drop(1)
        when {
            name.isEmpty() -> return end
            name == "\\" -> {
                put(if (display) "\n" else "; ")
                last = ' '
            }
            name in NAMES -> {
                put(if (last.isLetterOrDigit()) "\u2009$name" else name)
                // sin x: a thin space before a letter that follows.
                val next = s.substring(end).trimStart().firstOrNull()
                if (next != null && (next.isLetterOrDigit() || next == '\\')) put("\u2009")
            }
            name in SYMBOLS -> op(SYMBOLS.getValue(name))
            name in SKIP -> {
                // \left. is an empty delimiter.
                if ((name == "left" || name == "right") && s.getOrNull(end) == '.') return end + 1
            }
            name == "frac" || name == "dfrac" || name == "tfrac" -> {
                val (a, e1) = arg(s, end)
                val (b, e2) = arg(s, e1)
                part(a)
                put("/")
                part(b)
                return e2
            }
            name == "sqrt" -> {
                var at = end
                if (s.getOrNull(at) == '[') {
                    val close = s.indexOf(']', at)
                    if (close != -1) {
                        styled(SUP, s.substring(at + 1, close))
                        at = close + 1
                    }
                }
                val (a, e) = arg(s, at)
                put("\u221a")
                part(a)
                return e
            }
            name in ACCENTS -> {
                val (a, e) = arg(s, end)
                write(a)
                if (a.isNotEmpty()) put(ACCENTS.getValue(name).toString())
                return e
            }
            name == "mathbb" -> {
                val (a, e) = arg(s, end)
                for (ch in a) put(BLACKBOARD[ch] ?: ch.toString())
                return e
            }
            name == "text" || name == "textrm" || name == "mbox" || name == "textit" || name == "textbf" -> {
                val (a, e) = arg(s, end)
                val style = when (name) {
                    "textit" -> ITALIC
                    "textbf" -> SpanStyle(fontWeight = FontWeight.Bold)
                    else -> SpanStyle()
                }
                out.withStyle(style) { append(a) }
                if (a.isNotEmpty()) last = a.last()
                return e
            }
            name == "mathrm" || name == "operatorname" || name == "mathbf" -> {
                val (a, e) = arg(s, end)
                val was = upright
                upright = true
                if (name == "mathbf") out.withStyle(SpanStyle(fontWeight = FontWeight.Bold)) { write(a) } else write(a)
                upright = was
                return e
            }
            name == "begin" -> return environment(s, end)
            name == "end" -> return arg(s, end).second
            else -> put(cmd)
        }
        return end
    }

    // a or (a + b), so the fraction a/b reads right.
    private fun part(a: String) {
        if (single(a)) return write(a)
        put("(")
        write(a)
        put(")")
    }

    private fun environment(s: String, start: Int): Int {
        val (env, after) = arg(s, start)
        // An array's column spec, {cc}, is not shown.
        val at = if (env == "array") arg(s, after).second else after
        val close = "\\end{$env}"
        val stop = s.indexOf(close, at).let { if (it == -1) s.length else it }
        val body = s.substring(at, stop).trim()
        val rows = body.split("\\\\").map { it.trim() }.filter { it.isNotEmpty() }
        val delims = MATRICES[env]
        if (delims != null) {
            // A matrix in one line: (1 0; 0 1).
            put(delims.first)
            rows.forEachIndexed { r, row ->
                if (r > 0) put("; ")
                row.split('&').forEachIndexed { k, cell ->
                    if (k > 0) put(" ")
                    write(cell.trim())
                }
            }
            put(delims.second)
        } else {
            if (env == "cases") put("{ ")
            rows.forEachIndexed { r, row ->
                if (r > 0) put(if (display) "\n" else "; ")
                last = ' '
                row.split('&').forEachIndexed { k, cell ->
                    if (k > 0) put(" ")
                    write(cell.trim())
                }
            }
        }
        return (stop + close.length).coerceAtMost(s.length)
    }
}
