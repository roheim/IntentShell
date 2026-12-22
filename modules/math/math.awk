# math.awk: the engine of the ish `math` module (modules/math/module.ish).
#
# POSIX awk only (works with gawk, mawk, BSD/macOS awk). Invoked as
#   awk -v VARS=FILE -v PREC=12 -v ANGLE=rad -f math.awk -- SUBCOMMAND ARGS...
# Everything prints to stdout; errors go to stderr as "math: ..." with status 1.

# ------------------------------------------------------------------ basics --

function die(m) {
    if (TRY) { FAILED = 1; return 0 }
    print "math: " m > "/dev/stderr"
    exit 1
}

function abs(x) { return x < 0 ? -x : x }
function floor(x) { return (x == int(x)) ? x : (x < 0 ? int(x) - 1 : int(x)) }
function ceil(x) { return (x == int(x)) ? x : (x < 0 ? int(x) : int(x) + 1) }
function isnum(s) { return s ~ /^[-+]?([0-9]+\.?[0-9]*|\.[0-9]+)([eE][-+]?[0-9]+)?$/ }
function isint(s) { return s ~ /^[-+]?[0-9]+$/ }

function fmt(x,   p, s) {
    if (x != x) return "nan"
    if (x > 1.7e308) return "inf"
    if (x < -1.7e308) return "-inf"
    if (x == int(x) && x < 9007199254740992 && x > -9007199254740992) return sprintf("%d", x)
    p = PREC + 0
    s = sprintf("%." p "g", x)
    return s
}

function fixed(x, d) { return sprintf("%." d "f", x) }
function money(x,   s, neg, i, r, ip, fp) {
    neg = x < 0; if (neg) x = -x
    s = sprintf("%.2f", x)
    ip = substr(s, 1, length(s) - 3); fp = substr(s, length(s) - 2)
    r = ""
    while (length(ip) > 3) { r = "," substr(ip, length(ip) - 2) r; ip = substr(ip, 1, length(ip) - 3) }
    return (neg ? "-" : "") ip r fp
}

function pad(s, w) { while (length(s) < w) s = " " s; return s }
function padr(s, w) { while (length(s) < w) s = s " "; return s }
function rep(c, n,   s) { s = ""; while (n-- > 0) s = s c; return s }
function trim(s) { sub(/^[ \t]+/, "", s); sub(/[ \t]+$/, "", s); return s }
function join(from, to, sep,   i, s) {
    s = ""
    for (i = from; i <= to; i++) s = s (i > from ? sep : "") A[i]
    return s
}

# ------------------------------------------------------- expression engine --

function perr(m) {
    die("error: " m " in '" S "'")
    P = length(S) + 2
}
function skipws() { while (substr(S, P, 1) == " " || substr(S, P, 1) == "\t") P++ }
function peek() { skipws(); return substr(S, P, 1) }

function evaluate(str,   v, sS, sP) {
    sS = S; sP = P
    S = str; P = 1
    v = p_expr()
    skipws()
    if (P <= length(S)) perr("unexpected '" substr(S, P, 1) "'")
    S = sS; P = sP
    return v
}

function p_expr(   v, c) {
    v = p_term()
    while (1) {
        c = peek()
        if (c == "+") { P++; v += p_term() }
        else if (c == "-") { P++; v -= p_term() }
        else break
    }
    return v
}

