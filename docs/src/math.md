# The math module

`modules/math/` in the source tree is a [module](modules.md) that turns `ish`
into a calculator and a small maths toolbox. It adds the commands `math` and
`calc`. The work is done by `math.awk`, a POSIX awk program that sits next to
`module.ish`, so it runs the same on Linux and macOS and needs nothing
installed beyond `awk`.

## Install

```console
$ mkdir -p ~/.local/share/ish/modules
$ cp -r modules/math ~/.local/share/ish/modules/
$ module enable math         # load it at every startup
$ math help
```

or try it without installing: `module load ./modules/math/module.ish`. It is
also packaged on its own as `ish-module-math` (see
`packaging/modules/README.md`).

Quote anything that contains spaces, parentheses or `*`, so `ish` hands it to
the module as one argument: `math '2*(3+4)^2'`. The module reads up to 24
words after `math`; for longer data lists use one comma list
(`math mean 1,2,3,...`) or `--file`.

## Calculator

```console
$ math '2*(3+4)^2'
98
$ math 'sqrt(2)/2'
0.707106781187
$ math 'x = 5*2'          # variables are kept between calls
x = 10
$ math 'x^2 + ans'        # ans is the last result
110
$ math 'log(1000) + ln(e) + 5! + 2pi + 0xff'
385.283185307
```

Operators are `+ - * / % ^` (`**` also works), `!` for factorial, parentheses,
and implicit multiplication (`2pi`, `3(4+1)`). Numbers can be `0x1F`, `0b101`
or `0o17`. Constants: `pi`, `e`, `tau`, `phi`.

Functions: `sqrt cbrt root(x,n) abs sign floor ceil round(x[,places]) trunc
frac exp ln log(x[,base]) log2 log10 sin cos tan asin acos atan atan2 sinh
cosh tanh deg rad pow hypot mod fact comb perm gcd lcm min max sum avg median
prod rand randint`. `log(x)` is base 10 and `ln(x)` is natural. Angles are
radians unless `MATH_ANGLE=deg`.

`math set NAME EXPR`, `math vars`, `math unset NAME` and `math vars --clear`
manage variables, stored in `$INTENTSHELL_HOME/math.vars`.

Errors (division by zero, `sqrt(-1)`, unknown names) print `math: error: ...`
and exit with status 1.

## Statistics

`math stats|sum|mean|median|mode|min|max|range|count|var|stddev DATA`, where
DATA is numbers (`1 2 3` or `1,2,3`) and/or a file:

```console
$ math stats 1 2 2 3 4 10
$ math stddev 2,4,4,4,5,5,7,9
2.1380899353
$ math mean --file sales.csv --col 3 --delim ,
$ math percentile 90 --file times.txt
$ math hist --file ages.txt --bins 8
$ math spark 1 3 5 7 5 3 1
▁▃▆█▆▃▁
```

Lines of a file whose column is not a number (such as a header) are skipped.
`stats --json` prints machine-readable output. `var` and `stddev` are the
sample versions; `stats` also shows the population ones.

## Conversions

```console
$ math conv 10 km mi          # also: math conv 10km mi
6.21371192237
$ math conv 100 F C
37.7777777778
$ math conv 2 GiB MB          # 1024-based vs 1000-based data sizes
2147.483648
$ math conv --list            # every category and unit
$ math base ff 16 2           # NUMBER [FROM] TO, bases 2..36
11111111
$ math hex 255                # also bin, oct, dec; accepts 0x/0b/0o input
0xff
$ math time 3725
3725 seconds = 1h 2m 5s
$ math time 1h30m             # also 2d 3h, 1:30:00
```

Categories: length, mass, volume, area, speed, time, data, pressure, energy,
power, angle and temperature. Data units are case sensitive where it matters
(`B` byte, `b` bit, `MB` vs `MiB` vs `Mb`).

## Everyday maths

```console
$ math percent 15 of 200          # 30
$ math percent change 80 100      # +25%
$ math percent add 200 15         # 230   (also sub, reverse, ratio, tip)
$ math round 2.675 2              # 2.68  (--mode half-even|up|down|trunc)
$ math loan 200000 5 30           # payment, total paid, total interest
$ math loan 1000 6 1 --schedule   # amortization table
$ math afford 1500 6 30           # how much a payment lets you borrow
$ math interest 1000 5 10 monthly # simple, continuous, N periods a year ...
$ math invest 1000 100 7 10       # start, monthly deposit, rate, years
$ math cagr 100 200 5
```

## Number theory and big numbers

```console
$ math isprime 97          # exit status 0 for prime, 1 for not
$ math primes 30
$ math factor 360
360 = 2^3 * 3^2 * 5
$ math gcd 12 18           # also lcm, divisors, totient, nextprime, prevprime
$ math big fact 30
265252859812191058636308480000000
$ math big pow 2 100       # also add sub mul div mod gcd cmp modpow; math fib 100
```

`math big ...` works on whole numbers of any size using exact string
arithmetic. Everything else uses awk's doubles, exact up to 2^53.

## Matrices, equations, calculus and plots

Matrix rows are separated by `;`, entries by spaces or commas.

```console
$ math matrix det "1 2;3 4"
-2
$ math matrix inv "4 7;2 6"
$ math matrix solve "2 1;1 3" "5;10"     # linear system A x = b
x1 = 1
x2 = 3
$ math matrix mul "1 2;3 4" "5 6;7 8"    # also transpose trace rank add sub scale pow identity
$ math solve "x^2 = 4"                   # finds roots between -100 and 100
x = -2
x = 2
$ math solve "cos(x) = x" -5 5           # custom search range
$ math quad 1 2 5                        # complex roots as well
$ math deriv "x^3" 2
$ math integral "sin(x)" 0 pi
$ math table "x^2" 0 3
$ math plot "sin(x)" -6.28 6.28 --height 12 --width 50
```

`solve`, `deriv`, `integral`, `table` and `plot` use the variable `x`; change it
with `--var NAME`. `solve` also finds double roots such as `(x-1)^2`.

## Settings

| Variable | Default | Meaning |
|---|---|---|
| `MATH_PREC` | `12` | significant digits shown |
| `MATH_ANGLE` | `rad` | `deg` makes `sin`, `cos`, `tan` and their inverses use degrees |
| `MATH_VARS` | `$INTENTSHELL_HOME/math.vars` | file for `math set` variables |
| `MATH_AWK` | `awk` | the awk to run (`gawk`, `mawk`, macOS `awk` all work) |

## Hooks

The module needs no new core hook and does not fire any of its own.