function p_term(   v, c, r) {
    v = p_unary()
    while (1) {
        c = peek()
        if (c == "*") { P++; v *= p_unary() }
        else if (c == "/") {
            P++; r = p_unary()
            if (r == 0) { perr("division by zero"); return 0 }
            v /= r
        }
        else if (c == "%") {
            P++; r = p_unary()
            if (r == 0) { perr("modulo by zero"); return 0 }
            v = v % r
        }
        else if (c ~ /[A-Za-z_(]/) { v *= p_unary() }      # implicit product: 2pi, 3(4+1)
        else break
    }
    return v
}

function p_unary(   c) {
    c = peek()
    if (c == "-") { P++; return -p_unary() }
    if (c == "+") { P++; return p_unary() }
    return p_pow()
}

function p_pow(   b, e, c) {
    b = p_post()
    c = peek()
    if (c == "^" || (c == "*" && substr(S, P + 1, 1) == "*")) {
        P += (c == "^") ? 1 : 2
        e = p_unary()
        return dopow(b, e)
    }
    return b
}

function dopow(b, e) {
    if (b == 0 && e < 0) { perr("division by zero"); return 0 }
    if (b < 0 && e != int(e)) { perr("negative number to a fractional power"); return 0 }
    return b ^ e
}

function p_post(   v) {
    v = p_atom()
    while (peek() == "!" && substr(S, P + 1, 1) != "=") { P++; v = factorial(v) }
    return v
}

function p_atom(   c, rest, tok, v, name, n, args, a) {
    c = peek()
    if (c == "(") {
        P++
        v = p_expr()
        if (peek() != ")") { perr("missing )"); return 0 }
        P++
        return v
    }
    rest = substr(S, P)
    if (match(rest, /^0[xX][0-9a-fA-F]+/)) { tok = substr(rest, 3, RLENGTH - 2); P += RLENGTH; return frombase(tok, 16) }
    if (match(rest, /^0[bB][01]+/)) { tok = substr(rest, 3, RLENGTH - 2); P += RLENGTH; return frombase(tok, 2) }
    if (match(rest, /^0[oO][0-7]+/)) { tok = substr(rest, 3, RLENGTH - 2); P += RLENGTH; return frombase(tok, 8) }
    if (match(rest, /^([0-9]+\.?[0-9]*|\.[0-9]+)([eE][-+]?[0-9]+)?/)) {
        tok = substr(rest, 1, RLENGTH); P += RLENGTH
        return tok + 0
    }
    if (match(rest, /^[A-Za-z_][A-Za-z_0-9]*/)) {
        name = substr(rest, 1, RLENGTH); P += RLENGTH
        if (peek() == "(") {
            P++
            n = 0
            split("", args)
            if (peek() == ")") P++
            else {
                while (1) {
                    args[++n] = p_expr()
                    c = peek()
                    if (c == ",") { P++; continue }
                    if (c == ")") { P++; break }
                    perr("expected , or ) in call to " name); return 0
                }
            }
            return callf(tolower(name), args, n)
        }
        return getvar(name)
    }
    if (c == "") perr("unexpected end of expression")
    else perr("unexpected '" c "'")
    return 0
}

function getvar(name,   l) {
    loadvars()
    if (name in V) return V[name]
    l = tolower(name)
    if (l in V) return V[l]
    if (l == "pi") return PI
    if (l == "e") return E
    if (l == "tau") return 2 * PI
    if (l == "phi") return (1 + sqrt(5)) / 2
    if (l == "inf") return 1e308 * 10
    perr("unknown name '" name "'")
    return 0
}

function toang(x) { return (ANGLE == "deg") ? x * PI / 180 : x }
function fromang(x) { return (ANGLE == "deg") ? x * 180 / PI : x }

function ar(f, n, lo, hi) {
    if (n < lo || n > hi) perr(f "() takes " (lo == hi ? lo : lo "-" hi) " argument(s), got " n)
}

function factorial(x,   i, r) {
    if (x < 0 || x != int(x)) { perr("factorial needs a whole number >= 0"); return 0 }
    if (x > 170) { perr("factorial too large (use: math big fact N)"); return 0 }
    r = 1
    for (i = 2; i <= x; i++) r *= i
    return r
}

function gcd2(a, b,   t) {
    a = abs(a); b = abs(b)
    while (b != 0) { t = a % b; a = b; b = t }
    return a
}

function callf(f, a, n,   x, y, i, r, s, c) {
    x = a[1]; y = a[2]
    if (f == "sqrt") { ar(f, n, 1, 1); if (x < 0) { perr("sqrt of a negative number"); return 0 } return sqrt(x) }
    if (f == "cbrt") { ar(f, n, 1, 1); return x < 0 ? -((-x) ^ (1 / 3)) : x ^ (1 / 3) }
    if (f == "root") {
        ar(f, n, 2, 2)
        if (y == 0) { perr("root index is zero"); return 0 }
        if (x < 0) { if (y == int(y) && y % 2 != 0) return -((-x) ^ (1 / y)); perr("even root of a negative number"); return 0 }
        return x ^ (1 / y)
    }
    if (f == "abs") { ar(f, n, 1, 1); return abs(x) }
    if (f == "sign") { ar(f, n, 1, 1); return x > 0 ? 1 : (x < 0 ? -1 : 0) }
    if (f == "floor") { ar(f, n, 1, 1); return floor(x) }
    if (f == "ceil" || f == "ceiling") { ar(f, n, 1, 1); return ceil(x) }
    if (f == "trunc" || f == "int") { ar(f, n, 1, 1); return int(x) }
    if (f == "frac") { ar(f, n, 1, 1); return x - int(x) }
    if (f == "round") { ar(f, n, 1, 2); return rnd(x, n > 1 ? y : 0, "half-up") }
    if (f == "exp") { ar(f, n, 1, 1); return exp(x) }
    if (f == "ln") { ar(f, n, 1, 1); if (x <= 0) { perr("ln of a non-positive number"); return 0 } return log(x) }
    if (f == "log") {
        ar(f, n, 1, 2)
        if (x <= 0) { perr("log of a non-positive number"); return 0 }
        if (n == 2) { if (y <= 0 || y == 1) { perr("bad logarithm base"); return 0 } return log(x) / log(y) }
        return log(x) / log(10)
    }
    if (f == "log10") { ar(f, n, 1, 1); if (x <= 0) { perr("log of a non-positive number"); return 0 } return log(x) / log(10) }
    if (f == "log2") { ar(f, n, 1, 1); if (x <= 0) { perr("log of a non-positive number"); return 0 } return log(x) / log(2) }
    if (f == "sin") { ar(f, n, 1, 1); return sin(toang(x)) }
    if (f == "cos") { ar(f, n, 1, 1); return cos(toang(x)) }
    if (f == "tan") { ar(f, n, 1, 1); return sin(toang(x)) / cos(toang(x)) }
    if (f == "asin") { ar(f, n, 1, 1); if (abs(x) > 1) { perr("asin needs -1..1"); return 0 } return fromang(atan2(x, sqrt(1 - x * x))) }
    if (f == "acos") { ar(f, n, 1, 1); if (abs(x) > 1) { perr("acos needs -1..1"); return 0 } return fromang(atan2(sqrt(1 - x * x), x)) }
    if (f == "atan") { ar(f, n, 1, 1); return fromang(atan2(x, 1)) }
    if (f == "atan2") { ar(f, n, 2, 2); return fromang(atan2(x, y)) }
    if (f == "sinh") { ar(f, n, 1, 1); return (exp(x) - exp(-x)) / 2 }
    if (f == "cosh") { ar(f, n, 1, 1); return (exp(x) + exp(-x)) / 2 }
    if (f == "tanh") { ar(f, n, 1, 1); if (x > 20) return 1; if (x < -20) return -1; return (exp(x) - exp(-x)) / (exp(x) + exp(-x)) }
    if (f == "deg") { ar(f, n, 1, 1); return x * 180 / PI }
    if (f == "rad") { ar(f, n, 1, 1); return x * PI / 180 }
    if (f == "pow") { ar(f, n, 2, 2); return dopow(x, y) }
    if (f == "hypot") { ar(f, n, 2, 2); return sqrt(x * x + y * y) }
    if (f == "mod") { ar(f, n, 2, 2); if (y == 0) { perr("modulo by zero"); return 0 } return x - y * floor(x / y) }
    if (f == "fact" || f == "factorial") { ar(f, n, 1, 1); return factorial(x) }
    if (f == "comb" || f == "choose" || f == "ncr") {
        ar(f, n, 2, 2)
        if (x != int(x) || y != int(y) || y < 0 || y > x) { perr("comb(n,k) needs whole numbers with 0 <= k <= n"); return 0 }
        if (y > x - y) y = x - y
        r = 1
        for (i = 1; i <= y; i++) r = r * (x - y + i) / i
        return floor(r + 0.5)
    }
    if (f == "perm" || f == "npr") {
        ar(f, n, 2, 2)
        if (x != int(x) || y != int(y) || y < 0 || y > x) { perr("perm(n,k) needs whole numbers with 0 <= k <= n"); return 0 }
        r = 1
        for (i = 0; i < y; i++) r *= (x - i)
        return r
    }
    if (f == "gcd" || f == "lcm") {
        ar(f, n, 2, 99)
        r = abs(a[1])
        for (i = 2; i <= n; i++) {
            if (f == "gcd") r = gcd2(r, a[i])
            else { s = gcd2(r, a[i]); r = (s == 0) ? 0 : abs(r / s * a[i]) }
        }
        return r
    }
    if (f == "min" || f == "max" || f == "sum" || f == "avg" || f == "mean" || f == "median" || f == "prod") {
        ar(f, n, 1, 99)
        r = a[1]; s = 0; c = 1
        for (i = 1; i <= n; i++) {
            if (f == "min" && a[i] < r) r = a[i]
            if (f == "max" && a[i] > r) r = a[i]
            s += a[i]
            if (i > 1) c *= a[i]
        }
        if (f == "prod") return a[1] * c
        if (f == "sum") return s
        if (f == "avg" || f == "mean") return s / n
        if (f == "median") {
            for (i = 1; i <= n; i++) TMP[i] = a[i]
            sortn(TMP, n)
            return (n % 2) ? TMP[(n + 1) / 2] : (TMP[n / 2] + TMP[n / 2 + 1]) / 2
        }
        return r
    }
    if (f == "rand") { ar(f, n, 0, 0); seedrand(); return rand() }
    if (f == "randint") {
        ar(f, n, 2, 2); seedrand()
        if (y < x) { perr("randint(a,b) needs a <= b"); return 0 }
        return x + int(rand() * (y - x + 1))
    }
    perr("unknown function '" f "'")
    return 0
}

function seedrand() { if (!SEEDED) { srand(); SEEDED = 1 } }

# ---------------------------------------------------------------- variables --

function loadvars(   line, f, k) {
    if (VARS_LOADED) return
    VARS_LOADED = 1
    if (VARS == "") return
    while ((getline line < VARS) > 0) {
        split(line, f, " ")
        if (f[1] != "" && isnum(f[2])) V[f[1]] = f[2] + 0
    }
    close(VARS)
}

function savevars(   k) {
    if (VARS == "") return
    printf "" > VARS
    for (k in V) printf "%s %.17g\n", k, V[k] >> VARS
    close(VARS)
}

function setvar(name, val) {
    if (!(name ~ /^[A-Za-z_][A-Za-z_0-9]*$/)) return die("bad variable name '" name "'")
    loadvars()
    V[name] = val
}

# ------------------------------------------------------------------ calc ----

function do_calc(from,   expr, name, v) {
    expr = join(from, NA, " ")
    if (trim(expr) == "") return die("usage: math calc EXPRESSION   (try: math help)")
    loadvars()
    name = ""
    if (match(expr, /^[ \t]*[A-Za-z_][A-Za-z_0-9]*[ \t]*=[^=]/)) {
        name = expr
        sub(/[ \t]*=.*$/, "", name); sub(/^[ \t]+/, "", name)
        sub(/^[^=]*=/, "", expr)
    }
    v = evaluate(expr)
    if (name != "") { setvar(name, v) }
    V["ans"] = v
    savevars()
    print (name != "" ? name " = " : "") fmt(v)
}

function do_set(   v) {
    if (NP < 2) return die("usage: math set NAME EXPRESSION")
    A[1] = ""; NA = 0
    for (i = 2; i <= NP; i++) A[++NA] = POS[i]
    v = evaluate(join(1, NA, " "))
    setvar(POS[1], v)
    savevars()
    print POS[1] " = " fmt(v)
}

function do_vars(   k, n, keys, i) {
    loadvars()
    if (OPT["--clear"]) { split("", V); savevars(); print "math: variables cleared"; return }
    n = 0
    for (k in V) keys[++n] = k
    sortstr(keys, n)
    if (n == 0) { print "(no variables set; try: math set x 5)"; return }
    for (i = 1; i <= n; i++) print keys[i] " = " fmt(V[keys[i]])
}

function do_unset(   i) {
    loadvars()
    for (i = 1; i <= NP; i++) {
        if (!(POS[i] in V)) return die("no such variable: " POS[i])
        delete V[POS[i]]
    }
    savevars()
}

# --------------------------------------------------------------- sorting ----

function sortn(a, n,   gap, i, j, t) {
    for (gap = int(n / 2); gap > 0; gap = int(gap / 2))
        for (i = gap + 1; i <= n; i++) {
            t = a[i]
            for (j = i; j > gap && a[j - gap] > t; j -= gap) a[j] = a[j - gap]
            a[j] = t
        }
}
function sortstr(a, n,   gap, i, j, t) {
    for (gap = int(n / 2); gap > 0; gap = int(gap / 2))
        for (i = gap + 1; i <= n; i++) {
            t = a[i]
            for (j = i; j > gap && (a[j - gap] "") > (t ""); j -= gap) a[j] = a[j - gap]
            a[j] = t
        }
}

# ------------------------------------------------------------ statistics ----

# Collect numbers into D[1..DN] from positional tokens (comma/space separated,
# each may be an expression without spaces) and from --file/--col/--delim.
function getdata(from,   i, k, t, parts, np, line, f, nf, col, v) {
    DN = 0
    for (i = from; i <= NP; i++) {
        np = split(POS[i], parts, /[ ,;\t]+/)
        for (k = 1; k <= np; k++) {
            t = parts[k]
            if (t == "") continue
            D[++DN] = isnum(t) ? t + 0 : evaluate(t)
        }
    }
    if (OPT["--file"] != "") {
        col = OPT["--col"] + 0; if (col < 1) col = 1
        while ((getline line < OPT["--file"]) > 0) {
            if (OPT["--delim"] != "") nf = split(line, f, OPT["--delim"])
            else nf = split(line, f, /[ \t,;]+/)
            if (nf > 0 && f[1] == "" && OPT["--delim"] == "") { for (k = 1; k < nf; k++) f[k] = f[k + 1]; nf-- }
            v = trim(f[col])
            if (isnum(v)) D[++DN] = v + 0
        }
        close(OPT["--file"])
    }
    if (DN == 0) die("no numbers to work with (give numbers, or --file FILE [--col N] [--delim C])")
}

function percentile(p,   rank, lo, fr) {
    rank = p / 100 * (DN - 1)
    lo = int(rank); fr = rank - lo
    if (lo + 2 > DN) return D[DN]
    return D[lo + 1] + (D[lo + 2] - D[lo + 1]) * fr
}

function compute_stats(   i, m, sum, ss, key, best, nbest, modes) {
    sortn(D, DN)
    sum = 0
    for (i = 1; i <= DN; i++) sum += D[i]
    S_n = DN; S_sum = sum; S_mean = sum / DN
    S_min = D[1]; S_max = D[DN]; S_range = D[DN] - D[1]
    S_median = percentile(50); S_q1 = percentile(25); S_q3 = percentile(75)
    ss = 0
    for (i = 1; i <= DN; i++) ss += (D[i] - S_mean) ^ 2
    S_pvar = ss / DN
    S_var = (DN > 1) ? ss / (DN - 1) : 0
    S_sd = sqrt(S_var); S_psd = sqrt(S_pvar)
    split("", FREQ); best = 0
    for (i = 1; i <= DN; i++) { key = sprintf("%.12g", D[i]); FREQ[key]++; if (FREQ[key] > best) best = FREQ[key] }
    S_mode = ""
    if (best > 1) {
        nbest = 0
        for (i = 1; i <= DN; i++) {
            key = sprintf("%.12g", D[i])
            if (FREQ[key] == best && !(key in SEEN)) { SEEN[key] = 1; S_mode = S_mode (S_mode == "" ? "" : ", ") fmt(D[i] + 0) }
        }
        split("", SEEN)
    } else S_mode = "none"
}

function do_stats(what,   i) {
    getdata(1)
    compute_stats()
    if (what == "sum") print fmt(S_sum)
    else if (what == "mean") print fmt(S_mean)
    else if (what == "median") print fmt(S_median)
    else if (what == "min") print fmt(S_min)
    else if (what == "max") print fmt(S_max)
    else if (what == "count") print DN
    else if (what == "range") print fmt(S_range)
    else if (what == "mode") print S_mode
    else if (what == "var") print fmt(S_var)
    else if (what == "pvar") print fmt(S_pvar)
    else if (what == "stddev") print fmt(S_sd)
    else if (what == "pstddev") print fmt(S_psd)
    else if (OPT["--json"]) {
        printf "{\"count\": %d, \"sum\": %s, \"mean\": %s, \"median\": %s, \"min\": %s, \"max\": %s, \"range\": %s, ", S_n, fmt(S_sum), fmt(S_mean), fmt(S_median), fmt(S_min), fmt(S_max), fmt(S_range)
        printf "\"q1\": %s, \"q3\": %s, \"variance\": %s, \"stddev\": %s, \"pop_variance\": %s, \"pop_stddev\": %s, \"mode\": \"%s\"}\n", fmt(S_q1), fmt(S_q3), fmt(S_var), fmt(S_sd), fmt(S_pvar), fmt(S_psd), S_mode
    } else {
        print "count      " S_n
        print "sum        " fmt(S_sum)
        print "mean       " fmt(S_mean)
        print "median     " fmt(S_median)
        print "mode       " S_mode
        print "min        " fmt(S_min)
        print "max        " fmt(S_max)
        print "range      " fmt(S_range)
        print "q1         " fmt(S_q1)
        print "q3         " fmt(S_q3)
        print "variance   " fmt(S_var) "   (sample; population " fmt(S_pvar) ")"
        print "stddev     " fmt(S_sd) "   (sample; population " fmt(S_psd) ")"
    }
}

function do_percentile(   p) {
    if (NP < 2 && OPT["--file"] == "") return die("usage: math percentile P DATA...")
    p = evaluate(POS[1])
    if (p < 0 || p > 100) return die("percentile must be between 0 and 100")
    getdata(2)
    sortn(D, DN)
    print fmt(percentile(p))
}

function do_hist(   bins, i, b, lo, hi, w, cnt, mx, width, lab) {
    getdata(1)
    sortn(D, DN)
    bins = (OPT["--bins"] != "") ? OPT["--bins"] + 0 : 10
    if (bins < 1) bins = 10
    width = (OPT["--width"] != "") ? OPT["--width"] + 0 : 40
    lo = D[1]; hi = D[DN]
    if (hi == lo) { hi = lo + 1; bins = 1 }
    w = (hi - lo) / bins
    for (i = 1; i <= DN; i++) {
        b = int((D[i] - lo) / w) + 1
        if (b > bins) b = bins
        cnt[b]++
    }
    mx = 0
    for (b = 1; b <= bins; b++) if (cnt[b] > mx) mx = cnt[b]
    for (b = 1; b <= bins; b++) {
        lab = sprintf("[%s, %s%s", fmt(lo + (b - 1) * w), fmt(lo + b * w), b == bins ? "]" : ")")
        printf "%s %s %d\n", padr(lab, 26), padr(rep("#", int(cnt[b] / mx * width + 0.5)), width), cnt[b]
    }
}

function do_spark(   i, lo, hi, idx) {
    getdata(1)
    SP[1] = "▁"; SP[2] = "▂"; SP[3] = "▃"; SP[4] = "▄"; SP[5] = "▅"; SP[6] = "▆"; SP[7] = "▇"; SP[8] = "█"
    lo = D[1]; hi = D[1]
    for (i = 1; i <= DN; i++) { if (D[i] < lo) lo = D[i]; if (D[i] > hi) hi = D[i] }
    line = ""
    for (i = 1; i <= DN; i++) {
        idx = (hi == lo) ? 4 : int((D[i] - lo) / (hi - lo) * 7 + 0.5) + 1
        line = line SP[idx]
    }
    print line
}

# ---------------------------------------------------------------- units -----

function addu(cat, factor, names,   n, k, parts) {
    n = split(names, parts, "|")
    for (k = 1; k <= n; k++) { UF[parts[k]] = factor; UC[parts[k]] = cat }
    if (!(cat in CATS)) { CATS[cat] = parts[1]; CORDER[++NCAT] = cat }
    else CATS[cat] = CATS[cat] " " parts[1]
}

function initunits() {
    if (UNITS_READY) return
    UNITS_READY = 1
    addu("length", 1, "m|meter|meters|metre|metres")
    addu("length", 1000, "km|kilometer|kilometers")
    addu("length", 0.01, "cm|centimeter|centimeters")
    addu("length", 0.001, "mm|millimeter|millimeters")
    addu("length", 1e-6, "um|micron|microns")
    addu("length", 1e-9, "nm")
    addu("length", 0.0254, "in|inch|inches")
    addu("length", 0.3048, "ft|foot|feet")
    addu("length", 0.9144, "yd|yard|yards")
    addu("length", 1609.344, "mi|mile|miles")
    addu("length", 1852, "nmi")
    addu("length", 9460730472580800, "ly")
    addu("length", 149597870700, "au")
    addu("mass", 1, "kg|kilogram|kilograms")
    addu("mass", 0.001, "g|gram|grams")
    addu("mass", 1e-6, "mg|milligram|milligrams")
    addu("mass", 1e-9, "ug")
    addu("mass", 1000, "t|tonne|tonnes")
    addu("mass", 0.45359237, "lb|lbs|pound|pounds")
    addu("mass", 0.028349523125, "oz|ounce|ounces")
    addu("mass", 6.35029318, "st|stone")
    addu("mass", 907.18474, "ton|tons")
    addu("volume", 1, "l|liter|liters|litre|litres")
    addu("volume", 0.001, "ml|milliliter|milliliters")
    addu("volume", 0.01, "cl")
    addu("volume", 0.1, "dl")
    addu("volume", 1000, "m3")
    addu("volume", 0.001, "cm3|cc")
    addu("volume", 3.785411784, "gal|gallon|gallons")
    addu("volume", 4.54609, "galuk")
    addu("volume", 0.946352946, "qt|quart|quarts")
    addu("volume", 0.473176473, "pt|pint|pints")
    addu("volume", 0.2365882365, "cup|cups")
    addu("volume", 0.0295735295625, "floz")
    addu("volume", 0.01478676478125, "tbsp")
    addu("volume", 0.00492892159375, "tsp")
    addu("area", 1, "m2")
    addu("area", 1e6, "km2")
    addu("area", 1e-4, "cm2")
    addu("area", 1e-6, "mm2")
    addu("area", 1e4, "ha|hectare|hectares")
    addu("area", 4046.8564224, "acre|acres")
    addu("area", 0.09290304, "ft2|sqft")
    addu("area", 0.00064516, "in2|sqin")
    addu("area", 0.83612736, "yd2")
    addu("area", 2589988.110336, "mi2|sqmi")
    addu("speed", 1, "m/s|mps")
    addu("speed", 1 / 3.6, "km/h|kph|kmh")
    addu("speed", 0.44704, "mph")
    addu("speed", 1852 / 3600, "kn|kt|knot|knots")
    addu("speed", 0.3048, "ft/s|fps")
    addu("speed", 340.29, "mach")
    addu("time", 1, "s|sec|secs|second|seconds")
    addu("time", 0.001, "ms")
    addu("time", 1e-6, "us")
    addu("time", 1e-9, "ns")
    addu("time", 60, "min|mins|minute|minutes")
    addu("time", 3600, "h|hr|hrs|hour|hours")
    addu("time", 86400, "d|day|days")
    addu("time", 604800, "wk|week|weeks")
    addu("time", 2629746, "mo|month|months")
    addu("time", 31556952, "y|yr|year|years")
    addu("data", 1, "B|byte|bytes")
    addu("data", 0.125, "b|bit|bits")
    addu("data", 1e3, "kB|KB")
    addu("data", 1e6, "MB")
    addu("data", 1e9, "GB")
    addu("data", 1e12, "TB")
    addu("data", 1e15, "PB")
    addu("data", 1024, "KiB")
    addu("data", 1048576, "MiB")
    addu("data", 1073741824, "GiB")
    addu("data", 1099511627776, "TiB")
    addu("data", 1125899906842624, "PiB")
    addu("data", 125, "Kb|kbit")
    addu("data", 125000, "Mb|mbit")
    addu("data", 125000000, "Gb|gbit")
    addu("data", 125000000000, "Tb|tbit")
    addu("pressure", 1, "pa")
    addu("pressure", 1000, "kpa")
    addu("pressure", 1e6, "mpa")
    addu("pressure", 1e5, "bar")
    addu("pressure", 100, "mbar|hpa")
    addu("pressure", 6894.757293168, "psi")
    addu("pressure", 101325, "atm")
    addu("pressure", 133.322387415, "mmhg|torr")
    addu("pressure", 3386.389, "inhg")
    addu("energy", 1, "j|joule|joules")
    addu("energy", 1000, "kj")
    addu("energy", 4.184, "cal")
    addu("energy", 4184, "kcal")
    addu("energy", 3600, "wh")
    addu("energy", 3.6e6, "kwh")
    addu("energy", 1055.05585262, "btu")
    addu("energy", 1.602176634e-19, "ev")
    addu("power", 1, "w|watt|watts")
    addu("power", 1000, "kw")
    addu("power", 745.699872, "hp")
    addu("angle", 1, "rad|radian|radians")
    addu("angle", PI / 180, "deg|degree|degrees")
    addu("angle", PI / 200, "grad|gon")
    addu("angle", 2 * PI, "turn|rev")
    addu("angle", PI / 10800, "arcmin")
    addu("angle", PI / 648000, "arcsec")
    UC["c"] = "temperature"; UC["celsius"] = "temperature"
    UC["f"] = "temperature"; UC["fahrenheit"] = "temperature"
    UC["k"] = "temperature"; UC["kelvin"] = "temperature"
    CATS["temperature"] = "c f k"; CORDER[++NCAT] = "temperature"
    LC["kb"] = "kB"; LC["mb"] = "MB"; LC["gb"] = "GB"; LC["tb"] = "TB"; LC["pb"] = "PB"
    LC["kib"] = "KiB"; LC["mib"] = "MiB"; LC["gib"] = "GiB"; LC["tib"] = "TiB"; LC["pib"] = "PiB"
}

function lookup(u,   l) {
    if (u in UC) return u
    l = tolower(u)
    if (l in LC) return LC[l]
    if (l in UC) return l
    return ""
}

function tokelvin(x, u) {
    if (u == "c" || u == "celsius") return x + 273.15
    if (u == "f" || u == "fahrenheit") return (x - 32) * 5 / 9 + 273.15
    return x
}
function fromkelvin(x, u) {
    if (u == "c" || u == "celsius") return x - 273.15
    if (u == "f" || u == "fahrenheit") return (x - 273.15) * 9 / 5 + 32
    return x
}

function do_conv(   i, rest, nr, val, from, to, uf, ut, tok, k, line) {
    initunits()
    if (OPT["--list"] || (NP == 1 && POS[1] == "list")) {
        for (k = 1; k <= NCAT; k++) print padr(CORDER[k], 12) CATS[CORDER[k]]
        return
    }
    nr = 0
    for (i = 1; i <= NP; i++) if (tolower(POS[i]) != "to") rest[++nr] = POS[i]
    if (nr == 2) {
        tok = rest[1]
        if (!match(tok, /^[-+]?([0-9]+\.?[0-9]*|\.[0-9]+)([eE][-+]?[0-9]+)?/)) return die("usage: math conv VALUE FROM TO   (math conv --list shows units)")
        val = substr(tok, 1, RLENGTH) + 0; from = substr(tok, RLENGTH + 1); to = rest[2]
        if (from == "") return die("usage: math conv VALUE FROM TO   (math conv --list shows units)")
    } else if (nr == 3) {
        val = evaluate(rest[1]); from = rest[2]; to = rest[3]
    } else return die("usage: math conv VALUE FROM TO   (math conv --list shows units)")
    uf = lookup(from); ut = lookup(to)
    if (uf == "") return die("unknown unit: " from)
    if (ut == "") return die("unknown unit: " to)
    if (UC[uf] != UC[ut]) return die("cannot convert " UC[uf] " (" from ") to " UC[ut] " (" to ")")
    if (UC[uf] == "temperature") print fmt(fromkelvin(tokelvin(val, uf), ut))
    else print fmt(val * UF[uf] / UF[ut])
}

# ----------------------------------------------------------------- bases ----

function frombase(s, b,   i, c, v, d, neg) {
    s = tolower(s); neg = 0
    if (substr(s, 1, 1) == "-") { neg = 1; s = substr(s, 2) }
    if (s == "") return die("empty number")
    v = 0
    for (i = 1; i <= length(s); i++) {
        c = substr(s, i, 1)
        if (c == "_") continue
        d = index(DIG, c) - 1
        if (d < 0 || d >= b) return die("'" c "' is not a base " b " digit in '" s "'")
        v = v * b + d
    }
    if (v > 9007199254740992) return die("number too large for base conversion (limit 2^53)")
    return neg ? -v : v
}

function tobase(n, b,   s, d, neg) {
    if (n != int(n)) return die("base conversion needs a whole number")
    if (n == 0) return "0"
    neg = n < 0; if (neg) n = -n
    s = ""
    while (n > 0) { d = n % b; s = substr(DIG, d + 1, 1) s; n = (n - d) / b }
    return (neg ? "-" : "") s
}

function parseint_auto(s,   l, neg) {
    l = tolower(s); neg = ""
    if (substr(l, 1, 1) == "-") { neg = "-"; l = substr(l, 2) }
    if (l ~ /^0x/) return frombase(neg substr(l, 3), 16)
    if (l ~ /^0b/) return frombase(neg substr(l, 3), 2)
    if (l ~ /^0o/) return frombase(neg substr(l, 3), 8)
    return frombase(neg l, 10)
}

function do_base(   v, from, to) {
    if (NP == 2) { v = parseint_auto(POS[1]); to = POS[2] + 0 }
    else if (NP == 3) { from = POS[2] + 0; to = POS[3] + 0; if (from < 2 || from > 36) return die("base must be 2..36"); v = frombase(POS[1], from) }
    else return die("usage: math base NUMBER [FROM] TO     e.g. math base ff 16 2, math base 0xff 10")
    if (to < 2 || to > 36 || to != int(to)) return die("base must be 2..36")
    print tobase(v, to)
}

function do_radix(kind,   v, b, p) {
    if (NP != 1) return die("usage: math " kind " NUMBER")
    v = parseint_auto(POS[1])
    if (kind == "hex") { b = 16; p = "0x" } else if (kind == "bin") { b = 2; p = "0b" } else if (kind == "oct") { b = 8; p = "0o" } else { b = 10; p = "" }
    if (v < 0) print "-" p substr(tobase(v, b), 2)
    else print p tobase(v, b)
}

# ------------------------------------------------------------------ time ----

function human(sec,   d, h, m, s, out, neg) {
    neg = sec < 0; if (neg) sec = -sec
    d = int(sec / 86400); sec -= d * 86400
    h = int(sec / 3600); sec -= h * 3600
    m = int(sec / 60); sec -= m * 60
    s = sec
    out = ""
    if (d) out = out d "d "
    if (h) out = out h "h "
    if (m) out = out m "m "
    if (s != 0 || out == "") out = out fmt(s) "s "
    sub(/ $/, "", out)
    return (neg ? "-" : "") out
}

function parse_duration(str,   s, total, num, unit, rest, parts, np, k) {
    s = tolower(str); gsub(/[ ,]+/, "", s)
    if (s ~ /^[0-9]+(:[0-9]+)+(\.[0-9]+)?$/) {
        np = split(s, parts, ":")
        total = 0
        for (k = 1; k <= np; k++) total = total * 60 + parts[k]
        return total
    }
    if (isnum(s)) return s + 0
    total = 0
    while (s != "") {
        if (!match(s, /^[0-9]*\.?[0-9]+(milliseconds?|microseconds?|weeks?|days?|hours?|hrs?|minutes?|mins?|seconds?|secs?|ms|us|w|d|h|m|s)/)) return die("cannot read duration '" str "' (try 1h30m, 2d 3h, 90, 1:30:00)")
        rest = substr(s, 1, RLENGTH); s = substr(s, RLENGTH + 1)
        match(rest, /^[0-9]*\.?[0-9]+/)
        num = substr(rest, 1, RLENGTH) + 0; unit = substr(rest, RLENGTH + 1)
        if (unit ~ /^(milli|ms)/) total += num / 1000
        else if (unit ~ /^(micro|us)/) total += num / 1e6
        else if (unit ~ /^w/) total += num * 604800
        else if (unit ~ /^d/) total += num * 86400
        else if (unit ~ /^h/) total += num * 3600
        else if (unit ~ /^m/) total += num * 60
        else total += num
    }
    return total
}

function do_time(   sec, str) {
    if (NP < 1) return die("usage: math time DURATION   e.g. 3725, 1h30m, 2d 3h, 1:30:00")
    str = ""
    for (i = 1; i <= NP; i++) str = str POS[i]
    sec = parse_duration(str)
    print fmt(sec) " seconds = " human(sec)
}

# ------------------------------------------------------------- everyday -----

function rnd(x, p, mode,   m, y, r) {
    m = 10 ^ p
    y = sprintf("%.9f", x * m) + 0
    if (mode == "half-up" || mode == "") r = (y >= 0) ? floor(y + 0.5) : -floor(-y + 0.5)
    else if (mode == "half-even") { r = floor(y + 0.5); if (abs(y - floor(y) - 0.5) < 1e-9 && r % 2 != 0) r-- }
    else if (mode == "up" || mode == "ceil") r = ceil(y)
    else if (mode == "down" || mode == "floor") r = floor(y)
    else if (mode == "trunc") r = int(y)
    else return die("unknown rounding mode '" mode "' (half-up, half-even, up, down, trunc)")
    return r / m
}

function do_round(   places, mode) {
    if (NP < 1) return die("usage: math round X [PLACES] [--mode half-up|half-even|up|down|trunc]")
    places = (NP >= 2) ? evaluate(POS[2]) : 0
    if (places != int(places)) return die("places must be a whole number")
    mode = (OPT["--mode"] != "") ? OPT["--mode"] : (NP >= 3 ? POS[3] : "half-up")
    print fmt(rnd(evaluate(POS[1]), places, mode))
}

function do_sigfig(   x, n) {
    if (NP != 2) return die("usage: math sigfig X DIGITS")
    x = evaluate(POS[1]); n = evaluate(POS[2])
    if (n < 1) return die("DIGITS must be at least 1")
    print sprintf("%." n "g", x)
}

function pctnum(s) { sub(/%$/, "", s); return evaluate(s) }

function do_percent(   sub1, x, y, z) {
    sub1 = POS[1]
    if (NP == 3 && tolower(POS[2]) == "of") {                     # percent 15 of 200
        print fmt(pctnum(POS[1]) / 100 * evaluate(POS[3])); return
    }
    if (NP == 3 && sub1 == "ratio") { print fmt(evaluate(POS[2]) / evaluate(POS[3]) * 100) "%"; return }
    if (NP == 3 && sub1 == "change") {
        x = evaluate(POS[2]); y = evaluate(POS[3])
        if (x == 0) return die("cannot compute a change from zero")
        z = (y - x) / abs(x) * 100
        print (z > 0 ? "+" : "") fmt(z) "%"; return
    }
    if (NP == 3 && sub1 == "add") { print fmt(evaluate(POS[2]) * (1 + pctnum(POS[3]) / 100)); return }
    if (NP == 3 && sub1 == "sub") { print fmt(evaluate(POS[2]) * (1 - pctnum(POS[3]) / 100)); return }
    if (NP == 3 && sub1 == "reverse") {
        z = 1 + pctnum(POS[3]) / 100
        if (z == 0) return die("cannot reverse a -100% change")
        print fmt(evaluate(POS[2]) / z); return
    }
    if ((NP == 3 || NP == 4) && sub1 == "tip") {
        x = evaluate(POS[2]); y = pctnum(POS[3]); z = (NP == 4) ? evaluate(POS[4]) : 1
        if (z < 1) return die("split must be at least 1")
        print "tip      " fixed(x * y / 100, 2)
        print "total    " fixed(x * (1 + y / 100), 2)
        if (z > 1) print "per person " fixed(x * (1 + y / 100) / z, 2)
        return
    }
    return die("usage: math percent 15 of 200 | ratio A B | change OLD NEW | add X P | sub X P | reverse X P | tip BILL P [SPLIT]")
}

function do_loan(   P0, r, yrs, m, n, pay, total, i, bal, intr, prin, rate_year) {
    if (NP < 3) return die("usage: math loan AMOUNT RATE% YEARS [PAYMENTS_PER_YEAR] [--schedule]")
    P0 = evaluate(POS[1]); rate_year = pctnum(POS[2]); yrs = evaluate(POS[3])
    m = (NP >= 4) ? evaluate(POS[4]) : 12
    if (OPT["--per"] != "") m = OPT["--per"] + 0
    if (P0 <= 0 || yrs <= 0 || m <= 0) return die("amount, years and payments per year must be positive")
    n = int(yrs * m + 0.5)
    r = rate_year / 100 / m
    pay = (r == 0) ? P0 / n : P0 * r / (1 - (1 + r) ^ (-n))
    total = pay * n
    if (OPT["--schedule"]) {
        print pad("#", 5) pad("payment", 14) pad("interest", 14) pad("principal", 14) pad("balance", 16)
        bal = P0
        for (i = 1; i <= n; i++) {
            intr = bal * r; prin = pay - intr; bal -= prin
            if (i == n || bal < 0.005) bal = (bal < 0.005 && bal > -0.005) ? 0 : bal
            print pad(i, 5) pad(money(pay), 14) pad(money(intr), 14) pad(money(prin), 14) pad(money(bal), 16)
        }
        return
    }
    print "payment         " money(pay)
    print "payments        " n
    print "total paid      " money(total)
    print "total interest  " money(total - P0)
}

function do_afford(   pay, rate_year, yrs, m, n, r, P0) {
    if (NP < 3) return die("usage: math afford PAYMENT RATE% YEARS [PAYMENTS_PER_YEAR]")
    pay = evaluate(POS[1]); rate_year = pctnum(POS[2]); yrs = evaluate(POS[3])
    m = (NP >= 4) ? evaluate(POS[4]) : 12
    n = int(yrs * m + 0.5); r = rate_year / 100 / m
    P0 = (r == 0) ? pay * n : pay * (1 - (1 + r) ^ (-n)) / r
    print "affordable amount  " money(P0)
    print "total paid         " money(pay * n)
}

function do_interest(   P0, rate, yrs, n, kind, fv) {
    if (NP < 3) return die("usage: math interest PRINCIPAL RATE% YEARS [simple|continuous|annual|quarterly|monthly|daily|N]")
    P0 = evaluate(POS[1]); rate = pctnum(POS[2]) / 100; yrs = evaluate(POS[3])
    kind = (NP >= 4) ? tolower(POS[4]) : "annual"
    if (kind == "simple") fv = P0 * (1 + rate * yrs)
    else if (kind == "continuous") fv = P0 * exp(rate * yrs)
    else {
        if (kind == "annual" || kind == "yearly") n = 1
        else if (kind == "semiannual") n = 2
        else if (kind == "quarterly") n = 4
        else if (kind == "monthly") n = 12
        else if (kind == "weekly") n = 52
        else if (kind == "daily") n = 365
        else n = evaluate(kind)
        if (n <= 0) return die("compounding periods must be positive")
        fv = P0 * (1 + rate / n) ^ (n * yrs)
    }
    print "final amount     " money(fv)
    print "interest earned  " money(fv - P0)
}

function do_invest(   P0, mo, rate, yrs, r, n, fv, contrib) {
    if (NP < 4) return die("usage: math invest INITIAL MONTHLY RATE% YEARS")
    P0 = evaluate(POS[1]); mo = evaluate(POS[2]); rate = pctnum(POS[3]) / 100; yrs = evaluate(POS[4])
    r = rate / 12; n = int(yrs * 12 + 0.5)
    if (r == 0) fv = P0 + mo * n
    else fv = P0 * (1 + r) ^ n + mo * ((1 + r) ^ n - 1) / r
    contrib = P0 + mo * n
    print "final value  " money(fv)
    print "contributed  " money(contrib)
    print "growth       " money(fv - contrib)
}

function do_cagr(   a, b, y) {
    if (NP != 3) return die("usage: math cagr START END YEARS")
    a = evaluate(POS[1]); b = evaluate(POS[2]); y = evaluate(POS[3])
    if (a <= 0 || b <= 0 || y <= 0) return die("START, END and YEARS must be positive")
    print fmt((b / a) ^ (1 / y) - 1 > -2 ? ((b / a) ^ (1 / y) - 1) * 100 : 0) "%"
}

function do_double(   rate) {
    if (NP != 1) return die("usage: math double RATE%")
    rate = pctnum(POS[1])
    if (rate <= 0) return die("rate must be positive")
    print fmt(log(2) / log(1 + rate / 100)) " years to double  (rule of 72: " fmt(72 / rate) ")"
}

# ---------------------------------------------------------- number theory ---

function needint(s, lo,   v) {
    v = evaluate(s)
    if (v != int(v) || v < lo) { die("need a whole number >= " lo ", got '" s "'"); return 0 }
    if (v > 9007199254740992) { die("number too large (limit 2^53)"); return 0 }
    return v
}

function isprime(n,   i) {
    if (n < 2) return 0
    if (n < 4) return 1
    if (n % 2 == 0 || n % 3 == 0) return 0
    for (i = 5; i * i <= n; i += 6)
        if (n % i == 0 || n % (i + 2) == 0) return 0
    return 1
}

function do_isprime(   n) {
    if (NP != 1) return die("usage: math isprime N")
    n = needint(POS[1], 0)
    print (isprime(n) ? "yes, " n " is prime" : "no, " n " is not prime")
    exit isprime(n) ? 0 : 1
}

function do_primes(   lo, hi, i, j, cnt, line, sieve) {
    if (NP < 1 || NP > 2) return die("usage: math primes N   |   math primes LOW HIGH")
    if (NP == 1) { lo = 2; hi = needint(POS[1], 0) } else { lo = needint(POS[1], 0); hi = needint(POS[2], 0) }
    if (hi > 5000000) return die("primes limit is 5000000 (use isprime / factor for single numbers)")
    for (i = 2; i * i <= hi; i++)
        if (!sieve[i]) for (j = i * i; j <= hi; j += i) sieve[j] = 1
    cnt = 0; line = ""
    for (i = (lo < 2 ? 2 : lo); i <= hi; i++)
        if (!sieve[i]) { cnt++; line = line (line == "" ? "" : " ") i; if (length(line) > 70) { print line; line = "" } }
    if (line != "") print line
    if (OPT["--count"] || cnt == 0) print "(" cnt " primes)"
}

function do_nextprime(dir,   n) {
    if (NP != 1) return die("usage: math " (dir > 0 ? "nextprime" : "prevprime") " N")
    n = needint(POS[1], 0) + dir
    while (n >= 2 && !isprime(n)) n += dir
    if (n < 2) return die("no prime below that")
    print n
}

function do_factor(   n, orig, p, out, e, i) {
    if (NP != 1) return die("usage: math factor N")
    n = needint(POS[1], 1); orig = n
    if (n == 1) { print "1 = 1"; return }
    out = ""
    for (p = 2; p * p <= n; p += (p == 2 ? 1 : 2)) {
        e = 0
        while (n % p == 0) { n = n / p; e++ }
        if (e) out = out (out == "" ? "" : " * ") p (e > 1 ? "^" e : "")
    }
    if (n > 1) out = out (out == "" ? "" : " * ") n
    print orig " = " out
}

function do_gcdlcm(kind,   i, r, v, s) {
    if (NP < 2) return die("usage: math " kind " A B [C ...]")
    r = needint(POS[1], 0)
    for (i = 2; i <= NP; i++) {
        v = needint(POS[i], 0)
        if (kind == "gcd") r = gcd2(r, v)
        else { s = gcd2(r, v); r = (s == 0) ? 0 : r / s * v }
    }
    print fmt(r)
}

function do_divisors(   n, i, d, cnt, list, sum) {
    if (NP != 1) return die("usage: math divisors N")
    n = needint(POS[1], 1)
    cnt = 0
    for (i = 1; i * i <= n; i++)
        if (n % i == 0) { d[++cnt] = i; if (i * i != n) d[++cnt] = n / i }
    sortn(d, cnt)
    list = ""; sum = 0
    for (i = 1; i <= cnt; i++) { list = list (i > 1 ? " " : "") d[i]; sum += d[i] }
    print list
    print "(" cnt " divisors, sum " fmt(sum) ")"
}

function do_totient(   n, r, p, m) {
    if (NP != 1) return die("usage: math totient N")
    n = needint(POS[1], 1); m = n; r = n
    for (p = 2; p * p <= m; p++)
        if (m % p == 0) { while (m % p == 0) m /= p; r -= r / p }
    if (m > 1) r -= r / m
    print fmt(r)
}

# ------------------------------------------------------------- big numbers --

function bnorm(s) { sub(/^0+/, "", s); return (s == "") ? "0" : s }

function bcmp(a, b) {
    if (length(a) != length(b)) return length(a) < length(b) ? -1 : 1
    return a < b ? -1 : (a > b ? 1 : 0)
}

function badd(a, b,   i, j, c, s, r, d) {
    i = length(a); j = length(b); c = 0; r = ""
    while (i > 0 || j > 0 || c) {
        d = c
        if (i > 0) d += substr(a, i--, 1)
        if (j > 0) d += substr(b, j--, 1)
        r = (d % 10) r; c = int(d / 10)
    }
    return bnorm(r)
}

function bsub(a, b,   i, j, c, r, d) {       # a >= b
    i = length(a); j = length(b); c = 0; r = ""
    while (i > 0) {
        d = substr(a, i--, 1) - c
        if (j > 0) d -= substr(b, j--, 1)
        if (d < 0) { d += 10; c = 1 } else c = 0
        r = d r
    }
    return bnorm(r)
}

function bmul(a, b,   la, lb, i, j, t, res, r, k) {
    if (a == "0" || b == "0") return "0"
    la = length(a); lb = length(b)
    split("", res)
    for (i = 1; i <= la + lb; i++) res[i] = 0
    for (i = la; i >= 1; i--) {
        t = substr(a, i, 1) + 0
        if (t == 0) continue
        for (j = lb; j >= 1; j--) {
            k = i + j
            res[k] += t * substr(b, j, 1)
        }
        # carry once per row to keep numbers small
        for (k = la + lb; k > 1; k--) { res[k - 1] += int(res[k] / 10); res[k] = res[k] % 10 }
    }
    r = ""
    for (k = 1; k <= la + lb; k++) r = r res[k]
    return bnorm(r)
}

function bdivmod(a, b,   i, rem, q, d, cnt) {   # sets BQ, BR
    if (b == "0") return die("division by zero")
    rem = "0"; q = ""
    for (i = 1; i <= length(a); i++) {
        rem = bnorm(rem substr(a, i, 1))
        cnt = 0
        while (bcmp(rem, b) >= 0) { rem = bsub(rem, b); cnt++ }
        q = q cnt
    }
    BQ = bnorm(q); BR = rem
}

function bpow(a, e,   r, base) {            # e is a small integer
    r = "1"; base = a
    while (e > 0) {
        if (e % 2 == 1) r = bmul(r, base)
        e = int(e / 2)
        if (e > 0) base = bmul(base, base)
        if (length(r) > 100000 || length(base) > 100000) return die("result too large")
    }
    return r
}

function bsplit(s) {                         # sets BSIGN (1/-1) and returns digits
    BSIGN = 1
    if (substr(s, 1, 1) == "-") { BSIGN = -1; s = substr(s, 2) }
    else if (substr(s, 1, 1) == "+") s = substr(s, 2)
    if (s !~ /^[0-9]+$/) return die("not a whole number: " s)
    return bnorm(s)
}

function bsigned(sign, mag) { return (sign < 0 && mag != "0") ? "-" mag : mag }

function do_big(   op, a, b, sa, sb, c, i, x, y, t, e, m, bits, r) {
    op = POS[1]
    if (op == "fact") {
        if (NP != 2) return die("usage: math big fact N")
        x = needint(POS[2], 0)
        if (x > 5000) return die("factorial limit is 5000")
        r = "1"
        for (i = 2; i <= x; i++) r = bmul(r, i "")
        print r; return
    }
    if (op == "fib") {
        if (NP != 2) return die("usage: math big fib N")
        x = needint(POS[2], 0)
        if (x > 20000) return die("fibonacci limit is 20000")
        a = "0"; b = "1"
        for (i = 0; i < x; i++) { t = badd(a, b); a = b; b = t }
        print a; return
    }
    if (NP < 3) return die("usage: math big add|sub|mul|div|mod|pow|cmp|gcd|modpow A B [M]   |   big fact N   |   big fib N")
    a = bsplit(POS[2]); sa = BSIGN
    if (op == "pow") {
        e = needint(POS[3], 0)
        if (e > 100000) return die("exponent too large")
        r = bpow(a, e)
        print bsigned((sa < 0 && e % 2 == 1) ? -1 : 1, r); return
    }
    b = bsplit(POS[3]); sb = BSIGN
    if (op == "add" || op == "sub") {
        if (op == "sub") sb = -sb
        if (sa == sb) print bsigned(sa, badd(a, b))
        else if (bcmp(a, b) >= 0) print bsigned(sa, bsub(a, b))
        else print bsigned(sb, bsub(b, a))
    } else if (op == "mul") print bsigned(sa * sb, bmul(a, b))
    else if (op == "div") { bdivmod(a, b); print bsigned(sa * sb, BQ) }
    else if (op == "mod") { bdivmod(a, b); print bsigned(sa, BR) }
    else if (op == "cmp") {
        c = (sa == sb) ? sa * bcmp(a, b) : (a == "0" && b == "0" ? 0 : sa)
        print c
    } else if (op == "gcd") {
        while (b != "0") { bdivmod(a, b); a = b; b = BR }
        print a
    } else if (op == "modpow") {
        if (NP != 4) return die("usage: math big modpow BASE EXP MOD")
        m = bsplit(POS[4])
        if (m == "0") return die("modulus is zero")
        r = "1"; bdivmod(a, m); a = BR
        e = b
        while (e != "0") {
            bdivmod(e, "2"); t = BR; e = BQ
            if (t == "1") { r = bmul(r, a); bdivmod(r, m); r = BR }
            if (e != "0") { a = bmul(a, a); bdivmod(a, m); a = BR }
        }
        print r
    } else return die("unknown big operation '" op "'")
}

# --------------------------------------------------------------- matrices ---

# Matrices live in M[name,i,j] with sizes MR[name], MC[name].
function mparse(str, name,   rows, nr, cells, nc, i, j, t, w) {
    nr = split(str, rows, /[;|]/)
    MR[name] = 0; MC[name] = 0
    for (i = 1; i <= nr; i++) {
        t = trim(rows[i])
        if (t == "") continue
        nc = split(t, cells, /[ ,\t]+/)
        w = 0
        for (j = 1; j <= nc; j++) {
            if (cells[j] == "") continue
            w++
            M[name, MR[name] + 1, w] = evaluate(cells[j])
        }
        if (MR[name] > 0 && w != MC[name]) return die("matrix rows have different lengths")
        MC[name] = w; MR[name]++
    }
    if (MR[name] == 0) return die("empty matrix")
}

function mprint(name,   i, j, w, s, cell) {
    w = 1
    for (i = 1; i <= MR[name]; i++) for (j = 1; j <= MC[name]; j++) { s = fmt(clean(M[name, i, j])); if (length(s) > w) w = length(s) }
    for (i = 1; i <= MR[name]; i++) {
        s = ""
        for (j = 1; j <= MC[name]; j++) s = s (j > 1 ? "  " : "") pad(fmt(clean(M[name, i, j])), w)
        print s
    }
}

function clean(x) { return (abs(x) < 1e-12) ? 0 : x }

function mcopy(src, dst,   i, j) {
    MR[dst] = MR[src]; MC[dst] = MC[src]
    for (i = 1; i <= MR[src]; i++) for (j = 1; j <= MC[src]; j++) M[dst, i, j] = M[src, i, j]
}

function mmul(a, b, dst,   i, j, k, s) {
    if (MC[a] != MR[b]) return die("cannot multiply a " MR[a] "x" MC[a] " matrix by a " MR[b] "x" MC[b] " matrix")
    for (i = 1; i <= MR[a]; i++) for (j = 1; j <= MC[b]; j++) {
        s = 0
        for (k = 1; k <= MC[a]; k++) s += M[a, i, k] * M[b, k, j]
        T[i, j] = s
    }
    MR[dst] = MR[a]; MC[dst] = MC[b]
    for (i = 1; i <= MR[dst]; i++) for (j = 1; j <= MC[dst]; j++) M[dst, i, j] = T[i, j]
}

# Gauss-Jordan on matrix "W" (r x c) over the first `ncols` columns; returns
# the rank and leaves the determinant in GDET.
function gauss(ncols,   r, c, i, j, p, best, t, f, row, rank) {
    GDET = 1; row = 1; rank = 0
    for (c = 1; c <= ncols && row <= MR["W"]; c++) {
        p = row; best = abs(M["W", row, c])
        for (i = row + 1; i <= MR["W"]; i++) if (abs(M["W", i, c]) > best) { best = abs(M["W", i, c]); p = i }
        if (best < 1e-12) { GDET = 0; continue }
        if (p != row) {
            for (j = 1; j <= MC["W"]; j++) { t = M["W", p, j]; M["W", p, j] = M["W", row, j]; M["W", row, j] = t }
            GDET = -GDET
        }
        f = M["W", row, c]; GDET *= f
        for (j = 1; j <= MC["W"]; j++) M["W", row, j] /= f
        for (i = 1; i <= MR["W"]; i++) if (i != row) {
            f = M["W", i, c]
            if (f != 0) for (j = 1; j <= MC["W"]; j++) M["W", i, j] -= f * M["W", row, j]
        }
        row++; rank++
    }
    if (rank < ncols) GDET = 0
    return rank
}

function do_matrix(   op, n, i, j, k, r) {
    op = POS[1]
    if (op == "identity" || op == "eye") {
        n = needint(POS[2], 1)
        MR["R"] = n; MC["R"] = n
        for (i = 1; i <= n; i++) for (j = 1; j <= n; j++) M["R", i, j] = (i == j) ? 1 : 0
        mprint("R"); return
    }
    if (NP < 2) return die("usage: math matrix det|inv|transpose|trace|rank|mul|add|sub|scale|pow|solve|identity ...   (rows separated by ;  e.g. \"1 2;3 4\")")
    if (op == "scale") {
        if (NP != 3) return die("usage: math matrix scale K MATRIX")
        mparse(POS[3], "A"); k = evaluate(POS[2])
        for (i = 1; i <= MR["A"]; i++) for (j = 1; j <= MC["A"]; j++) M["A", i, j] *= k
        mprint("A"); return
    }
    mparse(POS[2], "A")
    if (op == "transpose" || op == "t") {
        MR["R"] = MC["A"]; MC["R"] = MR["A"]
        for (i = 1; i <= MR["A"]; i++) for (j = 1; j <= MC["A"]; j++) M["R", j, i] = M["A", i, j]
        mprint("R")
    } else if (op == "trace") {
        if (MR["A"] != MC["A"]) return die("trace needs a square matrix")
        r = 0
        for (i = 1; i <= MR["A"]; i++) r += M["A", i, i]
        print fmt(r)
    } else if (op == "det") {
        if (MR["A"] != MC["A"]) return die("determinant needs a square matrix")
        mcopy("A", "W"); gauss(MC["A"])
        print fmt(clean(GDET))
    } else if (op == "rank") {
        mcopy("A", "W"); print gauss(MC["A"])
    } else if (op == "inv" || op == "inverse") {
        if (MR["A"] != MC["A"]) return die("inverse needs a square matrix")
        n = MR["A"]
        MR["W"] = n; MC["W"] = 2 * n
        for (i = 1; i <= n; i++) for (j = 1; j <= n; j++) { M["W", i, j] = M["A", i, j]; M["W", i, n + j] = (i == j) ? 1 : 0 }
        if (gauss(n) < n) return die("matrix is singular (no inverse)")
        MR["R"] = n; MC["R"] = n
        for (i = 1; i <= n; i++) for (j = 1; j <= n; j++) M["R", i, j] = M["W", i, n + j]
        mprint("R")
    } else if (op == "solve") {
        if (NP != 3) return die("usage: math matrix solve \"A\" \"b\"      e.g. solve \"2 1;1 3\" \"5;10\"")
        mparse(POS[3], "B")
        if (MC["B"] != 1 && MR["B"] == 1) {          # a row given: treat as a column
            n = MC["B"]; for (j = 1; j <= n; j++) M["B", j, 1] = M["B", 1, j]
            MR["B"] = n; MC["B"] = 1
        }
        n = MR["A"]
        if (MC["A"] != n) return die("solve needs a square matrix A")
        if (MR["B"] != n || MC["B"] != 1) return die("b must have " n " entries")
        MR["W"] = n; MC["W"] = n + 1
        for (i = 1; i <= n; i++) { for (j = 1; j <= n; j++) M["W", i, j] = M["A", i, j]; M["W", i, n + 1] = M["B", i, 1] }
        if (gauss(n) < n) return die("no unique solution (matrix is singular)")
        for (i = 1; i <= n; i++) print "x" i " = " fmt(clean(M["W", i, n + 1]))
    } else if (op == "mul" || op == "add" || op == "sub") {
        if (NP != 3) return die("usage: math matrix " op " A B")
        mparse(POS[3], "B")
        if (op == "mul") { mmul("A", "B", "R"); mprint("R"); return }
        if (MR["A"] != MR["B"] || MC["A"] != MC["B"]) return die("matrices must have the same size")
        MR["R"] = MR["A"]; MC["R"] = MC["A"]
        for (i = 1; i <= MR["A"]; i++) for (j = 1; j <= MC["A"]; j++) M["R", i, j] = M["A", i, j] + (op == "add" ? 1 : -1) * M["B", i, j]
        mprint("R")
    } else if (op == "pow") {
        if (NP != 3) return die("usage: math matrix pow A N")
        n = needint(POS[3], 0)
        if (MR["A"] != MC["A"]) return die("pow needs a square matrix")
        MR["R"] = MR["A"]; MC["R"] = MC["A"]
        for (i = 1; i <= MR["R"]; i++) for (j = 1; j <= MC["R"]; j++) M["R", i, j] = (i == j) ? 1 : 0
        for (k = 1; k <= n; k++) { mmul("R", "A", "R2"); mcopy("R2", "R") }
        mprint("R")
    } else return die("unknown matrix operation '" op "'")
}

# ----------------------------------------------- equations, calculus, plots --

function fx(x) { V[VAR] = x; return evaluate(FEXPR) }

function setup_fn(str,   eq) {
    VAR = (OPT["--var"] != "") ? OPT["--var"] : "x"
    loadvars()
    if (match(str, /[^=<>!]=[^=]/)) { eq = RSTART + 1; FEXPR = "(" substr(str, 1, eq - 1) ") - (" substr(str, eq + 1) ")" }
    else FEXPR = str
}

function do_solve(   lo, hi, n, i, x0, x1, f0, f1, xm, fm, it, cnt, roots, k, dup, ok, a, b, fa, fb, g, h, c, d) {
    if (NP < 1) return die("usage: math solve \"x^2 - 4 = 0\" [LOW HIGH]   (searches LOW..HIGH, default -100..100)")
    setup_fn(POS[1])
    lo = (NP >= 3) ? evaluate(POS[2]) : -100; hi = (NP >= 3) ? evaluate(POS[3]) : 100
    if (hi <= lo) return die("HIGH must be larger than LOW")
    fx(lo)                                  # report syntax errors with a real message
    n = 20000; cnt = 0
    TRY = 1
    x0 = lo; FAILED = 0; f0 = fx(x0); ok0 = !FAILED
    pf2 = 0; pf1 = 0; px2 = 0; px1 = 0; havep = 0
    for (i = 1; i <= n; i++) {
        x1 = lo + (hi - lo) * i / n
        FAILED = 0; f1 = fx(x1); ok1 = !FAILED
        if (ok0 && ok1) {
            if (f0 == 0) addroot(x0)
            else if (f0 * f1 < 0) {
                a = x0; b = x1; fa = f0
                for (it = 0; it < 200; it++) {
                    xm = (a + b) / 2; FAILED = 0; fm = fx(xm)
                    if (fm == 0 || (b - a) < 1e-15 * (1 + abs(xm))) break
                    if (fa * fm < 0) b = xm; else { a = xm; fa = fm }
                }
                addroot(xm)
            }
            # tangent roots: |f| has a local minimum that is (nearly) zero
            if (i >= 2 && ok2 && abs(f0) < abs(f1) && abs(f0) <= abs(f2) && f0 * f1 > 0 && f0 * f2 > 0 && f0 != 0) {
                a = x2; b = x1
                for (it = 0; it < 200; it++) {
                    g = a + (b - a) / 3; h = b - (b - a) / 3
                    if (abs(fx(g)) < abs(fx(h))) b = h; else a = g
                }
                xm = (a + b) / 2
                if (abs(fx(xm)) < 1e-9 * (1 + abs(xm))) addroot(xm)
            }
        }
        x2 = x0; f2 = f0; ok2 = ok0
        x0 = x1; f0 = f1; ok0 = ok1
    }
    if (ok0 && f0 == 0) addroot(x0)
    TRY = 0
    if (NR_ROOTS == 0) { print "no solutions found in [" fmt(lo) ", " fmt(hi) "]"; exit 1 }
    for (k = 1; k <= NR_ROOTS; k++) print VAR " = " fmt(clean2(ROOT[k]))
}

function clean2(x) { return (abs(x) < 1e-11) ? 0 : x }

function addroot(r,   k) {
    for (k = 1; k <= NR_ROOTS; k++) if (abs(ROOT[k] - r) < 1e-6 * (1 + abs(r))) return
    ROOT[++NR_ROOTS] = r
}

function do_quad(   a, b, c, d, s) {
    if (NP != 3) return die("usage: math quad A B C        (solves A x^2 + B x + C = 0)")
    a = evaluate(POS[1]); b = evaluate(POS[2]); c = evaluate(POS[3])
    if (a == 0) {
        if (b == 0) return die("not an equation (A and B are both zero)")
        print "x = " fmt(-c / b); return
    }
    d = b * b - 4 * a * c
    if (d > 0) { s = sqrt(d); print "x1 = " fmt((-b + s) / (2 * a)); print "x2 = " fmt((-b - s) / (2 * a)) }
    else if (d == 0) print "x = " fmt(-b / (2 * a)) "   (double root)"
    else {
        s = sqrt(-d) / (2 * abs(a))
        print "x1 = " fmt(-b / (2 * a)) " + " fmt(s) "i"
        print "x2 = " fmt(-b / (2 * a)) " - " fmt(s) "i"
    }
}

function do_deriv(   x, h, d1, d2) {
    if (NP != 2) return die("usage: math deriv \"EXPR\" AT        (variable x; --var NAME to change)")
    setup_fn(POS[1]); x = evaluate(POS[2])
    h = 1e-3 * (1 + abs(x))
    d1 = (fx(x + h) - fx(x - h)) / (2 * h)
    d2 = (fx(x + h / 2) - fx(x - h / 2)) / h
    print fmt((4 * d2 - d1) / 3)
}

function do_integral(   a, b, n, i, h, s) {
    if (NP != 3) return die("usage: math integral \"EXPR\" A B        (variable x; --var NAME to change)")
    setup_fn(POS[1]); a = evaluate(POS[2]); b = evaluate(POS[3])
    n = 2000; h = (b - a) / n
    s = fx(a) + fx(b)
    for (i = 1; i < n; i++) s += fx(a + i * h) * (i % 2 ? 4 : 2)
    print fmt(s * h / 3)
}

function do_table(   lo, hi, st, x, n) {
    if (NP < 3) return die("usage: math table \"EXPR\" LOW HIGH [STEP]")
    setup_fn(POS[1]); lo = evaluate(POS[2]); hi = evaluate(POS[3]); st = (NP >= 4) ? evaluate(POS[4]) : 1
    if (st <= 0) return die("STEP must be positive")
    n = 0
    for (x = lo; x <= hi + st * 1e-9; x = lo + (++n) * st) print padr(VAR " = " fmt(x), 18) "-> " fmt(fx(x))
}

function do_plot(   lo, hi, w, h, c, r, x, y, ymin, ymax, have, ys, ok, row, line, zr, zc, lab) {
    if (NP < 1) return die("usage: math plot \"EXPR\" [LOW HIGH] [--width 60] [--height 20]")
    setup_fn(POS[1])
    lo = (NP >= 3) ? evaluate(POS[2]) : -10; hi = (NP >= 3) ? evaluate(POS[3]) : 10
    if (hi <= lo) return die("HIGH must be larger than LOW")
    w = (OPT["--width"] != "") ? OPT["--width"] + 0 : 60
    h = (OPT["--height"] != "") ? OPT["--height"] + 0 : 20
    if (w < 10) w = 10; if (h < 5) h = 5
    fx(lo)
    TRY = 1; have = 0
    for (c = 1; c <= w; c++) {
        x = lo + (hi - lo) * (c - 1) / (w - 1)
        FAILED = 0; y = fx(x)
        ok[c] = !FAILED && y == y && abs(y) < 1e15
        ys[c] = y
        if (ok[c]) { if (!have) { ymin = y; ymax = y; have = 1 } if (y < ymin) ymin = y; if (y > ymax) ymax = y }
    }
    TRY = 0
    if (!have) return die("nothing to plot in that range")
    if (ymax == ymin) { ymax += 1; ymin -= 1 }
    for (r = 1; r <= h; r++) for (c = 1; c <= w; c++) G[r, c] = " "
    zr = (ymin <= 0 && ymax >= 0) ? int((ymax - 0) / (ymax - ymin) * (h - 1) + 0.5) + 1 : 0
    zc = (lo <= 0 && hi >= 0) ? int((0 - lo) / (hi - lo) * (w - 1) + 0.5) + 1 : 0
    if (zr) for (c = 1; c <= w; c++) G[zr, c] = "-"
    if (zc) for (r = 1; r <= h; r++) G[r, zc] = (G[r, zc] == "-") ? "+" : "|"
    for (c = 1; c <= w; c++) if (ok[c]) { r = int((ymax - ys[c]) / (ymax - ymin) * (h - 1) + 0.5) + 1; G[r, c] = "*" }
    for (r = 1; r <= h; r++) {
        line = ""
        for (c = 1; c <= w; c++) line = line G[r, c]
        lab = (r == 1) ? fmt(ymax) : (r == h ? fmt(ymin) : (r == zr ? "0" : ""))
        print pad(lab, 10) " " line
    }
    print pad("", 10) " " padr(fmt(lo), int(w / 2)) pad(fmt(hi), w - int(w / 2))
}

# ------------------------------------------------------------------- help ---

function help() {
    print "math: a calculator and maths toolbox for ish"
    print ""
    print "  math EXPRESSION                       evaluate, e.g.  math '2*(3+4)^2'   math 'sqrt(2)/2'"
    print "  math calc EXPRESSION                  same; supports x = 5*2, ans, pi, e, tau, phi, 0x1F, 5!, 2pi"
    print "  math set NAME EXPR | vars | unset N   variables kept between calls (math vars --clear)"
    print ""
    print "  Functions: sqrt cbrt root abs sign floor ceil round trunc frac exp ln log(x[,base]) log2 log10"
    print "    sin cos tan asin acos atan atan2 sinh cosh tanh deg rad pow hypot mod fact comb perm gcd lcm"
    print "    min max sum avg median prod rand randint.  log(x) is base 10, ln(x) is natural."
    print "    Angles are radians; set MATH_ANGLE=deg for degrees. MATH_PREC sets significant digits (12)."
    print ""
    print "  Statistics   math stats|sum|mean|median|mode|min|max|range|count|var|stddev|percentile P|hist|spark DATA"
    print "               DATA is numbers (1,2,3 or 1 2 3) and/or  --file FILE [--col N] [--delim C]"
    print "  Conversion   math conv 10 km mi | conv 5ft m | conv 100 F C | conv 2.5 GiB MB | conv --list"
    print "               math base ff 16 2 | hex 255 | bin 10 | oct 8 | dec 0xff"
    print "               math time 3725 | time 1h30m | time 2d 3h"
    print "  Everyday     math percent 15 of 200 | ratio A B | change OLD NEW | add X P | sub X P | reverse X P | tip BILL P [N]"
    print "               math round X [PLACES] [--mode half-up|half-even|up|down|trunc] | sigfig X N"
    print "               math loan AMOUNT RATE% YEARS [PER_YEAR] [--schedule] | afford PAY RATE% YEARS"
    print "               math interest P RATE% YEARS [simple|continuous|monthly|N] | invest INIT MONTHLY RATE% YEARS | cagr A B YEARS | double RATE%"
    print "  Numbers      math isprime N | primes [LOW] HIGH | nextprime N | prevprime N | factor N | gcd A B.. | lcm A B.. | divisors N | totient N"
    print "               math big add|sub|mul|div|mod|pow|cmp|gcd A B | big fact N | big fib N | big modpow B E M   (arbitrary size)"
    print "  Algebra      math matrix det|inv|transpose|trace|rank|mul|add|sub|scale|pow|solve|identity ...   (rows: \"1 2;3 4\")"
    print "               math solve \"x^2 = 4\" [LOW HIGH] | quad A B C | deriv \"x^2\" 3 | integral \"sin(x)\" 0 pi | table \"x^2\" 0 5"
    print "  Plots        math plot \"sin(x)\" [LOW HIGH] [--width 60 --height 20] | hist DATA [--bins 10] | spark DATA"
    print ""
    print "  Quote anything with spaces, parentheses or * so the shell passes it as one argument."
}

# ----------------------------------------------------------------- main -----

BEGIN {
    PI = atan2(0, -1); E = exp(1)
    DIG = "0123456789abcdefghijklmnopqrstuvwxyz"
    PREC = PREC + 0; if (PREC < 1 || PREC > 17) PREC = 12
    if (ANGLE != "deg") ANGLE = "rad"
    NA = 0
    for (i = 1; i < ARGC; i++) if (ARGV[i] != "") A[++NA] = ARGV[i]
    ARGC = 1
    cmd = A[1]
    if (NA == 0 || cmd == "help" || cmd == "--help" || cmd == "-h") { help(); exit 0 }

    # split options from positional arguments (for everything except calc)
    NP = 0
    vopt["-f"] = "--file"; vopt["--file"] = "--file"; vopt["-c"] = "--col"; vopt["--col"] = "--col"
    vopt["-d"] = "--delim"; vopt["--delim"] = "--delim"; vopt["-b"] = "--bins"; vopt["--bins"] = "--bins"
    vopt["--width"] = "--width"; vopt["--height"] = "--height"; vopt["--var"] = "--var"
    vopt["--mode"] = "--mode"; vopt["--per"] = "--per"
    fopt["--json"] = 1; fopt["--schedule"] = 1; fopt["--list"] = 1; fopt["--clear"] = 1; fopt["--count"] = 1
    for (i = 2; i <= NA; i++) {
        if (A[i] in vopt) {
            if (i == NA) { die("option " A[i] " needs a value"); exit 1 }
            okey = vopt[A[i]]; i++; OPT[okey] = A[i]
        } else if (A[i] in fopt) OPT[A[i]] = 1
        else POS[++NP] = A[i]
    }

    if (cmd == "calc" || cmd == "eval") do_calc(2)
    else if (cmd == "set") do_set()
    else if (cmd == "vars") do_vars()
    else if (cmd == "unset") do_unset()
    else if (cmd == "stats") do_stats("")
    else if (cmd == "sum" || cmd == "mean" || cmd == "median" || cmd == "min" || cmd == "max" || cmd == "count" || cmd == "range" || cmd == "mode") do_stats(cmd)
    else if (cmd == "avg" || cmd == "average") do_stats("mean")
    else if (cmd == "var" || cmd == "variance") do_stats("var")
    else if (cmd == "pvar") do_stats("pvar")
    else if (cmd == "stddev" || cmd == "stdev" || cmd == "sd") do_stats("stddev")
    else if (cmd == "pstddev") do_stats("pstddev")
    else if (cmd == "percentile") do_percentile()
    else if (cmd == "hist" || cmd == "histogram") do_hist()
    else if (cmd == "spark" || cmd == "sparkline") do_spark()
    else if (cmd == "conv" || cmd == "convert") do_conv()
    else if (cmd == "base") do_base()
    else if (cmd == "hex" || cmd == "bin" || cmd == "oct" || cmd == "dec") do_radix(cmd)
    else if (cmd == "time" || cmd == "duration") do_time()
    else if (cmd == "percent" || cmd == "pct") do_percent()
    else if (cmd == "round") do_round()
    else if (cmd == "sigfig") do_sigfig()
    else if (cmd == "loan") do_loan()
    else if (cmd == "afford") do_afford()
    else if (cmd == "interest") do_interest()
    else if (cmd == "invest") do_invest()
    else if (cmd == "cagr") do_cagr()
    else if (cmd == "double") do_double()
    else if (cmd == "isprime") do_isprime()
    else if (cmd == "primes") do_primes()
    else if (cmd == "nextprime") do_nextprime(1)
    else if (cmd == "prevprime") do_nextprime(-1)
    else if (cmd == "factor" || cmd == "factors") do_factor()
    else if (cmd == "gcd" || cmd == "lcm") do_gcdlcm(cmd)
    else if (cmd == "divisors") do_divisors()
    else if (cmd == "totient" || cmd == "phi") do_totient()
    else if (cmd == "fib") { POS[2] = POS[1]; POS[1] = "fib"; NP = 2; do_big() }
    else if (cmd == "big") do_big()
    else if (cmd == "matrix" || cmd == "mat") do_matrix()
    else if (cmd == "solve") do_solve()
    else if (cmd == "quad") do_quad()
    else if (cmd == "deriv" || cmd == "diff") do_deriv()
    else if (cmd == "integral" || cmd == "integrate") do_integral()
    else if (cmd == "table") do_table()
    else if (cmd == "plot") do_plot()
    else do_calc(1)
    exit 0
}
